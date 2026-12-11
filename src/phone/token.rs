//! The phone-access token (docs/BEHAVIOR.md, B.7): 32 random bytes from the OS, written as
//! hex. A phone presents it as the `kb_phone` cookie that pairing sets, or as
//! `Authorization: Bearer <token>`. Tokens are compared in constant time.

use axum::http::{HeaderMap, header};

/// The cookie `GET /pair` sets.
pub const COOKIE: &str = "kb_phone";
/// Random bytes in a token (64 hex characters).
pub const TOKEN_BYTES: usize = 32;
/// How long a phone stays paired: one year, unless the token changes first.
pub const COOKIE_MAX_AGE: u64 = 31_536_000;

/// A new token from the OS random number generator.
pub fn generate() -> Result<String, String> {
    let mut buf = [0u8; TOKEN_BYTES];
    getrandom::fill(&mut buf).map_err(|e| format!("no random bytes from the OS: {e}"))?;
    Ok(hex(&buf))
}

/// Lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 0x0f)]));
    }
    out
}

/// Whether `a` and `b` are the same, in a time that depends only on their lengths (a token's
/// length is public: always 64).
pub fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let diff = a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y));
    std::hint::black_box(diff) == 0
}

/// The values of every `name` cookie in one `Cookie` header.
fn cookie_values<'a>(raw: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    raw.split(';').filter_map(move |pair| {
        let (k, v) = pair.split_once('=')?;
        (k.trim() == name).then(|| v.trim().trim_matches('"'))
    })
}

/// The token of an `Authorization: Bearer <token>` value (scheme case ignored).
pub fn bearer(value: &str) -> Option<&str> {
    let (scheme, token) = value.trim().split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

/// Every token a request presents: its `kb_phone` cookies, then its bearer token.
pub fn presented(headers: &HeaderMap) -> Vec<&str> {
    let mut out: Vec<&str> = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|raw| cookie_values(raw, COOKIE))
        .filter(|v| !v.is_empty())
        .collect();
    out.extend(
        headers
            .get_all(header::AUTHORIZATION)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(bearer),
    );
    out
}

/// The `Set-Cookie` value that pairs a phone with `token`.
///
/// `SameSite=Lax`, not `Strict`: a scanned QR code is opened from the camera app, a
/// cross-site navigation, and a `Strict` cookie is then left off the 303 to `/`, so the
/// phone landed on the "not valid" page (T-587). Lax still keeps the cookie off cross-site
/// subresources, frames and POSTs; every LAN GET route only reads.
pub fn set_cookie(token: &str) -> String {
    format!("{COOKIE}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={COOKIE_MAX_AGE}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_64_hex_chars_and_differ() {
        let a = generate().unwrap();
        let b = generate().unwrap();
        assert_eq!(a.len(), 64);
        assert!(
            a.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_ne!(a, b);
    }

    #[test]
    fn hex_of_bytes() {
        assert_eq!(hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
        assert_eq!(hex(&[]), "");
    }

    #[test]
    fn same_is_plain_equality() {
        assert!(same("abc", "abc"));
        assert!(same("", ""));
        assert!(!same("abc", "abd"));
        assert!(!same("abc", "ab"));
        assert!(!same("ab", "abc"));
        assert!(!same("bbc", "abc"));
    }

    fn headers(pairs: &[(header::HeaderName, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(k.clone(), v.parse().unwrap());
        }
        h
    }

    #[test]
    fn the_cookie_is_found_among_others() {
        let h = headers(&[(header::COOKIE, "a=1; kb_phone=tok; b=2")]);
        assert_eq!(presented(&h), vec!["tok"]);
        let h = headers(&[(header::COOKIE, "kb_phone_x=no; xkb_phone=no")]);
        assert!(presented(&h).is_empty());
        let h = headers(&[(header::COOKIE, "kb_phone=")]);
        assert!(presented(&h).is_empty());
    }

    #[test]
    fn bearer_tokens_are_read_and_other_schemes_ignored() {
        assert_eq!(bearer("Bearer abc"), Some("abc"));
        assert_eq!(bearer("bearer   abc "), Some("abc"));
        assert_eq!(bearer("Basic abc"), None);
        assert_eq!(bearer("Bearer "), None);
        assert_eq!(bearer("Bearer"), None);
        let h = headers(&[
            (header::COOKIE, "kb_phone=c"),
            (header::AUTHORIZATION, "Bearer b"),
        ]);
        assert_eq!(presented(&h), vec!["c", "b"]);
        assert!(presented(&HeaderMap::new()).is_empty());
    }

    #[test]
    fn the_pairing_cookie_has_its_flags() {
        assert_eq!(
            set_cookie("t0k"),
            "kb_phone=t0k; HttpOnly; SameSite=Lax; Path=/; Max-Age=31536000"
        );
    }
}
