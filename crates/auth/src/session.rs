//! Tokens handed out in links (invitations), user codes and the return-path
//! check. Browser sessions are the web framework's: it mints the cookie's
//! token and gives `Auth` only its SHA-256 to record. Either way, only hashes
//! are stored, so a leaked table cannot be replayed.

use sha2::{Digest, Sha256};
use telmoni_auth_provider::{TOKEN_LEN, new_token};

/// What the database stores in place of the token.
#[must_use]
pub fn hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// A user code's letters: consonants alone, so none spells a word
/// (RFC 8628 §6.1). The migration's CHECK holds the same.
const USER_CODE_LETTERS: &[u8; 20] = b"BCDFGHJKLMNPQRSTVWXZ";
/// How many letters a user code has: 20⁸ codes, against a guess.
const USER_CODE_LEN: usize = 8;

/// A fresh user code, as stored: each letter from one of a token's six-bit
/// characters, those below 60 falling evenly on the 20 letters.
#[must_use]
pub fn new_user_code() -> String {
    const SEXTETS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut code = String::with_capacity(USER_CODE_LEN);
    while code.len() < USER_CODE_LEN {
        let token = new_token();
        let letters = token[..TOKEN_LEN - 1]
            .chars()
            .filter_map(|c| SEXTETS.find(c))
            .filter(|&bits| bits < 60)
            .map(|bits| char::from(USER_CODE_LETTERS[bits % 20]));
        code.extend(letters.take(USER_CODE_LEN - code.len()));
    }
    code
}

/// What a person typed as a user code, as it is stored: in capitals, without
/// spaces or hyphens; `None` when that is no user code.
#[must_use]
pub fn user_code(typed: &str) -> Option<String> {
    let code: String = typed
        .chars()
        .filter(|&c| !c.is_whitespace() && c != '-')
        .flat_map(char::to_uppercase)
        .collect();
    (code.len() == USER_CODE_LEN && code.bytes().all(|b| USER_CODE_LETTERS.contains(&b)))
        .then_some(code)
}

/// A user code as people read it, in two halves: `BCDF-GHJK`.
#[must_use]
pub fn show_user_code(code: &str) -> String {
    code.split_at_checked(USER_CODE_LEN / 2).map_or_else(
        || code.to_owned(),
        |(first, last)| format!("{first}-{last}"),
    )
}

/// A place name a trusted proxy sent, as stored: at most 80 characters. A
/// blank place is omitted.
#[must_use]
pub fn location(raw: &str) -> Option<String> {
    printable(raw, 80)
}

/// Text from outside, as stored: control and reordering characters dropped,
/// whitespace collapsed, at most `max` characters; `None` when nothing
/// visible is left.
pub(crate) fn printable(raw: &str, max: usize) -> Option<String> {
    let words: Vec<String> = raw
        .split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|&c| !c.is_control() && !telmoni_types::name::hidden(c))
                .collect::<String>()
        })
        .filter(|word| !word.is_empty())
        .collect();
    let text: String = words.join(" ").chars().take(max).collect();
    let text = text.trim_end().to_owned();
    telmoni_types::name::visible(&text).then_some(text)
}

/// A return path is honoured only if it stays on this site: one leading slash,
/// no second one (`//evil.example` is a protocol-relative URL), no backslash
/// (browsers read it as a slash) and no control characters. `..` segments are
/// refused too: a path that climbs out of the console is not one of ours.
#[must_use]
pub fn safe_return_to(raw: &str) -> Option<String> {
    let path = raw.split(['?', '#']).next().unwrap_or_default();
    let ok = raw.len() <= 512
        && raw.starts_with('/')
        && !raw.starts_with("//")
        && !raw.contains('\\')
        && !raw.chars().any(char::is_control)
        // Browsers read `%2e` as a dot here, in any mix with plain dots.
        && !path.split('/').any(|segment| {
            ["..", ".%2e", "%2e.", "%2e%2e"]
                .iter()
                .any(|parent| segment.eq_ignore_ascii_case(parent))
        });
    ok.then(|| raw.to_owned())
}

