//! What never reaches a log line: secrets by field name, secret-shaped text
//! inside any value, and characters that would forge or hide a line.

use std::borrow::Cow;

use telmoni_types::prefix;

pub(crate) const REDACTED: &str = "[redacted]";
const REDACTED_EMAIL: &str = "[redacted email]";

/// The longest a single value, message or bridged record's target may be, in
/// characters.
pub(crate) const MAX_VALUE_CHARS: usize = 2048;
pub(crate) const MAX_MESSAGE_CHARS: usize = 4096;
pub(crate) const MAX_TARGET_CHARS: usize = 200;

/// Sensitive name fragments. Integer token counts are handled by the collector.
const SENSITIVE_NAMES: [&str; 14] = [
    "password",
    "passwd",
    "secret",
    "token",
    "authorization",
    "cookie",
    "api_key",
    "apikey",
    "credential",
    "private_key",
    "session_id",
    "email",
    "verifier",
    "signature",
];

/// Key prefixes, matched at a word's start before [`MIN_KEY_TAIL`] or more key
/// characters: providers', and the core's own CLI and MCP tokens.
const KEY_PREFIXES: [&str; 12] = [
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "rk_test_",
    "whsec_",
    "sk-",
    "AIza",
    "re_",
    prefix::WORKSPACE_KEY,
    prefix::CLI_TOKEN,
    prefix::MCP_ACCESS_TOKEN,
    prefix::MCP_REFRESH_TOKEN,
];
const MIN_KEY_TAIL: usize = 16;

/// Whether a field's value is withheld because of its name, in any case.
pub(crate) fn sensitive_name(name: &str) -> bool {
    // rmcp records the request's Host on a refusal. It can be an IP address.
    if name.eq_ignore_ascii_case("host") {
        return true;
    }
    SENSITIVE_NAMES.iter().any(|sensitive| {
        name.as_bytes()
            .windows(sensitive.len())
            .any(|window| window.eq_ignore_ascii_case(sensitive.as_bytes()))
    })
}

const CUT: &str = "…[cut]";

/// `raw` with secret-shaped text replaced, and cut to `max` characters.
pub(crate) fn scrub(raw: &str, max: usize) -> String {
    // Scan at most twice what is kept, back to a space: a secret cut short at
    // the scan's edge would no longer look like one, and redactions that
    // shorten the text could bring it into what is kept.
    let (head, long) = match raw.char_indices().nth(max.saturating_mul(2)) {
        Some((at, _)) => {
            let head = &raw[..at];
            (&head[..head.rfind(char::is_whitespace).unwrap_or(0)], true)
        }
        None => (raw, false),
    };
    let mut text = Cow::Borrowed(head);
    if text.contains("://") {
        text = Cow::Owned(url_secrets(&text));
    }
    text = Cow::Owned(schemes(&text));
    text = Cow::Owned(keys(&text));
    if text.contains('@') {
        text = Cow::Owned(emails(&text));
    }
    let mut out = match text.char_indices().nth(max) {
        None => text.into_owned(),
        Some((at, _)) => format!("{}{CUT}", &text[..at]),
    };
    if long && !out.ends_with(CUT) {
        out.push_str(CUT);
    }
    out
}

fn key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn starts_word(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_none_or(|c| !key_char(c))
}

/// A URL's credentials (`user:pass@`), its query and fragment, and any path
/// segment shaped like a token (`/invite/…`): each can carry a secret.
fn url_secrets(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
            .unwrap_or(tail.len());
        let (url, after) = tail.split_at(end);
        let mut authority_end = url.find(['/', '?', '#']).unwrap_or(url.len());
        // A raw `/`, `?` or `#` in a password cuts the authority short of its
        // `@`: credentials run to the last `@`, one in a path too (the safe side).
        if url[..authority_end].contains(':')
            && let Some(last) = url.rfind('@')
            && last >= authority_end
        {
            // Beyond a query or fragment the apparent host could itself be a secret.
            if url[..last].contains(['?', '#']) {
                out.push_str(REDACTED);
                rest = after;
                continue;
            }
            authority_end = url[last..]
                .find(['/', '?', '#'])
                .map_or(url.len(), |end| last + end);
        }
        let (authority, path) = url.split_at(authority_end);
        match authority.rfind('@') {
            Some(at) => {
                out.push_str(REDACTED);
                out.push_str(&authority[at..]);
            }
            None => out.push_str(authority),
        }
        let path_end = path.find(['?', '#']).unwrap_or(path.len());
        for (i, segment) in path[..path_end].split('/').enumerate() {
            if i > 0 {
                out.push('/');
            }
            out.push_str(if token_like(segment) {
                REDACTED
            } else {
                segment
            });
        }
        if let Some(mark) = path[path_end..].chars().next() {
            out.push(mark);
            out.push_str(REDACTED);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Long, of a token's alphabet, with a digit and a letter: an id or a secret,
/// never a word.
fn token_like(segment: &str) -> bool {
    segment.len() >= 24
        && segment.chars().all(key_char)
        && segment.chars().any(|c| c.is_ascii_digit())
        && segment.chars().any(|c| c.is_ascii_alphabetic())
}

/// `Bearer …` and `Basic …` credentials, in any case.
fn schemes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let scheme = ["bearer ", "basic "].into_iter().find(|scheme| {
            rest.get(..scheme.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(scheme))
        });
        if let Some(scheme) = scheme
            && starts_word(text, i)
        {
            let after = scheme.len();
            let token_len = rest[after..]
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';'))
                .unwrap_or(rest.len() - after);
            if token_len > 0 {
                out.push_str(&rest[..after]);
                out.push_str(REDACTED);
                i += after + token_len;
                continue;
            }
        }
        let c = rest.chars().next().unwrap_or_default();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// Keys by their prefixes, and JWTs (`eyJ….….…`).
