//! The shapes the server sends the UI.
//!
//! Every time is one ISO-8601 UTC instant to the second
//! (`2026-11-08T05:30:00Z`); the UI shows a day or a time from it. Every
//! `label` is what to call a person: their chosen name, else their provider's,
//! else their address, else "Someone" (`app.person_label`, the one place that
//! rule is written).

use crate::{AuditAction, InviteId, MachineId, McpGrantId, PersonId, Role, TokenHash, WorkspaceId};

/// The signed-in person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Me {
    pub id: PersonId,
    pub email: Option<String>,
    /// The provider's name for them.
    pub name: Option<String>,
    /// The name they chose here, shown in place of the provider's.
    pub display_name: Option<String>,
    pub label: String,
}

/// A workspace, with the caller's role in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSummary {
    pub id: WorkspaceId,
    pub name: String,
    pub role: Role,
    /// The one made with its owner's account, deleted only with it.
    pub is_default: bool,
}

impl WorkspaceSummary {
    /// Whether this is the caller's own default workspace: said to its
    /// owner alone, as to everyone else it is a workspace like any.
    #[must_use]
    pub fn is_own_default(&self) -> bool {
        self.is_default && self.role == Role::Owner
    }
}

/// A workspace's dashboard: when it was made, and whose it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceDetail {
    pub created_at: String,
    /// What to call its owner.
    pub owner: String,
}

/// Somebody in a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub person: PersonId,
    pub label: String,
    /// A named member's address is also shown when it matches their name.
    pub has_name: bool,
    pub email: Option<String>,
    pub role: Role,
    /// When they joined.
    pub added_at: String,
}

/// What came after a machine's last read of a workspace's feed: a page of
/// it, the place to read from next, and whether more waits there.
#[derive(Debug, Clone, PartialEq)]
pub struct Feed<T> {
    pub items: Vec<T>,
    /// The place of the last item, or the one read from when none came.
    pub cursor: i64,
    pub more: bool,
    /// When this changes, discard the cached feed and start again at zero.
    pub generation: Option<String>,
}

/// The start of a list a page cuts short: the rows it shows, and how many
/// the list holds, as searched when it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matches<T> {
    pub shown: Vec<T>,
    pub total: usize,
}

/// An invitation still waiting to be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteSummary {
    pub id: InviteId,
    pub role: Role,
    /// The address it was sent to; `None` for a link made to pass on.
    pub email: Option<String>,
    /// Hours left before it lapses, counted up; the UI words it.
    pub hours_left: i64,
}

/// What an invitation link offers, shown before it is accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvitePreview {
    pub workspace_name: String,
    pub workspace_id: WorkspaceId,
    pub role: Role,
    pub state: InviteState,
}

/// Whether an invitation can still be taken by the person looking at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteState {
    Open,
    /// They are in the workspace already, whatever became of the link.
    AlreadyMember,
    Used,
    Expired,
}

/// A credential just made: its id, and a secret shown this once and never
/// stored. `Debug` prints the id alone, and the secret is cleared on drop.
#[derive(Clone)]
pub struct Created<Id> {
    pub id: Id,
    secret: zeroize::Zeroizing<String>,
}

impl<Id> Created<Id> {
    #[must_use]
    pub fn new(id: Id, secret: String) -> Self {
        Self {
            id,
            secret: zeroize::Zeroizing::new(secret),
        }
    }

    #[must_use]
    pub fn secret(&self) -> &str {
        &self.secret
    }
}

impl<Id: std::fmt::Debug> std::fmt::Debug for Created<Id> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Created")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// One of a person's sessions: a browser's, or the CLI's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: TokenHash,
    pub user_agent: Option<String>,
    /// Where a trusted proxy said it began, if it said.
    pub location: Option<String>,
    pub signed_in_at: String,
    /// Seconds since it was last used, to the minute.
    pub idle_seconds: i64,
    pub holder: SessionHolder,
}

/// What holds a session, as the list of them names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionHolder {
    /// The browser asking.
    ThisBrowser,
    OtherBrowser,
    /// The CLI, signed in on the device page.
    Cli(Machine),
}

/// A registration and the name its owner gave it on the device page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub id: MachineId,
    pub name: Option<String>,
}

/// The live sign-in shown under Agents, without the session's token hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineSession {
    pub machine: Machine,
    pub user_agent: Option<String>,
    pub location: Option<String>,
    pub signed_in_at: String,
    pub last_seen_at: String,
}

/// A client a person let into one of their workspaces over MCP, as Privacy
/// lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedClient {
    pub grant: McpGrantId,
    /// The name the client registered with, its own words.
    pub client: String,
    pub workspace: WorkspaceId,
    pub workspace_name: String,
    pub connected_at: String,
    pub last_used_at: String,
}

/// A workspace a person owns, as deleting their account names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedWorkspace {
    pub id: WorkspaceId,
    pub name: String,
    /// Everyone in it, the owner too.
    pub members: i64,
}

/// An unread role change, visible only to the affected member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleChange {
    pub id: crate::RoleChangeId,
    pub workspace_name: String,
    pub old_role: Role,
    pub new_role: Role,
    pub changed_at: String,
}

/// An invitation sent to the person's address, waiting in their account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingInvite {
    pub id: InviteId,
    pub workspace_name: String,
    pub role: Role,
    pub invited_by: String,
    pub hours_left: i64,
}

/// One line of a workspace's audit log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEvent {
    pub at: String,
    pub actor_id: Option<PersonId>,
    pub actor: String,
    pub action: AuditAction,
    pub detail: String,
}

/// A workspace's audit log as its reader may see it: the events, or why
/// its plan does not include reading them (they are recorded either way).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditLog {
    Events(Vec<AuditEvent>),
    NotIncluded(String),
}

impl AuditLog {
    /// The events, when the plan includes reading them.
    #[must_use]
    pub fn events(self) -> Option<Vec<AuditEvent>> {
        match self {
            Self::Events(events) => Some(events),
            Self::NotIncluded(_) => None,
        }
    }
}

/// What a workspace holds, and what its viewer owns beside what they may.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    pub members: usize,
    /// How many workspaces the viewer owns, and the most they may.
    pub owned_workspaces: usize,
    pub workspaces_cap: Option<usize>,
}
