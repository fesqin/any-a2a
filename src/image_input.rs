use std::fmt;

use a2a_protocol_types::message::{Part, PartContent};
use base64::Engine as _;

/// Default supported static image MIME types, in canonical order.
pub const DEFAULT_MIME_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];
pub const MAX_IMAGES: usize = 10;
pub const MAX_IMAGE_BYTES: usize = 3 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_SIDE: u32 = 8000;
pub const MAX_PIXELS: u64 = 16_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageInputPolicy {
    pub enabled: bool,
    pub mime_types: Vec<String>,
}

impl Default for ImageInputPolicy {
    fn default() -> Self {
        Self::disabled()
    }
}

impl ImageInputPolicy {
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            mime_types: Vec::new(),
        }
    }

    pub fn enabled(mime_types: Option<&[String]>) -> Result<Self, String> {
        let allowed = match mime_types {
            None => DEFAULT_MIME_TYPES.iter().map(|s| (*s).to_owned()).collect(),
            Some(list) => normalize_mime_list(list)?,
        };
        Ok(Self {
            enabled: true,
            mime_types: allowed,
        })
    }

    pub fn new(enabled: bool, mime_types: Option<&[String]>) -> Result<Self, String> {
        if !enabled {
            if mime_types.is_some() {
                return Err("image_mime_types requires image_input=True.".to_owned());
            }
            return Ok(Self::disabled());
        }
        Self::enabled(mime_types)
    }
}

/// Validate and normalize a list of image MIME types.
pub fn normalize_mime_list(list: &[String]) -> Result<Vec<String>, String> {
    if list.is_empty() {
        return Err("image_mime_types must be a non-empty sequence of MIME types.".to_owned());
    }
    let mut normalized = Vec::new();
    for entry in list {
        let mime = entry.trim().to_ascii_lowercase();
        if !DEFAULT_MIME_TYPES.contains(&mime.as_str()) {
            return Err("image_mime_types must contain only supported image types.".to_owned());
        }
        if !normalized.contains(&mime) {
            normalized.push(mime);
        }
    }
    // Preserve the canonical registration order regardless of input order.
    let mut ordered = Vec::new();
    for canonical in DEFAULT_MIME_TYPES {
        if normalized.iter().any(|m| m == canonical) {
            ordered.push(canonical.to_owned());
        }
    }
    Ok(ordered)
}

#[derive(Clone, PartialEq, Eq)]
pub struct InlineImage {
    pub data: Vec<u8>,
    pub media_type: String,
}

impl fmt::Debug for InlineImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InlineImage")
            .field("bytes", &self.data.len())
            .field("media_type", &self.media_type)
            .finish()
    }
}

impl InlineImage {
    pub fn base64_data(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(&self.data)
    }

    pub fn suffix(&self) -> &'static str {
        match self.media_type.as_str() {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            _ => "bin",
        }
    }
}

/// One validated input turn: text pieces and inline images in original order.
#[derive(Debug, Clone, Default)]
pub struct ExtractedInput {
    pub parts: Vec<InputPiece>,
}

#[derive(Debug, Clone)]
pub enum InputPiece {
    Text(String),
    Image(InlineImage),
}

impl ExtractedInput {
    pub fn text(&self) -> String {
        let texts: Vec<&str> = self
            .parts
            .iter()
            .filter_map(|p| match p {
                InputPiece::Text(t) => Some(t.as_str()),
                InputPiece::Image(_) => None,
            })
            .collect();
        texts.join("\n")
    }

    pub fn images(&self) -> Vec<InlineImage> {
        self.parts
            .iter()
            .filter_map(|p| match p {
                InputPiece::Image(img) => Some(img.clone()),
                InputPiece::Text(_) => None,
            })
            .collect()
    }

    pub fn has_images(&self) -> bool {
        self.parts.iter().any(|p| matches!(p, InputPiece::Image(_)))
    }
}

/// Whether the message carries any attachment (raw or url part).
pub fn has_attachments(parts: &[Part]) -> bool {
    parts
        .iter()
        .any(|p| matches!(p.content, PartContent::Raw(_) | PartContent::Url(_)))
}

