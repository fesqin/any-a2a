use a2a_protocol_types::message::{Part, PartContent};

/// Normalize a list of accepted output modes.
///
/// MIME parameters are ignored, `*` means `*/*`, and a bare token such as
/// `text` means `text/*`.
pub fn normalize_modes<I, S>(modes: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out = Vec::new();
    for raw in modes {
        let value = raw
            .as_ref()
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if value.is_empty() {
            continue;
        }
        let mode = if value == "*" {
            "*/*".to_owned()
        } else if value.contains('/') {
            value
        } else {
            format!("{value}/*")
        };
        if !out.contains(&mode) {
            out.push(mode);
        }
    }
    out
}

/// The media type of a part for output-mode matching.
///
/// A data part without a media type counts as `application/json`; an untyped
/// url or raw part has no media type.
pub fn part_media_type(part: &Part) -> String {
    let explicit = part
        .media_type
        .as_deref()
        .map(|m| {
            m.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
        .unwrap_or_default();
    if !explicit.is_empty() {
        return explicit;
    }
    match part.content {
        PartContent::Data(_) => "application/json".to_owned(),
        _ => String::new(),
    }
}

fn is_typed_content(part: &Part) -> bool {
    !matches!(part.content, PartContent::Text(_))
}

/// Whether a part passes the accepted output modes.
///
/// An empty mode list accepts everything, and text parts always pass.
pub fn part_accepted(part: &Part, modes: &[String]) -> bool {
    if modes.is_empty() || !is_typed_content(part) {
        return true;
    }
    let media = part_media_type(part);
    if media.is_empty() {
        return modes.iter().any(|m| m == "*/*");
    }
    let major_wildcard = format!("{}/*", media.split('/').next().unwrap_or(""));
    modes
        .iter()
        .any(|m| m == "*/*" || m == &media || m == &major_wildcard)
}

/// Whether a chunk is empty and should be dropped before sending.
pub fn is_empty_part(part: &Part) -> bool {
    match &part.content {
        PartContent::Text(text) => text.is_empty(),
        _ => false,
    }
}

/// Filter parts by accepted output modes, returning the kept parts and a count
/// of dropped parts per media type.
pub fn filter_parts(parts: Vec<Part>, modes: &[String]) -> (Vec<Part>, Vec<(String, usize)>) {
    let mut kept = Vec::with_capacity(parts.len());
    let mut dropped: Vec<(String, usize)> = Vec::new();
    for part in parts {
        if is_empty_part(&part) {
            continue;
        }
        if part_accepted(&part, modes) {
            kept.push(part);
        } else {
            let key = {
                let media = part_media_type(&part);
                if media.is_empty() {
                    "untyped".to_owned()
                } else {
                    media
                }
            };
            match dropped.iter_mut().find(|(k, _)| *k == key) {
                Some((_, count)) => *count += 1,
                None => dropped.push((key, 1)),
            }
        }
    }
    (kept, dropped)
}

/// Text of a part when it is a text part.
pub fn part_text(part: &Part) -> Option<&str> {
    match &part.content {
        PartContent::Text(text) => Some(text.as_str()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_modes() {
        assert_eq!(normalize_modes(["text"]), vec!["text/*"]);
        assert_eq!(normalize_modes(["*"]), vec!["*/*"]);
        assert_eq!(
            normalize_modes(["Text/Plain; charset=utf-8", " image/png "]),
            vec!["text/plain", "image/png"]
        );
        assert_eq!(normalize_modes(["", ";q=1"]), Vec::<String>::new());
    }

    #[test]
    fn matches_exact_wildcard_and_untyped() {
        let modes = normalize_modes(["text"]);
        assert!(part_accepted(&Part::text("hi"), &modes));
        assert!(part_accepted(
            &Part::url("https://x").with_media_type("text/plain"),
            &modes
        ));
        assert!(!part_accepted(&Part::url("https://x"), &modes));
        assert!(!part_accepted(
            &Part::url("https://x").with_media_type("image/png"),
            &modes
        ));
        assert!(part_accepted(
            &Part::data(serde_json::json!({"a": 1})),
            &normalize_modes(["application/json"])
        ));
        assert!(!part_accepted(
            &Part::data(serde_json::json!({"a": 1})),
            &modes
        ));
        assert!(part_accepted(
            &Part::url("https://x"),
            &normalize_modes(["*/*"])
        ));
        assert!(part_accepted(
            &Part::url("https://x").with_media_type("image/png"),
            &normalize_modes(["image/*"])
        ));
    }

    #[test]
    fn filters_and_counts_dropped() {
        let parts = vec![
            Part::text(""),
            Part::text("keep"),
            Part::url("https://x").with_media_type("image/png"),
            Part::data(serde_json::json!({})),
        ];
        let (kept, dropped) = filter_parts(parts, &normalize_modes(["text"]));
        assert_eq!(kept.len(), 1);
        assert_eq!(
            dropped,
            vec![
                ("image/png".to_owned(), 1),
                ("application/json".to_owned(), 1)
            ]
        );
    }
}
