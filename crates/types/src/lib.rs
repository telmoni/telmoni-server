//! Plain data: ids, roles, and the shapes the pages render, with the few
//! pure rules every crate shares. No I/O.

use std::time::Duration;

/// An enum of names, each spelled once for serde, `as_str` and `FromStr`, so
/// a payload and a row say the same.
macro_rules! names {
    ($(#[$doc:meta])* pub enum $name:ident {
        $($(#[$variant_doc:meta])* $variant:ident = $text:literal,)*
    }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
        pub enum $name {
            $($(#[$variant_doc])* #[serde(rename = $text)] $variant,)*
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant,)*];

            #[must_use]
            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $text,)*
                }
            }
        }

        impl std::str::FromStr for $name {
            type Err = crate::error::Unknown;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::ALL
                    .iter()
                    .copied()
                    .find(|value| value.as_str() == s)
                    .ok_or(crate::error::Unknown)
            }
        }
    };
}

pub mod audit;
pub mod credential;
pub mod dto;
pub mod error;
pub mod ids;
pub mod name;
pub mod role;

pub use audit::AuditAction;
pub use error::Error;
pub use ids::{
    ConversationId, CredentialId, DeviceId, InviteId, McpClientId, McpGrantId, MembershipId,
    PersonId, RequestId, RoleChangeId, TokenHash, TurnId, WorkspaceId,
};
pub use role::{Action, Role, can};

/// How the secrets the core issues begin, so a log line's redaction can tell
/// them by shape.
pub mod prefix {
    pub const WORKSPACE_KEY: &str = "tmp_";
    /// A CLI session's bearer token.
    pub const CLI_TOKEN: &str = "tmc_";
    /// An MCP client's access token, good for an hour.
    pub const MCP_ACCESS_TOKEN: &str = "tma_";
    /// An MCP client's refresh token, replaced each time it is used.
    pub const MCP_REFRESH_TOKEN: &str = "tmr_";
}

/// Bytes as lowercase hexadecimal.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    hex::encode(bytes)
}

/// Hexadecimal, in either case, back to its bytes; `None` for anything else.
#[must_use]
pub fn unhex(text: &str) -> Option<Vec<u8>> {
    hex::decode(text).ok()
}

/// Whether a URL's `host_str()` names this machine: `localhost` in any case
/// (opaque hosts such as SMTP's keep theirs), or a loopback IP.
#[must_use]
pub fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// One label of a host name, as DNS spells it: 1 to 63 lowercase letters,
/// digits and hyphens, neither first nor last a hyphen.
#[must_use]
pub fn is_dns_label(label: &str) -> bool {
    (1..=63).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Whole milliseconds, the type of every `duration_ms` field.
#[must_use]
pub fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This machine by name or loopback address, never by look-alike text.
    #[test]
    fn only_this_machine_is_a_loopback_host() {
        for host in ["localhost", "LocalHost", "127.0.0.1", "127.0.0.2", "[::1]"] {
            assert!(is_loopback_host(host), "{host}");
        }
        for host in [
            "localhost.example.test",
            "127.0.0.1.example.test",
            "10.0.0.1",
            "[::2]",
            "[::ffff:127.0.0.1]",
            "127.1",
            "",
        ] {
            assert!(!is_loopback_host(host), "{host}");
        }
    }

    /// Hex bytes round-trip in either case and malformed input is refused.
    #[test]
    fn hex_round_trips() {
        assert_eq!(hex(&[0, 1, 0xab, 0xff]), "0001abff");
        assert_eq!(unhex("0001abff"), Some(vec![0, 1, 0xab, 0xff]));
        assert_eq!(unhex("0001ABFF"), Some(vec![0, 1, 0xab, 0xff]));
        assert_eq!(unhex(""), Some(Vec::new()));
        for bad in ["0", "zz", "0g", "é0", "+1"] {
            assert_eq!(unhex(bad), None, "{bad:?}");
        }
    }

    /// Whole milliseconds, and the largest count for a duration past it.
    #[test]
    fn millis_truncates_and_saturates() {
        assert_eq!(millis(Duration::from_micros(1_999)), 1);
        assert_eq!(millis(Duration::MAX), u64::MAX);
    }
}