/// Validate message parts against the image policy.
pub fn extract_image_input(
    parts: &[Part],
    policy: &ImageInputPolicy,
) -> Result<Option<ExtractedInput>, String> {
    if !has_attachments(parts) {
        return Ok(None);
    }
    if !policy.enabled {
        return Err("Attachment input is not enabled.".to_owned());
    }
    // Structural validation first, then image decoding.
    let mut pending: Vec<(Option<String>, Vec<u8>)> = Vec::new();
    let mut count = 0usize;
    let mut total = 0usize;
    for part in parts {
        match &part.content {
            PartContent::Text(text) => {
                if !text.is_empty() {
                    pending.push((None, text.as_bytes().to_vec()));
                }
            }
            PartContent::Url(_) => {
                return Err(
                    "URL attachments are not supported. Send inline images instead.".to_owned(),
                );
            }
            PartContent::Data(_) => {
                return Err(
                    "Only text and inline image parts can be combined with images.".to_owned(),
                );
            }
            PartContent::Raw(raw) => {
                count += 1;
                if count > MAX_IMAGES {
                    return Err(format!("Send at most {MAX_IMAGES} images per message."));
                }
                if raw.is_empty() {
                    return Err("Inline image data must not be empty.".to_owned());
                }
                let data = base64::engine::general_purpose::STANDARD
                    .decode(raw)
                    .map_err(|_| INVALID_IMAGE.to_owned())?;
                if data.is_empty() {
                    return Err("Inline image data must not be empty.".to_owned());
                }
                if data.len() > MAX_IMAGE_BYTES {
                    return Err(format!("Each image is limited to {MAX_IMAGE_BYTES} bytes."));
                }
                total += data.len();
                if total > MAX_TOTAL_BYTES {
                    return Err(format!(
                        "Images together are limited to {MAX_TOTAL_BYTES} bytes."
                    ));
                }
                let mime = part
                    .media_type
                    .as_deref()
                    .unwrap_or("")
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                if !policy.mime_types.contains(&mime) {
                    return Err("Missing or unsupported image MIME type.".to_owned());
                }
                pending.push((Some(mime), data));
            }
            _ => {
                return Err(
                    "Only text and inline image parts can be combined with images.".to_owned(),
                );
            }
        }
    }
    let mut extracted = ExtractedInput::default();
    for (mime, data) in pending {
        match mime {
            None => extracted.parts.push(InputPiece::Text(
                String::from_utf8_lossy(&data).into_owned(),
            )),
            Some(mime) => {
                validate_image_bytes(&data, &mime)?;
                extracted.parts.push(InputPiece::Image(InlineImage {
                    data,
                    media_type: mime,
                }));
            }
        }
    }
    Ok(Some(extracted))
}

const INVALID_IMAGE: &str = "Invalid, truncated, or incorrectly labeled image.";

/// Validate static image bytes using header and trailer checks.
pub fn validate_image_bytes(data: &[u8], mime: &str) -> Result<(), String> {
    match mime {
        "image/png" => validate_png(data),
        "image/jpeg" => validate_jpeg(data),
        "image/gif" => validate_gif(data),
        "image/webp" => validate_webp(data),
        _ => Err("Missing or unsupported image MIME type.".to_owned()),
    }
}

fn check_dimensions(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err(INVALID_IMAGE.to_owned());
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(format!("Each image side is limited to {MAX_SIDE} pixels."));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_PIXELS {
        return Err(format!("Each image is limited to {MAX_PIXELS} pixels."));
    }
    Ok(())
}

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const PNG_IEND: &[u8] = b"\x00\x00\x00\x00IEND\xaeB`\x82";

