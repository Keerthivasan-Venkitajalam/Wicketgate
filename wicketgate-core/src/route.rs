//! Route shaping — folding id-like path segments so similar pages share a cost.
//!
//! This mirrors, segment for segment, the TypeScript (`@wicketgate/node`) and
//! Python (`wicketgate`) cores: a numeric segment, a long hex token, or a UUID
//! becomes `#`, so `GET /user/42/commit/9f3c8a2b` and
//! `GET /user/99/commit/77abcd01` collapse to one measured shape
//! `GET /user/#/commit/#`.

/// A pure-number segment (`42`, `0`, `000`) — folded to `#`.
fn is_all_digits(seg: &str) -> bool {
    !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit())
}

/// A long hex / id-looking token (`9f3c8a2b`, a git sha, a hex token) — folded
/// to `#`. Eight or more hex characters, matching the `^[0-9a-f]{8,}$` rule of
/// the other cores.
fn is_long_hex(seg: &str) -> bool {
    seg.len() >= 8 && seg.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A canonical UUID (`8-4-4-4-12` hex with dashes) — folded to `#`.
fn is_uuid(seg: &str) -> bool {
    let b = seg.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (i, &c) in b.iter().enumerate() {
        match i {
            8 | 13 | 18 | 23 => {
                if c != b'-' {
                    return false;
                }
            }
            _ => {
                if !c.is_ascii_hexdigit() {
                    return false;
                }
            }
        }
    }
    true
}

/// Fold a single path segment to `#` when it looks like an id, otherwise leave
/// it untouched. An empty segment (from a leading/trailing/double slash) stays
/// empty, exactly as in the other cores.
fn normalize_segment(seg: &str) -> &str {
    if seg.is_empty() {
        return seg;
    }
    if is_all_digits(seg) || is_long_hex(seg) || is_uuid(seg) {
        return "#";
    }
    seg
}

/// Strip any query string (`?…`) or fragment (`#…`) from a raw request target
/// and default an empty path to `/`. Mirrors `pathOf` / `_path_of`.
pub(crate) fn path_of(raw: &str) -> &str {
    let mut end = raw.len();
    if let Some(q) = raw.find('?') {
        end = end.min(q);
    }
    if let Some(h) = raw.find('#') {
        end = end.min(h);
    }
    let path = &raw[..end];
    if path.is_empty() { "/" } else { path }
}

/// The folded `"METHOD /shape"` key a route's cost is stored under.
///
/// The method is upper-cased (empty defaults to `GET`); each `/`-separated path
/// segment is folded by [`normalize_segment`]. This is the single source of
/// truth for how the EWMA cost map is keyed, and it matches the TS/Python
/// cores so a route behaves identically whichever engine serves it.
///
/// ```
/// use wicketgate_core::route_shape;
/// assert_eq!(route_shape("get", "/user/42/commit/9f3c8a2b"), "GET /user/#/commit/#");
/// assert_eq!(route_shape("GET", "/"), "GET /");
/// ```
pub fn route_shape(method: &str, path: &str) -> String {
    let segs: Vec<&str> = path.split('/').map(normalize_segment).collect();
    let joined = segs.join("/");
    let joined = if joined.is_empty() { "/" } else { &joined };
    let method = if method.is_empty() { "GET".to_string() } else { method.to_uppercase() };
    format!("{method} {joined}")
}
