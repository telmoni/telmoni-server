//! Tokens handed out in links (invitations), user codes and the return-path
//! check. Browser sessions are the web framework's: it mints the cookie's
//! token and gives `Auth` only its SHA-256 to record. Either way, only hashes
//! are stored, so a leaked table cannot be replayed.

use std::net::IpAddr;

use sha2::{Digest, Sha256};
use telmoni_auth_provider::{TOKEN_LEN, is_token, new_token};

/// Sign-in and sign-up share a start allowance. A callback or a device
/// request uses its own.
#[derive(Clone, Copy)]
pub enum SignInStep {
    Start,
    Callback,
    Device,
}

impl SignInStep {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Callback => "callback",
            Self::Device => "device",
        }
    }
}

const SOURCE_BUCKETS: i32 = 5_000;

/// Only a salted bucket reaches Postgres. IPv6 privacy addresses in one
/// /64 share it, and a collision never evicts another source's attempts.
pub(crate) fn source_bucket(salt: uuid::Uuid, ip: Option<IpAddr>) -> i32 {
    let mut hash = Sha256::new();
    hash.update(salt.as_bytes());
    match ip.map(|ip| ip.to_canonical()) {
        Some(IpAddr::V4(ip)) => hash.update(ip.octets()),
        Some(IpAddr::V6(ip)) => hash.update(&ip.octets()[..8]),
        None => {}
    }
    let bytes = hash.finalize();
    i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]).rem_euclid(SOURCE_BUCKETS)
}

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

/// A CLI's sign-in through the browser on its own computer (RFC 8252): the port
/// it listens on there, its PKCE challenge (S256), and the `state` its answer
/// comes back with. Nothing is stored until the person approves.
pub struct BrowserSignIn {
    port: u16,
    challenge: String,
    state: String,
}

impl BrowserSignIn {
    /// `None` for a privileged port, or a challenge or state of another form.
    #[must_use]
    pub fn new(port: u16, challenge: &str, state: &str) -> Option<Self> {
        (port >= 1024 && is_token(challenge) && is_token(state)).then(|| Self {
            port,
            challenge: challenge.to_owned(),
            state: state.to_owned(),
        })
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    #[must_use]
    pub fn challenge(&self) -> &str {
        &self.challenge
    }

    #[must_use]
    pub fn state(&self) -> &str {
        &self.state
    }

    /// Where the browser takes the answer, a `code` or an `error`: always this
    /// computer, by number, so no name can lead elsewhere (§8.3). Both are
    /// URL-safe as they are.
    #[must_use]
    pub fn answer(&self, name: &str, value: &str) -> String {
        let Self { port, state, .. } = self;
        format!("http://127.0.0.1:{port}/callback?{name}={value}&state={state}")
    }
}

/// How many digits a deletion code has.
const DELETION_CODE_LEN: usize = 6;

/// A fresh deletion code: each digit from one of a token's six-bit
/// characters, those below 60 falling evenly on the ten digits.
#[must_use]
pub fn new_deletion_code() -> String {
    const SEXTETS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut code = String::with_capacity(DELETION_CODE_LEN);
    while code.len() < DELETION_CODE_LEN {
        let token = new_token();
        let digits = token[..TOKEN_LEN - 1]
            .chars()
            .filter_map(|c| SEXTETS.find(c))
            .filter(|&bits| bits < 60)
            .filter_map(|bits| char::from_digit(u32::try_from(bits % 10).ok()?, 10));
        code.extend(digits.take(DELETION_CODE_LEN - code.len()));
    }
    code
}

/// What a person typed as a deletion code, without spaces or hyphens;
/// `None` when that is no deletion code.
#[must_use]
pub fn deletion_code(typed: &str) -> Option<String> {
    let code: String = typed
        .chars()
        .filter(|&c| !c.is_whitespace() && c != '-')
        .collect();
    (code.len() == DELETION_CODE_LEN && code.bytes().all(|b| b.is_ascii_digit())).then_some(code)
}

/// What the database stores in place of `person`'s deletion code: salted by
/// their id, so one table of a million hashes does not answer every row.
#[must_use]
pub fn deletion_code_hash(person: uuid::Uuid, code: &str) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(person.as_bytes());
    hash.update(code.as_bytes());
    hash.finalize().into()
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
    use sqlx::PgPool;
    use telmoni_auth_provider::new_token;