fn validate_png(data: &[u8]) -> Result<(), String> {
    if !data.starts_with(PNG_SIGNATURE) || !data.ends_with(PNG_IEND) {
        return Err(INVALID_IMAGE.to_owned());
    }
    if data.len() < 8 + 25 + 12 {
        return Err(INVALID_IMAGE.to_owned());
    }
    if &data[12..16] != b"IHDR" {
        return Err(INVALID_IMAGE.to_owned());
    }
    let width = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
    let height = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
    check_dimensions(width, height)?;
    // APNG animation control chunk anywhere before IEND.
    let mut offset = 8usize;
    while offset + 8 <= data.len() - PNG_IEND.len() {
        let len = u32::from_be_bytes([
            data[offset],
            data[offset + 1],
            data[offset + 2],
            data[offset + 3],
        ]) as usize;
        let kind = &data[offset + 4..offset + 8];
        if kind == b"acTL" {
            return Err("Only static images are supported.".to_owned());
        }
        let next = offset
            .checked_add(12)
            .and_then(|v| v.checked_add(len))
            .ok_or_else(|| INVALID_IMAGE.to_owned())?;
        if next > data.len() {
            return Err(INVALID_IMAGE.to_owned());
        }
        offset = next;
    }
    Ok(())
}

fn validate_jpeg(data: &[u8]) -> Result<(), String> {
    if !data.starts_with(&[0xff, 0xd8]) || !data.ends_with(&[0xff, 0xd9]) {
        return Err(INVALID_IMAGE.to_owned());
    }
    let mut offset = 2usize;
    while offset + 4 <= data.len() {
        if data[offset] != 0xff {
            return Err(INVALID_IMAGE.to_owned());
        }
        let marker = data[offset + 1];
        offset += 2;
        if marker == 0xd9 || marker == 0xda {
            break;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        if offset + 2 > data.len() {
            return Err(INVALID_IMAGE.to_owned());
        }
        let seg_len = usize::from(u16::from_be_bytes([data[offset], data[offset + 1]]));
        if seg_len < 2 || offset + seg_len > data.len() {
            return Err(INVALID_IMAGE.to_owned());
        }
        let is_sof = matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf);
        if is_sof {
            if seg_len < 7 {
                return Err(INVALID_IMAGE.to_owned());
            }
            let height = u32::from(u16::from_be_bytes([data[offset + 3], data[offset + 4]]));
            let width = u32::from(u16::from_be_bytes([data[offset + 5], data[offset + 6]]));
            return check_dimensions(width, height);
        }
        offset += seg_len;
    }
    Err(INVALID_IMAGE.to_owned())
}

fn validate_gif(data: &[u8]) -> Result<(), String> {
    if data.len() < 13 || !(data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) {
        return Err(INVALID_IMAGE.to_owned());
    }
    if !data.ends_with(b";") {
        return Err(INVALID_IMAGE.to_owned());
    }
    let width = u32::from(u16::from_le_bytes([data[6], data[7]]));
    let height = u32::from(u16::from_le_bytes([data[8], data[9]]));
    check_dimensions(width, height)?;
    // Scan blocks for multiple image descriptors or a NETSCAPE loop extension.
    let mut offset = 13usize;
    let flags = data[10];
    if flags & 0x80 != 0 {
        let table_size = 3 * (1usize << ((flags & 0x07) + 1));
        offset += table_size;
    }
    let mut images = 0usize;
    while offset < data.len() {
        let introducer = data[offset];
        offset += 1;
        match introducer {
            0x3b => break,
            0x21 => {
                if offset >= data.len() {
                    return Err(INVALID_IMAGE.to_owned());
                }
                let label = data[offset];
                offset += 1;
                if label == 0xf9 && offset < data.len() && data[offset] == 4 {
                    offset += 5;
                }
                if offset + 11 <= data.len() && &data[offset..offset + 11] == b"NETSCAPE2.0" {
                    return Err("Only static images are supported.".to_owned());
                }
                // Skip sub-blocks.
                loop {
                    if offset >= data.len() {
                        return Err(INVALID_IMAGE.to_owned());
                    }
                    let size = data[offset] as usize;
                    offset += 1;
                    if size == 0 {
                        break;
                    }
                    offset += size;
                }
            }
            0x2c => {
                images += 1;
                if images > 1 {
                    return Err("Only static images are supported.".to_owned());
                }
                if offset + 9 > data.len() {
                    return Err(INVALID_IMAGE.to_owned());
                }
                let local_flags = data[offset + 8];
                offset += 9;
                if local_flags & 0x80 != 0 {
                    offset += 3 * (1usize << ((local_flags & 0x07) + 1));
                }
                // LZW minimum code size then sub-blocks.
                if offset >= data.len() {
                    return Err(INVALID_IMAGE.to_owned());
                }
                offset += 1;
                loop {
                    if offset >= data.len() {
                        return Err(INVALID_IMAGE.to_owned());
                    }
                    let size = data[offset] as usize;
                    offset += 1;
                    if size == 0 {
                        break;
                    }
                    offset += size;
                }
            }
            _ => return Err(INVALID_IMAGE.to_owned()),
        }
    }
    Ok(())
}

