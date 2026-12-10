//! What the audit log records: one name per kind of change, as stored and as
//! the migration's CHECK lists it.

macro_rules! actions {
    ($($(#[$doc:meta])* $variant:ident = $name:literal,)*) => {
        /// One kind of audited change.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum AuditAction {
            $($(#[$doc])* $variant,)*
        }

        impl AuditAction {
            pub const ALL: &'static [AuditAction] = &[$(AuditAction::$variant,)*];

            /// `area.verb`, as stored.
            #[must_use]
            pub fn as_str(self) -> &'static str {
                match self {
                    $(AuditAction::$variant => $name,)*
                }
            }
        }
    };
}

actions! {
    WorkspaceCreated = "workspace.created",
    /// The founder's own membership, recorded with the workspace.
    MemberCreated = "member.created",
    WorkspaceRenamed = "workspace.renamed",
    MemberInvited = "member.invited",
    MemberJoined = "member.joined",
    MemberRoleChanged = "member.role_changed",
    MemberRemoved = "member.removed",
    MemberLeft = "member.left",
    MemberAccountDeleted = "member.account_deleted",
    InviteRevoked = "invite.revoked",
    InviteDeclined = "invite.declined",
}

impl std::fmt::Display for AuditAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for AuditAction {
    type Err = crate::error::Unknown;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .iter()
            .copied()
            .find(|a| a.as_str() == s)
            .ok_or(crate::error::Unknown)
    }
}

#[cfg(test)]
mod tests {
    use super::AuditAction;

    /// Every name is `area.verb`, used once, and reads back as itself.
    #[test]
    fn names_are_distinct_and_round_trip() {
        let mut seen = std::collections::HashSet::new();
        for &action in AuditAction::ALL {
            let name = action.as_str();
            assert!(seen.insert(name), "{name} twice");
            let (area, verb) = name.split_once('.').expect(name);
            for part in [area, verb] {
                assert!(
                    !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
                    "{name}"
                );
            }
            assert_eq!(name.parse(), Ok(action));
        }
        assert!("member.promoted".parse::<AuditAction>().is_err());
    }
}