#[cfg(test)]
mod tests {
    use telmoni_auth_provider::new_token;

    use super::*;

    /// Distinct tokens hash to distinct 32-byte values (auth-provider pins their shape).
    #[test]
    fn tokens_hash_apart() {
        let (a, b) = (new_token(), new_token());
        assert_ne!(a, b);
        assert_eq!(hash(&a).len(), 32);
        assert_ne!(hash(&a), hash(&b));
    }

    /// A place name is kept as plain text on one line, at most 80 characters, or not at all.
    #[test]
    fn a_location_is_cleaned_or_dropped() {
        for (raw, kept) in [
            ("  Lisbon,\t Portugal \n", Some("Lisbon, Portugal")),
            ("Ber\u{202e}lin\u{0}", Some("Berlin")),
            ("Os\u{200b}lo\r\nNorway", Some("Oslo Norway")),
            ("", None),
            (" \u{2066}\u{7} ", None),
            ("\u{200d} \u{3164}", None),
            ("می\u{200c}خواهم", Some("می\u{200c}خواهم")),
        ] {
            assert_eq!(location(raw).as_deref(), kept, "{raw:?}");
        }
        let long = location(&"é".repeat(200)).unwrap();
        assert_eq!(long.chars().count(), 80);
        assert!(location(&format!("{}A", "\u{200d}".repeat(80))).is_none());
        assert_eq!(
            location(&format!("{} b", "a".repeat(79))).unwrap(),
            "a".repeat(79)
        );
    }

    /// Only a path on this site, with no way off it, is a return path.
    #[test]
    fn return_to_stays_on_site() {
        for ok in [
            "/",
            "/acme",
            "/acme/web?tab=1",
            "/a#b",
            "/lab?q=a/../b",
            "/lab#ref/%2e%2e/end",
        ] {
            assert_eq!(safe_return_to(ok).as_deref(), Some(ok), "{ok}");
        }
        for bad in [
            "",
            "acme",
            "//evil.example",
            "/\\evil.example",
            "/acme/..//evil.example",
            "/..",
            "/a/%2e%2e/b",
            "/a/%2e%2e?tab=1",
            "/acme/.%2e//evil.example",
            "/a/%2E./b",
            "/a\nb",
            "https://evil.example",
            "javascript:alert(1)",
        ] {
            assert_eq!(safe_return_to(bad), None, "{bad:?}");
        }
        assert_eq!(safe_return_to(&format!("/{}", "a".repeat(600))), None);
    }

    /// A user code is eight of the twenty letters, and every letter turns up.
    #[test]
    fn user_codes_draw_on_every_letter() {
        let codes: Vec<String> = (0..1000).map(|_| new_user_code()).collect();
        for code in &codes {
            assert_eq!(user_code(code).as_deref(), Some(code.as_str()));
        }
        for letter in USER_CODE_LETTERS {
            assert!(
                codes.iter().any(|code| code.as_bytes().contains(letter)),
                "{}",
                char::from(*letter)
            );
        }
        assert_ne!(codes[0], codes[1]);
    }

    /// A typed code is read in any case, with spaces and hyphens, and shown in halves.
    #[test]
    fn typed_user_codes_are_read_as_stored() {
        for typed in ["BCDFGHJK", "bcdf-ghjk", " Bcdf ghjK\t", "B-C-D-F-G-H-J-K"] {
            assert_eq!(user_code(typed).as_deref(), Some("BCDFGHJK"), "{typed:?}");
        }
        for typed in [
            "",
            "BCDFGHJ",
            "BCDFGHJKL",
            "ABCDEFGH",
            "BCDF–GHJK",
            "BCDF_GHJK",
        ] {
            assert_eq!(user_code(typed), None, "{typed:?}");
        }
        assert_eq!(show_user_code("BCDFGHJK"), "BCDF-GHJK");
    }
}