fn validate_webp(data: &[u8]) -> Result<(), String> {
    if data.len() < 20 || !data.starts_with(b"RIFF") || &data[8..12] != b"WEBP" {
        return Err(INVALID_IMAGE.to_owned());
    }
    let riff_size = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
    if riff_size + 8 != data.len() {
        return Err(INVALID_IMAGE.to_owned());
    }
    let chunk = &data[12..16];
    match chunk {
        b"VP8X" => {
            if data.len() < 30 {
                return Err(INVALID_IMAGE.to_owned());
            }
            let flags = data[20];
            if flags & 0x02 != 0 {
                return Err("Only static images are supported.".to_owned());
            }
            let width = 1 + u32::from_le_bytes([data[24], data[25], data[26], 0]);
            let height = 1 + u32::from_le_bytes([data[27], data[28], data[29], 0]);
            check_dimensions(width, height)?;
        }
        b"VP8 " => {
            if data.len() < 30 || data[23] != 0x9d || data[24] != 0x01 || data[25] != 0x2a {
                return Err(INVALID_IMAGE.to_owned());
            }
            let width = u32::from(u16::from_le_bytes([data[26], data[27]]) & 0x3fff);
            let height = u32::from(u16::from_le_bytes([data[28], data[29]]) & 0x3fff);
            check_dimensions(width, height)?;
        }
        b"VP8L" => {
            if data.len() < 25 || data[20] != 0x2f {
                return Err(INVALID_IMAGE.to_owned());
            }
            let bits = u32::from_le_bytes([data[21], data[22], data[23], data[24]]);
            let width = 1 + (bits & 0x3fff);
            let height = 1 + ((bits >> 14) & 0x3fff);
            check_dimensions(width, height)?;
        }
        _ => return Err(INVALID_IMAGE.to_owned()),
    }
    Ok(())
}

