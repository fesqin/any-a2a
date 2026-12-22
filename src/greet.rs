//! Minimal greeting helper.

/// Returns a greeting for `name`, falling back to `"world"` when `name` is empty.
///
/// # Examples
///
/// ```
/// use any_a2a::greet::greet;
///
/// assert_eq!(greet("dummy"), "Hello, dummy!");
/// assert_eq!(greet(""), "Hello, world!");
/// ```
#[must_use]
pub fn greet(name: &str) -> String {
    let name = if name.is_empty() { "world" } else { name };

    format!("Hello, {name}!")
}
