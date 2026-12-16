//! What the audit log records: one name per kind of change, as stored and as
//! the migration's CHECK lists it.

names! {
    /// One kind of audited change, `area.verb` as stored.
    pub enum AuditAction {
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
        MemoryCreated = "memory.created",
        MemoryChanged = "memory.changed",
        MemoryRetired = "memory.retired",
        /// A proposal for the team, accepted as it was or as its reviewer edited it.
        MemoryAccepted = "memory.accepted",
        MemoryDeclined = "memory.declined",
        EvaluationRecorded = "evaluation.recorded",
    }
}

impl std::fmt::Display for AuditAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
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