/// Build a minimal valid PNG header/trailer for tests.
#[cfg(test)]
pub(crate) fn test_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(PNG_SIGNATURE);
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 2, 0, 0, 0]);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(PNG_IEND);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_validation() {
        assert_eq!(
            ImageInputPolicy::new(false, Some(&["image/png".to_owned()])).unwrap_err(),
            "image_mime_types requires image_input=True."
        );
        assert_eq!(
            ImageInputPolicy::new(true, Some(&[])).unwrap_err(),
            "image_mime_types must be a non-empty sequence of MIME types."
        );
        assert_eq!(
            ImageInputPolicy::new(true, Some(&["image/bmp".to_owned()])).unwrap_err(),
            "image_mime_types must contain only supported image types."
        );
        let p = ImageInputPolicy::new(
            true,
            Some(&["image/gif".to_owned(), "image/png".to_owned()]),
        )
        .unwrap();
        assert_eq!(p.mime_types, vec!["image/png", "image/gif"]);
    }

    #[test]
    fn extracts_text_and_images_and_rejects_bad_parts() {
        let policy = ImageInputPolicy::enabled(None).unwrap();
        let png = test_png(10, 10);
        let raw = base64::engine::general_purpose::STANDARD.encode(&png);
        let parts = vec![
            Part::text("hello"),
            Part::raw(raw).with_media_type("image/png"),
        ];
        let extracted = extract_image_input(&parts, &policy).unwrap().unwrap();
        assert_eq!(extracted.text(), "hello");
        assert_eq!(extracted.images().len(), 1);

        let disabled = ImageInputPolicy::disabled();
        assert_eq!(
            extract_image_input(&parts, &disabled).unwrap_err(),
            "Attachment input is not enabled."
        );
        let url = vec![Part::url("https://example.com/a.png").with_media_type("image/png")];
        assert_eq!(
            extract_image_input(&url, &policy).unwrap_err(),
            "URL attachments are not supported. Send inline images instead."
        );
        let bad_mime = vec![Part::raw("AAAA").with_media_type("image/bmp")];
        assert_eq!(
            extract_image_input(&bad_mime, &policy).unwrap_err(),
            "Missing or unsupported image MIME type."
        );
        let too_big = vec![Part::raw("A".repeat(5 * 1024 * 1024)).with_media_type("image/png")];
        assert!(
            extract_image_input(&too_big, &policy)
                .unwrap_err()
                .contains("limited to 3145728 bytes")
        );
        let eleven = vec![Part::raw("AAAA").with_media_type("image/png"); 11];
        assert_eq!(
            extract_image_input(&eleven, &policy).unwrap_err(),
            "Send at most 10 images per message."
        );
    }

    #[test]
    fn validates_image_headers() {
        assert!(validate_image_bytes(&test_png(100, 100), "image/png").is_ok());
        assert_eq!(
            validate_image_bytes(&test_png(9000, 10), "image/png").unwrap_err(),
            "Each image side is limited to 8000 pixels."
        );
        assert_eq!(
            validate_image_bytes(&test_png(5000, 5000), "image/png").unwrap_err(),
            "Each image is limited to 16000000 pixels."
        );
        assert_eq!(
            validate_image_bytes(b"not png", "image/png").unwrap_err(),
            INVALID_IMAGE
        );
        // Truncated png.
        let mut png = test_png(10, 10);
        png.truncate(png.len() - 4);
        assert_eq!(
            validate_image_bytes(&png, "image/png").unwrap_err(),
            INVALID_IMAGE
        );

        // JPEG: SOF0 with 10x10.
        let jpeg = [
            0xff, 0xd8, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x0a, 0x00, 0x0a, 0x03, 0x01, 0x22,
            0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01, 0xff, 0xd9,
        ];
        assert!(validate_image_bytes(&jpeg, "image/jpeg").is_ok());

        // GIF 10x10 single frame.
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&10u16.to_le_bytes());
        gif.extend_from_slice(&10u16.to_le_bytes());
        gif.extend_from_slice(&[0, 0, 0]);
        gif.push(0x2c);
        gif.extend_from_slice(&[0, 0, 0, 0, 10, 0, 10, 0, 0]);
        gif.extend_from_slice(&[2, 2, 0x44, 0x01, 0]);
        gif.push(0x3b);
        assert!(validate_image_bytes(&gif, "image/gif").is_ok());
        let animated = gif[..gif.len() - 1].to_vec();
        assert!(validate_image_bytes(&animated, "image/gif").is_err());

        // WEBP VP8X static 10x10.
        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&(22u32).to_le_bytes());
        webp.extend_from_slice(b"WEBP");
        webp.extend_from_slice(b"VP8X");
        webp.extend_from_slice(&10u32.to_le_bytes());
        webp.extend_from_slice(&[0, 0, 0, 0]);
        webp.extend_from_slice(&[9, 0, 0]);
        webp.extend_from_slice(&[9, 0, 0]);
        assert_eq!(webp.len(), 30);
        let riff_len = (webp.len() - 8) as u32;
        webp[4..8].copy_from_slice(&riff_len.to_le_bytes());
        assert!(validate_image_bytes(&webp, "image/webp").is_ok());
        let mut animated_webp = webp.clone();
        animated_webp[20] = 0x02;
        assert_eq!(
            validate_image_bytes(&animated_webp, "image/webp").unwrap_err(),
            "Only static images are supported."
        );
    }
}
