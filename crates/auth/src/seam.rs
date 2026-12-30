//! The seams another build plugs into. The core never names that build: it
//! asks these questions, and answers "yes" unless the build installs
//! something stricter.

use std::time::Duration;

use async_trait::async_trait;
use telmoni_types::{Error, PersonId, WorkspaceId};

/// The caps a deployment sets; `None` is no cap.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Limits {
    pub workspaces_per_person: Option<usize>,
}

/// Why an MCP tool call is refused for now, and when to try again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallRefusal {
    /// Said to the client as the call's error.
    pub reason: String,
    /// When the next call may succeed: the answer's `Retry-After`.
    pub retry_after: Duration,
}

/// What a workspace or person is allowed to have. The core has no limits;
/// a deployment answers from its own settings.
#[async_trait]
pub trait Entitlements: Send + Sync {
    /// Explain creation requirements before the person submits a name.
    fn workspace_creation_note(&self) -> Option<&'static str> {
        None
    }

    /// Register deployment policy atomically with founding and its audit
    /// events. An error refuses the founding.
    async fn workspace_created(
        &self,
        _db: &mut sqlx::PgConnection,
        _person: PersonId,
        _workspace: WorkspaceId,
    ) -> Result<(), Error> {
        Ok(())
    }

    /// Asked before an account's deletion takes a database connection. What
    /// this gives is held until the deletion ends, so a deployment whose
    /// [`Self::account_deleting`] waits on a provider bounds how many wait at
    /// once. An error refuses the deletion.
    fn admit_deletion(&self) -> Result<Box<dyn Send + '_>, Error> {
        Ok(Box::new(()))
    }

    /// `person`'s account is about to end, confirmed by them: let go of what
    /// the deployment holds for it. An error refuses the deletion, before
    /// anything of theirs is touched. Locks taken on `db` last until the
    /// deletion commits. It may still roll back after a success and be asked
    /// again: what this does must be safe to repeat.
    async fn account_deleting(
        &self,
        _db: &mut sqlx::PgConnection,
        _person: PersonId,
    ) -> Result<(), Error> {
        Ok(())
    }

    /// Called after authorization; implementations may lock policy until the
    /// write commits.
    async fn write_restriction(
        &self,
        _db: &mut sqlx::PgConnection,
        _workspace: WorkspaceId,
    ) -> Result<Option<String>, Error> {
        Ok(None)
    }

    /// Why this member's client may not make another MCP tool call in this
    /// workspace now. Asked for each tool call, after the token and the
    /// membership hold; an answer counts the call.
    async fn mcp_call_restriction(
        &self,
        _person: PersonId,
        _workspace: WorkspaceId,
    ) -> Result<Option<CallRefusal>, Error> {
        Ok(None)
    }

    /// The caps, enforced by the core, the workspace made with an account
    /// counted in its owner's.
    fn limits(&self) -> Limits {
        Limits::default()
    }

    /// Why this workspace may not read its audit log, said to its owner
    /// and admins; `None` when it may. Events are recorded either way.
    async fn audit_log_not_included(
        &self,
        _workspace: WorkspaceId,
    ) -> Result<Option<String>, Error> {
        Ok(None)
    }
}

/// The core's answer: no limits.
pub struct NoLimits;

impl Entitlements for NoLimits {}