fn keys(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        // Only a key's or a JWT's start is scanned on from, so a long dotted
        // run is not scanned again from every word in it.
        if starts_word(text, i) {
            let key = KEY_PREFIXES.iter().any(|prefix| {
                rest.strip_prefix(prefix).is_some_and(|tail| {
                    tail.get(..MIN_KEY_TAIL)
                        .is_some_and(|head| head.chars().all(key_char))
                })
            });
            if key || rest.starts_with("eyJ") {
                let token_len = rest
                    .find(|c: char| !key_char(c) && c != '.')
                    .unwrap_or(rest.len());
                let token = &rest[..token_len];
                if key
                    || token
                        .split('.')
                        .filter(|part| !part.is_empty())
                        .nth(2)
                        .is_some()
                {
                    out.push_str(REDACTED);
                    i += token_len;
                    continue;
                }
            }
        }
        let c = rest.chars().next().unwrap_or_default();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// Anything shaped like an email address, in any script.
fn emails(text: &str) -> String {
    let local = |c: char| c.is_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-');
    let domain = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-');
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (at, _) in text.match_indices('@') {
        if at < copied {
            continue;
        }
        // Never back into what was replaced already: in `a@b.c@d.e` the
        // second `@` has no local part of its own.
        let start = text[copied..at]
            .char_indices()
            .rev()
            .take_while(|(_, c)| local(*c))
            .last()
            .map_or(at, |(i, _)| copied + i);
        let end = text[at + 1..]
            .char_indices()
            .take_while(|(_, c)| domain(*c))
            .last()
            .map_or(at + 1, |(i, c)| at + 1 + i + c.len_utf8());
        let host = text[at + 1..end].trim_end_matches('.');
        if start < at && host.contains('.') && !host.starts_with('.') {
            out.push_str(&text[copied..start]);
            out.push_str(REDACTED_EMAIL);
            copied = at + 1 + host.len();
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// Characters that could end a line, colour a terminal, or reorder or hide
/// text: line breaks, controls, the names' hidden marks, and the joiners too,
/// since a log line spells no word with them.
pub(crate) fn unsafe_char(c: char) -> bool {
    c.is_control()
        || telmoni_types::name::hidden(c)
        || matches!(c, '\u{200c}' | '\u{200d}' | '\u{2028}' | '\u{2029}')
}

/// Push `text` with every unsafe character written as an escape (`\n`, `\u{1b}`).
pub(crate) fn escape_into(out: &mut String, text: &str) {
    for c in text.chars() {
        escape_char(out, c);
    }
}

/// Push `c`, or its escape when it is unsafe.
pub(crate) fn escape_char(out: &mut String, c: char) {
    match c {
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        c if unsafe_char(c) => {
            use std::fmt::Write;
            let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
        }
        c => out.push(c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(raw: &str) -> String {
        scrub(raw, MAX_VALUE_CHARS)
    }

    /// Names that hold secrets or personal data are withheld, in any case.
    #[test]
    fn sensitive_field_names() {
        for name in [
            "password",
            "db_password",
            "client_secret",
            "token_hash",
            "Authorization",
            "set_cookie",
            "api_key",
            "APIKEY",
            "credentials",
            "private_key",
            "session_id",
            "email",
            "code_verifier",
            "webhook_signature",
            "host",
            "Host",
        ] {
            assert!(sensitive_name(name), "{name}");
        }
        for name in [
            "message",
            "person_id",
            "workspace_id",
            "status",
            "code",
            "session",
            "error",
            "route",
            "request_id",
            "subscription",
            "duration_ms",
        ] {
            assert!(!sensitive_name(name), "{name}");
        }
    }

    /// A URL keeps all but its credentials, query, fragment and token-shaped segments.
    #[test]
    fn urls_lose_credentials_and_queries() {
        assert_eq!(
            s("connect postgresql://telmoni:hunter2@127.0.0.1:5432/telmoni failed"),
            "connect postgresql://[redacted]@127.0.0.1:5432/telmoni failed"
        );
        assert_eq!(
            s("GET https://api.example.com/v1/x?code=abc&state=xyz#frag done"),
            "GET https://api.example.com/v1/x?[redacted] done"
        );
        assert_eq!(
            s("back to https://app.example.com/cb#access_token=abc"),
            "back to https://app.example.com/cb#[redacted]"
        );
        assert_eq!(
            s("smtps://user:pass@mail.example.com"),
            "smtps://[redacted]@mail.example.com"
        );
        assert_eq!(
            s("connect postgresql://telmoni:12/34@db/telmoni failed"),
            "connect postgresql://[redacted]@db/telmoni failed",
            "a password cut short at its `/`"
        );
        assert_eq!(
            s("postgresql://telmoni:p?a#ss@db.example.com:5432/telmoni"),
            "postgresql://[redacted]"
        );
        assert_eq!(
            s("https://example.com/docs/x"),
            "https://example.com/docs/x"
        );
        assert_eq!(
            s("open https://example.com/invite/Zk3pQ9vX2mL7tR4wY8bN1cD6fH0jK5sA now"),
            "open https://example.com/invite/[redacted] now"
        );
        assert_eq!(
            s("https://example.com/workspace-settings-and-members"),
            "https://example.com/workspace-settings-and-members",
            "a long word is no token"
        );
    }

    /// Bearer and Basic credentials, in any case.
    #[test]
    fn authorization_schemes() {
        assert_eq!(
            s("Authorization: Bearer abc.def-123"),
            "Authorization: Bearer [redacted]"
        );
        assert_eq!(
            s("header basic dXNlcjpwYXNz, next"),
            "header basic [redacted], next"
        );
        assert_eq!(
            s("a bearer of news"),
            "a bearer [redacted] news",
            "over-redacting is the safe side"
        );
        assert_eq!(s("unbearable"), "unbearable");
    }

    /// Provider keys and JWTs by shape, at a word's start only.
    #[test]
    fn keys_by_shape() {
        for short in ["tmc_short", "part_tmc_abcdefghijklmnop"] {
            assert_eq!(s(short), short);
        }
        assert_eq!(s(&"tmc_.".repeat(200)), "tmc_.".repeat(200));
        assert_eq!(
            s("key sk_live_0123456789abcdefABCDEF here"),
            "key [redacted] here"
        );
        assert_eq!(s("whsec_0123456789abcdef0123"), "[redacted]");
        assert_eq!(
            s("x AIzaSyA0123456789abcdefghijklmnopqrstu"),
            "x [redacted]"
        );
        assert_eq!(s("sk-proj-0123456789abcdefghij"), "[redacted]");
        assert_eq!(s("re_123456789_abcdefghijklmnop"), "[redacted]");
        for prefix in ["tmc_", "tma_", "tmr_", "tmp_"] {
            assert_eq!(
                s(&format!("token {prefix}{} here", "A1b2".repeat(11))),
                "token [redacted] here"
            );
        }
        assert_eq!(
            s("jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl end"),
            "jwt [redacted] end"
        );
        // Too short to be a key, or inside a word.
        assert_eq!(s("sk_test_short"), "sk_test_short");
        assert_eq!(
            s("failure_reason_is_unknown_to_anyone"),
            "failure_reason_is_unknown_to_anyone"
        );
        assert_eq!(
            s("ask-0123456789abcdefghijkl"),
            "ask-0123456789abcdefghijkl"
        );
    }

    /// Email addresses, wherever they appear.
    #[test]
    fn email_addresses() {
        assert_eq!(
            s("invite ada.l+test@example.co.uk sent"),
            "invite [redacted email] sent"
        );
        assert_eq!(s("<grace@example.com>"), "<[redacted email]>");
        assert_eq!(
            s("a@b.c and d@e.f"),
            "[redacted email] and [redacted email]"
        );
        assert_eq!(s("version 1.0 @ noon"), "version 1.0 @ noon");
        assert_eq!(
            s("user@localhost"),
            "user@localhost",
            "no dot: not an address"
        );
        assert_eq!(s("ends with x@example.com."), "ends with [redacted email].");
        assert_eq!(s("josé@example.com"), "[redacted email]");
        assert_eq!(s("ada@münchen.de"), "[redacted email]");
        // Two addresses run together: one is replaced, nothing breaks.
        assert_eq!(s("a@b.c@d.e"), "[redacted email]@d.e");
        assert_eq!(s("x@y.z-w@q.r"), "[redacted email]@q.r");
    }

    /// No input makes redaction panic, which would happen while logging, the panic hook included.
    #[test]
    fn redaction_never_panics() {
        let pieces = [
            "@",
            "a",
            ".",
            "é",
            "://",
            "?",
            "#",
            "x@y.z",
            "Bearer ",
            "sk_live_",
            "eyJ",
            " ",
            "/",
            "-",
            "😀",
            "\u{202e}",
            "@@",
            "a.b",
            ":",
            "0123456789abcdef",
        ];
        // xorshift64: the same strings every run.
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % below).unwrap()
        };
        for _ in 0..20_000 {
            let mut text = String::new();
            for _ in 0..next(13) {
                text.push_str(pieces[next(20)]);
            }
            for max in [1, 3, 8, 64] {
                let _ = scrub(&text, max);
            }
        }
    }

    /// Long values are cut on a character boundary, and scanned only as far as they could be kept.
    #[test]
    fn long_values_are_cut() {
        let long = "é".repeat(MAX_VALUE_CHARS + 10);
        let cut = s(&long);
        assert!(cut.ends_with(CUT));
        assert_eq!(cut.chars().count(), MAX_VALUE_CHARS + CUT.chars().count());
        let huge = format!(
            "{} sk_live_0123456789abcdefABCDEF",
            "x".repeat(10 * MAX_VALUE_CHARS)
        );
        assert!(s(&huge).ends_with(CUT));
        let secret_at_the_edge = format!(
            "{}sk_live_0123456789abcdefABCDEF",
            "x ".repeat(MAX_VALUE_CHARS / 2 - 4)
        );
        assert!(
            !s(&secret_at_the_edge).contains("sk_live"),
            "{}",
            s(&secret_at_the_edge)
        );
        // Redactions that shorten the text must not pull a key cut short at
        // the scan's edge into what is kept.
        let key = "sk_live_0123456789abcdefABCDEF";
        let shrinking = format!(
            "{} sk_live_0123456789abcd",
            format!("{key} ").repeat(2 * MAX_VALUE_CHARS / (key.len() + 1))
        );
        let kept = s(&shrinking);
        assert!(!kept.contains("sk_live"), "{kept}");
    }

    /// A second credential after a near miss is still found.
    #[test]
    fn every_occurrence_is_checked() {
        assert_eq!(
            s("xbearer abc then Bearer secret"),
            "xbearer abc then Bearer [redacted]"
        );
    }

    /// Line breaks, terminal escapes and bidi marks are written as escapes.
    #[test]
    fn unsafe_characters_are_escaped() {
        let mut out = String::new();
        escape_into(&mut out, "a\nb\r\tc\u{1b}[31md\u{202e}e\u{200b}f\u{7f}");
        assert_eq!(out, "a\\nb\\r\\tc\\u{1b}[31md\\u{202e}e\\u{200b}f\\u{7f}");
        assert!(!unsafe_char('é') && !unsafe_char(' ') && !unsafe_char('😀'));
        for mark in [
            '\u{061c}',
            '\u{200c}',
            '\u{200d}',
            '\u{2028}',
            '\u{2029}',
            '\u{206a}',
            '\u{fff9}',
            '\u{e0001}',
        ] {
            assert!(unsafe_char(mark), "{mark:?}");
        }
    }

    /// Ambiguous userinfo never makes a query or fragment visible after its last at-sign.
    #[test]
    fn a_port_or_ipv6_address_keeps_query_and_fragment_values_private() {
        assert_eq!(
            s("https://user:a@b/c@host/path"),
            "https://[redacted]@host/path"
        );
        for host in ["example.test:8443", "[::1]", "[::1]:8443"] {
            for tail in ["/docs?peer=a@host&more=value", "/#a@host/path"] {
                assert_eq!(s(&format!("https://{host}{tail}")), "https://[redacted]");
            }
            assert_eq!(
                s(&format!("https://{host}/docs/a@mirror/page?q=value")),
                "https://[redacted]@mirror/page?[redacted]"
            );
        }
    }
}