    use super::*;
    use crate::test_support::{auth, blocked_waiters, repeatable_pool};
    use SignInStep::{Callback, Device, Start};

    async fn age(pool: &PgPool, seconds: f64) {
        sqlx::query(
            "UPDATE sign_in_windows SET attempts =
                 array_fill(clock_timestamp() - $1 * interval '1 second', ARRAY[cardinality(attempts)])
             WHERE cardinality(attempts) > 1",
        )
        .bind(seconds)
        .execute(pool)
        .await
        .unwrap();
    }

    // The database clock keeps advancing while a test is descheduled. Take
    // a fresh measurement if it crossed the retry header's one-second boundary.
    async fn refused(
        pool: &PgPool,
        a: &crate::Auth,
        step: SignInStep,
        source: Option<IpAddr>,
        seconds: u32,
    ) {
        let history = async || {
            sqlx::query_scalar::<_, String>(
                "SELECT attempts::text FROM sign_in_windows
                 WHERE cardinality(attempts) > 1 ORDER BY step",
            )
            .fetch_all(pool)
            .await
            .unwrap()
        };
        for _ in 0..3 {
            let start = std::time::Instant::now();
            age(pool, f64::from(60 - seconds)).await;
            let before = history().await;
            let retry = a.sign_in_retry_after(step, source).await.unwrap();
            let elapsed = start.elapsed();
            assert_eq!(history().await, before, "a refusal changed the window");
            if elapsed.as_secs() == 0 {
                assert_eq!(retry, Some(u64::from(seconds)));
                return;
            }
        }
        panic!("no measurement completed within one second");
    }

    async fn check_windows(pool: &PgPool, source: Option<IpAddr>, already_used: usize) {
        let a = auth(pool);
        for (step, limit) in [(Start, 60), (Callback, 30), (Device, 60)] {
            for _ in already_used..limit {
                assert_eq!(a.sign_in_retry_after(step, source).await.unwrap(), None);
            }
        }
        for step in [Start, Callback, Device] {
            refused(pool, &a, step, source, 60).await;
            refused(pool, &a, step, source, 48).await;
        }
        age(pool, 60.0).await;
        for step in [Start, Callback, Device] {
            assert_eq!(a.sign_in_retry_after(step, source).await.unwrap(), None);
        }
    }

    /// Each step's window slides, and a refused try never extends it.
    #[sqlx::test(migrations = "./migrations")]
    async fn starts_share_a_sliding_window_without_charging_a_refusal(pool: PgPool) {
        check_windows(&pool, None, 0).await;
        let counts: Vec<i32> =
            sqlx::query_scalar("SELECT cardinality(attempts) FROM sign_in_windows")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(counts, [1, 1, 1]);
    }

    /// A mapped IPv4 address and a temporary address in one IPv6 /64 cannot
    /// start another window on a second server.
    #[sqlx::test(migrations = "./migrations")]
    async fn sources_use_ipv6_prefixes_and_canonical_ipv4(pool: PgPool) {
        let first = auth(&pool);
        let second = auth(&pool);
        for (source, alias) in [
            ("2001:db8:1:2::1", "2001:db8:1:2::ffff"),
            ("192.0.2.1", "::ffff:192.0.2.1"),
        ] {
            let source = Some(source.parse().unwrap());
            for _ in 0..60 {
                assert_eq!(
                    first.sign_in_retry_after(Start, source).await.unwrap(),
                    None
                );
            }
            refused(&pool, &second, Start, Some(alias.parse().unwrap()), 60).await;
            age(&pool, 60.0).await;
        }
    }

    /// Filling every bucket cannot evict a live history or block unrelated sources.
    #[sqlx::test(migrations = "./migrations")]
    async fn full_bucket_storage_still_admits_new_sources_without_losing_history(pool: PgPool) {
        sqlx::query(
            "INSERT INTO sign_in_windows (bucket, step, attempts)
             SELECT n, step, ARRAY[clock_timestamp()] FROM generate_series(0, $1) n
             CROSS JOIN unnest(ARRAY['start', 'callback', 'device']) step",
        )
        .bind(SOURCE_BUCKETS - 1)
        .execute(&pool)
        .await
        .unwrap();
        let source = Some("2001:db8:1:2::1".parse().unwrap());
        check_windows(&pool, source, 1).await;
        let singles: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sign_in_windows WHERE cardinality(attempts) = 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(singles, i64::from(SOURCE_BUCKETS) * 3);
    }

