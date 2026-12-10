//! A person's role in a workspace, and the one matrix that says what each
//! role may do.
//!
//! Auth decides the roles; the service asks [`can`] before it acts, so there
//! is a single permission matrix to read and to test. Row-level security
//! controls ordinary reads: membership of the workspace, whatever the role.
//! The audit log and the open invitations also require one.

use std::{fmt, str::FromStr};

use serde::Deserialize;

use crate::{Error, error::Unknown};

/// Exactly one owner per workspace (the database enforces it); the rest are
/// admins and members.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Every right. Whoever founded the workspace, for as long as it lasts.
    Owner,
    /// Runs the workspace: its people, and what it holds.
    Admin,
    /// Reads its members.
    Member,
}

impl Role {
    const ALL: [Self; 3] = [Self::Owner, Self::Admin, Self::Member];
    /// What an invitation or a role change may give: the owner is whoever
    /// founded the workspace, never a role handed out.
    pub const ASSIGNABLE: [Self; 2] = [Self::Member, Self::Admin];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Admin => "admin",
            Self::Member => "member",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Role {
    type Err = Unknown;

    fn from_str(s: &str) -> Result<Self, Unknown> {
        Self::ALL
            .into_iter()
            .find(|r| r.as_str() == s)
            .ok_or(Unknown)
    }
}

/// What somebody is trying to do inside a workspace. Reading is one only for
/// the audit log and the limits (`ReadAuditLog`) and the open invitations
/// (`ManageMembers`); what any member may do (leaving) is none: the database
/// decides it by membership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Rename it.
    UpdateWorkspace,
    /// Delete it and what it holds.
    DeleteWorkspace,
    /// Invite people, change their roles, remove them.
    ManageMembers,
    /// Read the audit log, and see the plan's limits.
    ReadAuditLog,
}

/// Who may perform an action.
#[derive(Clone, Copy)]
enum Who {
    /// The workspace's owner.
    Owner,
    /// Whoever runs the workspace: its owner and admins.
    OwnerOrAdmin,
}

impl Action {
    /// One arm per group and no wildcard: a new action does not compile until
    /// someone decides who may perform it.
    const fn who(self) -> Who {
        match self {
            Self::DeleteWorkspace => Who::Owner,
            Self::UpdateWorkspace | Self::ManageMembers | Self::ReadAuditLog => Who::OwnerOrAdmin,
        }
    }

    /// The refusal for someone who may not, "Only the owner can {doing}.",
    /// worded from the matrix so that moving an action rewords it.
    #[must_use]
    pub fn refusal(self, doing: &str) -> Error {
        let who = match self.who() {
            Who::Owner => "the owner",
            Who::OwnerOrAdmin => "an owner or admin",
        };
        Error::Forbidden(format!("Only {who} can {doing}."))
    }
}

/// May `role`, a role in the workspace, perform `action`?
#[must_use]
pub fn can(role: Role, action: Action) -> bool {
    match action.who() {
        Who::Owner => role == Role::Owner,
        Who::OwnerOrAdmin => matches!(role, Role::Owner | Role::Admin),
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, de::IntoDeserializer};

    use super::*;

    /// Each action's row, owner, admin and member: members do none of them.
    #[test]
    fn matrix() {
        use Action as A;
        let rows = [
            (A::UpdateWorkspace, [true, true, false]),
            (A::DeleteWorkspace, [true, false, false]),
            (A::ManageMembers, [true, true, false]),
            (A::ReadAuditLog, [true, true, false]),
        ];
        for (action, [owner, admin, member]) in rows {
            assert_eq!(can(Role::Owner, action), owner, "owner {action:?}");
            assert_eq!(can(Role::Admin, action), admin, "admin {action:?}");
            assert_eq!(can(Role::Member, action), member, "member {action:?}");
        }
    }

    /// A refusal names whoever the matrix lets act.
    #[test]
    fn refusals_name_who_may() {
        assert_eq!(
            Action::DeleteWorkspace.refusal("delete it"),
            Error::Forbidden("Only the owner can delete it.".into())
        );
        assert_eq!(
            Action::ManageMembers.refusal("invite people"),
            Error::Forbidden("Only an owner or admin can invite people.".into())
        );
    }

    /// `as_str`, `FromStr` and serde spell each role the same way.
    #[test]
    fn roles_round_trip() {
        for role in Role::ALL {
            assert_eq!(role.as_str().parse(), Ok(role));
            let posted =
                IntoDeserializer::<serde::de::value::Error>::into_deserializer(role.as_str());
            assert_eq!(Role::deserialize(posted), Ok(role));
        }
        assert_eq!("root".parse::<Role>(), Err(Unknown));
    }

    /// Every role but the owner's can be handed out.
    #[test]
    fn only_the_owner_is_not_assignable() {
        for role in Role::ALL {
            assert_eq!(
                Role::ASSIGNABLE.contains(&role),
                role != Role::Owner,
                "{role}"
            );
        }
    }
}
