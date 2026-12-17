//! One id type per table, so a person's id is never passed for a
//! workspace's. Ids are UUIDs; the app mints v7, database events mint v4.
//! A session's is its token's hash ([`TokenHash`]).

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{Error, hex};
use hex::FromHex;

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            /// A new one, as the app mints them.
            #[must_use]
            pub fn generate() -> Self {
                Self(Uuid::now_v7())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                if deserializer.is_human_readable() {
                    String::deserialize(deserializer)?.parse().map_err(serde::de::Error::custom)
                } else {
                    Uuid::deserialize(deserializer).map(Self)
                }
            }
        }

        impl From<Uuid> for $name {
            fn from(id: Uuid) -> Self {
                Self(id)
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }

        /// Only the spelling `Display` prints names one, so a link has one
        /// spelling per id: other text, the same UUID spelled otherwise too,
        /// names nothing.
        impl std::str::FromStr for $name {
            type Err = crate::Error;
            fn from_str(s: &str) -> Result<Self, crate::Error> {
                let id: Uuid = s.parse().map_err(|_| crate::Error::NotFound)?;
                let mut printed = Uuid::encode_buffer();
                if *id.hyphenated().encode_lower(&mut printed) != *s {
                    return Err(crate::Error::NotFound);
                }
                Ok(Self(id))
            }
        }
    };
}

id!(
    /// Somebody who has signed in.
    PersonId
);
id!(
    /// A group of people and what they share.
    WorkspaceId
);
id!(
    /// An invitation to a workspace.
    InviteId
);
id!(
    /// An unread change to a member's role.
    RoleChangeId
);
id!(
    /// A form's key, or a change's from the CLI: the same one sent twice is
    /// one request.
    RequestId
);
id!(
    /// The machine registered by one CLI sign-in.
    MachineId
);
id!(
    /// A client registered to reach workspaces over MCP.
    McpClientId
);
id!(
    /// One client's access to one workspace, as a member let it in.
    McpGrantId
);
id!(
    /// A memory, by the id the machine that first wrote it gave it.
    MemoryId
);
id!(
    /// An evaluation's record, by the id the machine that ran it gave it.
    EvaluationId
);
id!(
    /// A person's conversation with the documentation assistant.
    ConversationId
);
id!(
    /// One question in a conversation, and its answer.
    TurnId
);

/// A session, a browser's or a CLI's: its token's SHA-256, which is all that
/// is stored.
/// Shown as hexadecimal (the id the list of sessions posts back), never in a
/// log line.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TokenHash([u8; 32]);

impl TokenHash {
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl From<[u8; 32]> for TokenHash {
    fn from(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

impl fmt::Display for TokenHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

impl fmt::Debug for TokenHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TokenHash(..)")
    }
}

/// A session's id from the list; text that is no id names no session.
impl FromStr for TokenHash {
    type Err = Error;

    fn from_str(id: &str) -> Result<Self, Error> {
        <[u8; 32]>::from_hex(id)
            .map(Self)
            .map_err(|_| Error::NotFound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session's id reads back as itself, and anything else names none.
    #[test]
    fn a_token_hash_round_trips_and_hides_in_debug() {
        let hash = TokenHash::from([0xab; 32]);
        assert_eq!(hash.to_string(), "ab".repeat(32));
        assert_eq!(hash.to_string().parse(), Ok(hash));
        assert_eq!("AB".repeat(32).parse(), Ok(hash));
        assert_eq!(format!("{hash:?}"), "TokenHash(..)");
        for bad in ["", "ab", &"ab".repeat(33), &"zz".repeat(32)] {
            assert_eq!(bad.parse::<TokenHash>(), Err(Error::NotFound), "{bad}");
        }
    }

    /// Text that is no UUID names nothing.
    #[test]
    fn ids_parse_as_uuids() {
        let id = PersonId::generate();
        assert_eq!(id.to_string().parse(), Ok(id));
        assert_eq!("not-an-id".parse::<PersonId>(), Err(Error::NotFound));
    }

    /// An id reads back from its printed spelling alone: the same UUID
    /// spelled any other way names nothing.
    #[test]
    fn ids_parse_only_as_printed() {
        let printed = "0193b1c2-d3e4-7f56-8a9b-0c1d2e3f4a5b";
        let id: WorkspaceId = printed.parse().unwrap();
        assert_eq!(id.to_string(), printed);
        let wire = serde::de::value::StrDeserializer::<serde::de::value::Error>::new;
        assert_eq!(WorkspaceId::deserialize(wire(printed)).unwrap(), id);
        for other in [
            "0193B1C2-D3E4-7F56-8A9B-0C1D2E3F4A5B",
            "0193b1c2-d3e4-7f56-8a9b-0C1D2E3F4A5B",
            "0193b1c2d3e47f568a9b0c1d2e3f4a5b",
            "{0193b1c2-d3e4-7f56-8a9b-0c1d2e3f4a5b}",
            "urn:uuid:0193b1c2-d3e4-7f56-8a9b-0c1d2e3f4a5b",
        ] {
            assert_eq!(
                other.parse::<WorkspaceId>(),
                Err(Error::NotFound),
                "{other}"
            );
            assert!(WorkspaceId::deserialize(wire(other)).is_err(), "{other}");
            assert_eq!(
                other.parse::<Uuid>().ok().map(WorkspaceId),
                Some(id),
                "{other}"
            );
        }
    }
}