    /// Two sources in one bucket share it. Neither can erase the other's attempts.
    #[sqlx::test(migrations = "./migrations")]
    async fn colliding_sources_share_limits_and_cannot_evict_a_live_counter(pool: PgPool) {
        use std::{collections::HashMap, net::Ipv6Addr};

        let a = auth(&pool);
        let mut tx = a.scoped(None).await.unwrap();
        let salt = crate::store::sign_in_salt(&mut tx).await.unwrap();
        tx.commit().await.unwrap();
        let mut seen = HashMap::new();
        let mut collision = None;
        for n in 0..=u16::try_from(SOURCE_BUCKETS).unwrap() {
            let source = Some(IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 1, n, 0, 0, 0, 1)));
            let bucket = source_bucket(salt, source);
            assert!((0..SOURCE_BUCKETS).contains(&bucket));
            if let Some(previous) = seen.insert(bucket, source) {
                collision.get_or_insert((previous, source, bucket));
            }
        }
        let (first, second, bucket) = collision.expect("more prefixes than buckets must collide");
        assert_ne!(first, second);
        for _ in 0..59 {
            assert_eq!(a.sign_in_retry_after(Start, first).await.unwrap(), None);
        }
        assert_eq!(a.sign_in_retry_after(Start, second).await.unwrap(), None);
        for source in [first, second] {
            refused(&pool, &a, Start, source, 60).await;
        }
        let other = seen.into_iter().find(|(key, _)| *key != bucket).unwrap().1;
        assert_eq!(a.sign_in_retry_after(Start, other).await.unwrap(), None);
        refused(&pool, &a, Start, first, 60).await;
        assert_eq!(a.sign_in_retry_after(Callback, first).await.unwrap(), None);
        let count: i32 = sqlx::query_scalar(
            "SELECT cardinality(attempts) FROM sign_in_windows WHERE step = 'start' AND bucket = $1",
        )
        .bind(bucket)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 60);
    }

    /// A queued attempt must see the previous writer even under repeatable-read defaults.
    #[sqlx::test(migrations = "./migrations")]
    async fn only_one_server_takes_the_last_sign_in_place(pool: PgPool) {
        let strict = repeatable_pool(&pool);
        let first = auth(&strict);
        let second = auth(&strict);
        let source = Some("192.0.2.1".parse().unwrap());
        for _ in 0..59 {
            assert_eq!(
                first.sign_in_retry_after(Device, source).await.unwrap(),
                None
            );
        }
        let mut held = pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM sign_in_windows FOR UPDATE")
            .execute(&mut *held)
            .await
            .unwrap();
        let release = async {
            blocked_waiters(&pool, &mut held, 2).await;
            held.commit().await.unwrap();
        };
        let (a, b, ()) = tokio::join!(
            first.sign_in_retry_after(Device, source),
            second.sign_in_retry_after(Device, source),
            release
        );
        let mut retries = [a.unwrap(), b.unwrap()];
        retries.sort();
        assert!(matches!(retries, [None, Some(1..=60)]));
    }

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

    /// A deletion code is six digits, every digit turns up, and it is read
    /// back with spaces or a hyphen.
    #[test]
    fn deletion_codes_draw_on_every_digit() {
        let codes: Vec<String> = (0..1000).map(|_| new_deletion_code()).collect();
        for code in &codes {
            assert_eq!(deletion_code(code).as_deref(), Some(code.as_str()));
        }
        for digit in '0'..='9' {
            assert!(codes.iter().any(|code| code.contains(digit)), "{digit}");
        }
        assert_ne!(codes[0], codes[1]);
        assert_eq!(deletion_code(" 123 456 ").as_deref(), Some("123456"));
        assert_eq!(deletion_code("123-456").as_deref(), Some("123456"));
        for bad in ["", "12345", "1234567", "12345a", "١٢٣٤٥٦"] {
            assert_eq!(deletion_code(bad), None, "{bad:?}");
        }
        let person = uuid::Uuid::from_u128(1);
        assert_ne!(
            deletion_code_hash(person, "123456"),
            deletion_code_hash(uuid::Uuid::from_u128(2), "123456"),
            "salted by the person"
        );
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
