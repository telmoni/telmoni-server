//! The seams another build plugs into. The core never names that build: it
//! asks these questions, and answers "yes" unless the build installs
//! something stricter.

use async_trait::async_trait;
use telmoni_types::{Error, MachineId, PersonId, WorkspaceId, dto::Me};

/// The caps a plan sets, for the Usage page; `None` is no cap.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Limits {
    pub workspaces_per_person: Option<usize>,
}

/// A machine asking to push or pull, among its person's live registrations
/// across every workspace, itself included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncingMachine {
    pub id: MachineId,
    /// How many machines the person has registered.
    pub registered: usize,
    /// Whether it signed in before every other: the one kept when a plan
    /// allows fewer.
    pub oldest: bool,
}

/// What a workspace or person is allowed to have. The core has no limits;
/// a build that sells plans answers from what was bought.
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

    /// Called after authorization; implementations may lock policy until the
    /// write commits.
    async fn write_restriction(
        &self,
        _db: &mut sqlx::PgConnection,
        _workspace: WorkspaceId,
    ) -> Result<Option<String>, Error> {
        Ok(None)
    }

    /// Why this machine may not push or pull in this workspace. Asked after
    /// the membership check, in the scoped transaction that holds its sign-in.
    async fn sync_restriction(
        &self,
        _db: &mut sqlx::PgConnection,
        _person: PersonId,
        _workspace: WorkspaceId,
        _machine: SyncingMachine,
    ) -> Result<Option<String>, Error> {
        Ok(None)
    }

    /// The caps: shown beside what is used, and enforced by the core, the
    /// workspace made with an account counted in its owner's.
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

/// One plan an account can be on, as billing names and prices it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// What a change of plan asks for.
    pub key: String,
    pub name: String,
    /// As shown, amount and period together.
    pub price: String,
    /// The account's own.
    pub current: bool,
}

/// An account's billing, for its Billing page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BillingStatus {
    pub plans: Vec<Plan>,
    /// A line about the plan: when it renews, ends, or that a payment failed.
    pub note: Option<String>,
    /// Whether there is a payment account to manage (cards, invoices).
    pub manageable: bool,
}

/// Paying for an account. The core has none: without one, there is no
/// Billing page and nothing to pay. The public catalog is independent of
/// any person. A person manages their own account's billing alone.
#[async_trait]
pub trait Billing: Send + Sync {
    /// The plans and prices anyone may browse, in display order.
    fn public_plans(&self) -> Vec<Plan> {
        Vec::new()
    }

    async fn status(&self, person: PersonId) -> Result<BillingStatus, Error>;

    /// Where to send the browser to move `payer`'s account to `plan`; they
    /// come back to `back`.
    async fn change_plan(&self, payer: &Me, plan: &str, back: &str) -> Result<String, Error>;

    /// Where to send the browser to manage cards and invoices.
    async fn manage(&self, person: PersonId, back: &str) -> Result<String, Error>;

    /// `person` is about to be deleted: stop charging them. An error rolls
    /// the deletion back before it commits, so a deployment may refuse
    /// here, say while their plan is still being paid for. A success may
    /// still be followed by the deletion rolling back and being asked again:
    /// what this does must be safe to repeat, and the account may yet
    /// survive it.
    async fn person_deleting(&self, person: PersonId) -> Result<(), Error>;

    /// A notice from whoever takes the payments, as it came: billing checks
    /// that it is genuine. `Unauthenticated` when it is not.
    async fn notify(&self, headers: &[(String, String)], body: &str) -> Result<(), Error>;
}
