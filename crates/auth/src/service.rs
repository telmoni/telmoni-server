//! The operations the rest of the app calls: sign in and out, workspaces and
//! their members. Every one takes the caller's id and checks it against their
//! membership, never against anything the caller said.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use futures_util::{StreamExt, stream};
use sqlx::{PgConnection, PgPool};
use telmoni_auth_provider::{
    Attempt, Email, Identity, Screen, SignIn, is_pkce_challenge, is_token, new_token,
    pkce_challenge,
};
use telmoni_types::{
    Action, AuditAction, Error, InviteId, McpClientId, McpGrantId, MembershipId, PersonId,
    RequestId, Role, RoleChangeId, TokenHash, WorkspaceId, can,
    dto::{
        AuditLog, ConnectedClient, Created, DeviceSession, IncomingInvite, InvitePreview,
        InviteSummary, Matches, Me, Member, Notification, OwnedWorkspace, RoleChange,
        SessionSummary, WorkspaceDetail, WorkspaceSummary,
    },
    name,
};

use crate::{
    seam::Entitlements,
    session,
    store::{self, database_error},
};

pub use crate::store::audit;

mod credentials;

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

async fn commit<T>(tx: Tx<'_>, value: T) -> Result<T, Error> {
    tx.commit().await.map_err(database_error)?;
    Ok(value)
}

/// Record `action` and commit, so a change and its record stand or fall
/// together; the caller then logs it under the action's own name.
async fn commit_audited(
    mut tx: Tx<'_>,
    workspace: WorkspaceId,
    action: AuditAction,
    detail: &str,
) -> Result<(), Error> {
    store::audit(&mut tx, workspace, action, detail).await?;
    commit(tx, ()).await
}

fn sign_in_email(raw: Option<&str>) -> Result<String, Error> {
    let email = raw.unwrap_or_default().trim().to_lowercase();
    let mut parts = email.split('@');
    let shaped = match (parts.next(), parts.next(), parts.next()) {
        (Some(local), Some(domain), None) => {
            !local.is_empty()
                && domain.len() >= 3
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && !domain.contains("..")
        }
        _ => false,
    };
    // No joiner either: an address has no word or emoji to join.
    if !shaped
        || email.chars().count() > 254
        || email.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || name::hidden(c)
                || matches!(c, '\u{200c}' | '\u{200d}')
        })
    {
        return Err(Error::Forbidden(
            "Your identity provider must share a valid email address.".into(),
        ));
    }
    Ok(email)
}

/// A sign-in refused for `reason`, logged without who it was.
fn sign_in_refused(reason: &'static str, message: &str) -> Error {
    tracing::info!(
        target: "telmoni_security",
        event = "auth.sign_in.refused",
        reason,
        "sign-in refused"
    );
    Error::Forbidden(message.into())
}

/// Provider sessions ended at once, at most.
const REVOCATIONS_AT_ONCE: usize = 8;

/// End each of the provider's sessions, several at once; those it failed.
async fn revoke_each(provider: &dyn SignIn, sessions: Vec<String>) -> Vec<String> {
    stream::iter(sessions)
        .map(|session| async move {
            let ended = provider.revoke_session(&session).await.is_ok();
            (!ended).then_some(session)
        })
        .buffer_unordered(REVOCATIONS_AT_ONCE)
        .filter_map(std::future::ready)
        .collect()
        .await
}

/// What a deletion asks to be typed: alone for an account that owns no
/// workspace, else before each workspace's name ([`deletion_phrase`]).
pub const DELETION_WORD: &str = "delete";

/// When deleting an account takes a code mailed to its address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeletionCodes {
    /// No mail goes from here: the typed phrases alone.
    Off,
    /// Whenever the provider verified the account's address.
    WhenVerified,
    /// Always: an account without a verified address is not deleted here.
    Required,
}

/// What deleting this account takes besides the typed phrases.
#[derive(Debug, PartialEq, Eq)]
pub enum DeletionCheck {
    Phrase,
    /// A code mailed to `email`; `sent` while one is live.
    Code {
        email: String,
        sent: bool,
    },
    /// A code is required, and there is no verified address to mail it to.
    Unavailable,
}

/// A deletion code to mail, shown nowhere else.
pub struct DeletionCodeMail {
    pub to: String,
    pub code: String,
}

/// How long a deletion code works, in minutes; the migration holds the same.
pub const DELETION_CODE_MINUTES: i64 = 15;

const NO_VERIFIED_ADDRESS: &str = "Your account has no verified email address to send a code to, so it cannot be deleted here. Ask this deployment's operator to delete it.";
const CODE_EXPIRED: &str = "That code has expired. Send a new one.";
const TOO_MANY_CODES: &str =
    "Too many wrong codes. Try again tomorrow, a day after the first wrong one.";

/// What deleting a workspace named `name` asks its owner to type, on its own
/// or with their account: each run of spaces as one, as a page shows it.
#[must_use]
pub fn deletion_phrase(name: &str) -> String {
    spaced(&format!("{DELETION_WORD} {name}"))
}

/// `text` trimmed, each run of whitespace (a no-break space too) one space.
fn spaced(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The device page refusing `person` every code, past too many that named no
/// CLI sign-in: logged by who, since someone's code may be being guessed.
fn too_many_codes(error: &Error, person: PersonId) {
    if matches!(error, Error::Conflict(_)) {
        tracing::info!(
            target: "telmoni_security",
            event = "auth.cli_sign_in.too_many_codes",
            person_id = %person,
            "device page refused: too many wrong codes"
        );
    }
}

/// A callback is for the sign-in this browser began, by the `state` its
/// cookie holds: one begun elsewhere is someone's attempt to sign this
/// browser in as them, and is refused.
fn same_browser(began: &str, state: &str) -> Result<(), Error> {
    if began == state {
        return Ok(());
    }
    Err(sign_in_refused(
        "started_in_another_browser",
        "That sign-in was not started in this browser. Start again from here.",
    ))
}

/// An invitation's address, bare, so the per-recipient limit counts the
/// inbox a transport delivers to: an ASCII dot-atom local part and a host
/// name, never a display name, quotes or an address literal.
fn invitation_email(raw: &str) -> Result<String, Error> {
    let refused = || Error::Invalid("That is not an email address.".into());
    let email = sign_in_email(Some(raw)).map_err(|_| refused())?;
    let (local, domain) = email.split_once('@').ok_or_else(refused)?;
    let atext = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-/=?^_`{|}~".contains(c);
    let bare = local.len() <= 64
        && local
            .split('.')
            .all(|atom| !atom.is_empty() && atom.chars().all(atext))
        // Lowercased already, as `sign_in_email` keeps addresses.
        && domain.split('.').all(telmoni_types::is_dns_label)
        // No top-level domain is all digits, so an IP address never passes.
        && domain
            .rsplit('.')
            .next()
            .is_some_and(|tld| tld.chars().any(|c| c.is_ascii_alphabetic()));
    if bare { Ok(email) } else { Err(refused()) }
}

/// An email-derived label can be blank or disallowed even for a verified address.
fn first_workspace_name(email: &str) -> String {
    let local = email.rsplit_once('@').map_or(email, |(local, _)| local);
    let named: String = local
        .split_once('+')
        .map_or(local, |(before, _)| before)
        .chars()
        .take(name::MAX_LEN)
        .collect();
    name::clean(&named).unwrap_or_else(|_| "Untitled workspace".to_owned())
}

#[derive(Clone, Copy)]
enum Origin {
    Provisioned,
    /// By hand, from the form `RequestId`.
    Requested(RequestId),
}

impl Origin {
    fn detail(self) -> &'static str {
        match self {
            Self::Provisioned => "auto_provision",
            Self::Requested(_) => "on_request",
        }
    }
}

/// How long an invitation link works: a week. The mail and the invite panel
/// word it from here.
pub const INVITE_TTL_HOURS: i64 = 7 * 24;
/// How long a sign-in attempt waits for its callback: `app.save_login_attempt`'s
/// interval, which the attempt's cookie lasts as long as.
pub const SIGN_IN_ATTEMPT_MINUTES: i64 = 10;
/// The most time an approved CLI has to claim its session, as set by
/// `app.answer_device_request` and `app.issue_cli_code`.
pub const DEVICE_CLAIM_WINDOW: &str = "two minutes";
/// How every transaction begins: each statement reads what committed while
/// it waited on a lock, whatever the database's default.
const READ_COMMITTED: &str = "BEGIN ISOLATION LEVEL READ COMMITTED";
/// What starts every CLI session's token.
const CLI_TOKEN_PREFIX: &str = telmoni_types::prefix::CLI_TOKEN;
/// User codes tried for a CLI's sign-in before too many are said to wait.
const USER_CODE_TRIES: usize = 4;
/// One more than a page, to learn whether more waits.
fn ask(page: usize) -> i64 {
    i64::try_from(page).map_or(i64::MAX, |n| n + 1)
}

/// A transaction on `pool` acting as `person` (or as nobody), under row-level
/// security: it drops to the `telmoni_app` role, which the policies bind,
/// and records who is acting for them to read. Every query the service runs
/// goes through one of these, as a deployment's parts do for theirs, so a
/// check forgotten in Rust is still refused by the database. Acting as nobody
/// reads no person's rows; sign-in asks about them through `app.*` functions.
/// Read committed, whatever the database's default: a check made after waiting
/// on a lock must see what the lock's last holder committed.
pub async fn scoped_on(pool: &PgPool, person: Option<PersonId>) -> Result<Tx<'static>, Error> {
    let mut tx = pool
        .begin_with(READ_COMMITTED)
        .await
        .map_err(database_error)?;
    store::act_as(&mut tx, person).await?;
    Ok(tx)
}

/// The workspace as `person` sees it, refused unless their role allows
/// `action` (`doing` words it). A stranger gets `NotFound`, never
/// `Forbidden`: a refusal must not confirm the workspace exists.
async fn workspace_allowing(
    tx: &mut Tx<'_>,
    person: PersonId,
    workspace: WorkspaceId,
    action: Action,
    doing: &str,
) -> Result<WorkspaceSummary, Error> {
    let workspace = store::workspace(tx, person, workspace).await?;
    if !can(workspace.role, action) {
        return Err(action.refusal(doing));
    }
    Ok(workspace)
}

/// Ends `person`'s account, and what it owns; how many workspaces they left.
/// Each one they belong to but do not own records their going, as leaving
/// does, while they are still a member to record it; their open invitations
/// there end with the membership, and are recorded too.
async fn end_account(mut tx: Tx<'_>, person: PersonId) -> Result<usize, Error> {
    let workspaces = store::workspaces_of(&mut tx, person).await?;
    // Each one's members lock, in one order: two accounts in each other's
    // workspaces end one after the other.
    let mut held: Vec<WorkspaceId> = workspaces.iter().map(|workspace| workspace.id).collect();
    held.sort_unstable();
    for workspace in held {
        store::lock_members(&mut tx, workspace).await?;
    }
    let mut left = 0;
    for workspace in workspaces {
        if workspace.role == Role::Owner {
            continue;
        }
        // On a savepoint: a deletion or removal that won meanwhile leaves
        // nothing to leave there, and the rest goes on.
        let mut attempt = sqlx::Connection::begin(&mut *tx)
            .await
            .map_err(database_error)?;
        match store::audit(
            &mut attempt,
            workspace.id,
            AuditAction::MemberAccountDeleted,
            "",
        )
        .await
        {
            Ok(()) => attempt.commit().await.map_err(database_error)?,
            Err(error) => {
                attempt.rollback().await.map_err(database_error)?;
                if store::member_role(&mut tx, workspace.id, person)
                    .await?
                    .is_some()
                {
                    return Err(error);
                }
                continue;
            }
        }
        store::remove_member(&mut tx, workspace.id, person).await?;
        left += 1;
    }
    // Drain writes before locking their audit actor. Deleting the person cascades
    // into these workspaces, which writers already hold while recording an event.
    sqlx::query("SELECT id FROM workspaces WHERE created_by=$1 ORDER BY id FOR UPDATE")
        .bind(person.0)
        .execute(&mut *tx)
        .await
        .map_err(database_error)?;
    // Block new acceptances and refuse a concurrent join that escaped the list.
    store::lock_person_row(&mut tx, person).await?;
    if store::workspaces_of(&mut tx, person)
        .await?
        .iter()
        .any(|workspace| workspace.role != Role::Owner)
    {
        return Err(Error::Conflict(
            "You joined a workspace while deleting your account. Delete it again.".into(),
        ));
    }
    if store::delete_person(&mut tx, person).await? == 0 {
        return Err(Error::NotFound);
    }
    commit(tx, left).await
}

/// A provider's name for someone, as stored: at most 120 characters.
fn provider_name(raw: &str) -> Option<String> {
    session::printable(raw, 120)
}

/// A CLI session's token as stored; `None` for anything not shaped like one,
/// a browser's token included.
fn cli_token_hash(token: &str) -> Option<TokenHash> {
    prefixed_hash(token, CLI_TOKEN_PREFIX)
}

/// What a code that names no CLI sign-in waiting is refused with.
fn no_sign_in_waiting() -> Error {
    Error::Invalid(
        "No sign-in is waiting for that code. Check it against the code in your client.".into(),
    )
}

/// What founding another workspace asks of its founder: a verified address,
/// and workspace sign-ups open.
async fn founding_checks(tx: &mut Tx<'_>, person: PersonId) -> Result<(), Error> {
    // One ownership change at a time per person, so no check is raced.
    store::lock_person(tx, person).await?;
    let (_, verified) = store::founder_email(tx, person).await?;
    if !verified {
        return Err(Error::Forbidden(VERIFY_EMAIL.into()));
    }
    if !store::workspace_signups_open(tx).await? {
        return Err(Error::Forbidden("Workspace sign-ups are closed.".into()));
    }
    Ok(())
}

fn require_assignable(role: Role) -> Result<(), Error> {
    if !Role::ASSIGNABLE.contains(&role) {
        return Err(Error::Invalid(
            "A workspace's owner is the person who founded it.".into(),
        ));
    }
    Ok(())
}

/// A row can disappear or a policy can refuse the write after a demotion.
fn require_change(affected: u64) -> Result<(), Error> {
    if affected == 0 {
        return Err(Error::Forbidden("That change is not allowed.".into()));
    }
    Ok(())
}

/// Refusals said in several places.
const VERIFY_EMAIL: &str = "Verify your email address to continue.";
const INVITATION_GONE: &str = "That invitation is no longer available.";
const MEMBERSHIP_GONE: &str = "That membership is no longer available.";
const DEFAULT_STAYS: &str = "Your default workspace is deleted with your account, not on its own.";
/// Logged wherever a workspace ends, so one search finds every way it can.
const WORKSPACE_DELETED: &str = "workspace.deleted";

#[derive(Clone)]
pub struct Auth {
    inner: Arc<Inner>,
    signups: bool,
    deletion_codes: DeletionCodes,
}

struct Inner {
    pool: PgPool,
    sign_in: Option<Arc<dyn SignIn>>,
    entitlements: Arc<dyn Entitlements>,
}

/// A new invitation: its link's token, shown once, the address it was
/// made for as auth stored and counted it, which is the one to mail, and
/// the workspace's name as it stood, for the mail.
pub struct NewInvite {
    pub token: String,
    pub email: Option<String>,
    pub workspace_name: String,
}

/// A live session: who holds it, and its whole seconds left.
#[derive(Clone)]
pub struct SignedIn {
    pub me: Me,
    pub seconds_left: i64,
}

/// The most addresses one MCP client registers, and the longest.
pub const MCP_REDIRECT_URIS: usize = 5;
pub const MCP_REDIRECT_URI_LEN: usize = 2000;
/// What a client that registered without a name is called.
const UNNAMED_CLIENT: &str = "Unnamed client";

/// An MCP client as its consent page names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpClient {
    pub name: String,
    pub redirect_uris: Vec<String>,
}

/// What a client is handed for its grant, once: the token to call with, the
/// one to renew it by, and the access token's seconds.
pub struct McpTokens {
    pub access: String,
    pub refresh: String,
    pub expires_in: i64,
}

/// Whom an MCP call acts for, and the one workspace its grant reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McpCaller {
    pub person: PersonId,
    pub workspace: WorkspaceId,
    pub grant: McpGrantId,
    // Recheck the same access token after the tool has its transaction locks.
    access: TokenHash,
}

/// A token with its prefix, by its hash; `None` for anything else.
fn prefixed_hash(token: &str, prefix: &str) -> Option<TokenHash> {
    token
        .strip_prefix(prefix)
        .is_some_and(is_token)
        .then(|| TokenHash::from(session::hash(token)))
}

/// A fresh token with its prefix, and its hash.
fn prefixed_token(prefix: &str) -> (String, TokenHash) {
    let token = format!("{prefix}{}", new_token());
    let hash = TokenHash::from(session::hash(&token));
    (token, hash)
}

/// A new access and refresh pair, and their hashes for the store.
fn mcp_pair() -> (String, String, store::McpHashes) {
    let (access, access_hash) = prefixed_token(telmoni_types::prefix::MCP_ACCESS_TOKEN);
    let (refresh, refresh_hash) = prefixed_token(telmoni_types::prefix::MCP_REFRESH_TOKEN);
    let hashes = store::McpHashes {
        access: access_hash,
        refresh: refresh_hash,
    };
    (access, refresh, hashes)
}

/// The CLI keeps its sign-in with it through the request's transaction.
pub struct CliSession {
    pub me: Me,
    pub seconds_left: i64,
    token: TokenHash,
}

/// Console operations act directly as the person. A CLI request must also
/// hold the device registered by its bearer.
#[derive(Clone, Copy)]
pub struct Actor {
    person: PersonId,
    cli: Option<TokenHash>,
}

impl From<PersonId> for Actor {
    fn from(person: PersonId) -> Self {
        Self { person, cli: None }
    }
}

impl From<&CliSession> for Actor {
    fn from(session: &CliSession) -> Self {
        Self {
            person: session.me.id,
            cli: Some(session.token),
        }
    }
}

/// What signing out everywhere did: how many sessions ended, the provider's
/// session this browser stood on, and why the provider left others unconfirmed.
#[derive(PartialEq, Eq)]
pub struct EndedEverywhere {
    pub ended: usize,
    pub provider_session: Option<String>,
    pub unconfirmed: Option<String>,
}

/// The count alone: the provider's session id is never shown.
impl std::fmt::Debug for EndedEverywhere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EndedEverywhere")
            .field("ended", &self.ended)
            .finish_non_exhaustive()
    }
}

/// A sign-in begun: where to send the browser, and the `state` the caller
/// must also hand the browser in a cookie, for [`Auth::finish_login`].
pub struct SignInStart {
    pub url: String,
    pub state: String,
}

/// A CLI's sign-in begun: its device code, shown to it alone, its user code,
/// and in seconds how long both last and how long between polls.
pub struct DeviceStart {
    pub device_code: String,
    pub user_code: String,
    pub expires_in: i32,
    pub interval: i32,
}

/// What a CLI's poll is answered, as RFC 8628 §3.5 has it.
pub enum DevicePoll {
    /// Nobody has answered yet.
    Pending,
    /// Polled too soon: its interval is five seconds longer from now on.
    SlowDown,
    /// Denied on the device page; the sign-in is spent.
    Denied,
    Expired,
    /// No sign-in has that device code: there never was one, or it is spent.
    Unknown,
    /// Approved: the new session's token, shown this once, and its seconds
    /// left.
    SignedIn(Created<TokenHash>, i64),
}

/// A CLI sign-in waiting on a user code, as the device page shows it.
#[derive(Clone)]
pub struct DeviceRequest {
    /// The code as it is stored.
    pub code: String,
    /// The client that asked, in its own words.
    pub user_agent: Option<String>,
    pub seconds_ago: i64,
}

/// Who a finished sign-in admitted, and the provider's own session behind
/// it, for signing out of it too.
pub struct Admitted {
    pub person: PersonId,
    pub provider_session: Option<String>,
}

/// The workspace's members page: those in it a search finds, and (for
/// those who manage members) the invitations still open.
pub struct Members {
    pub workspace: WorkspaceSummary,
    pub members: Matches<Member>,
    pub invites: Vec<InviteSummary>,
}

/// What is waiting for a person in their account: invitations to their
/// address, and changes to their roles.
pub struct Inbox {
    pub invites: Vec<IncomingInvite>,
    pub changes: Vec<RoleChange>,
}

impl Inbox {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.waiting() == 0
    }

    /// How many things wait, as the header's bell counts them.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.invites.len() + self.changes.len()
    }
}

impl Auth {
    /// `sign_in` is who signs people in; `None` leaves sign-in off.
    #[must_use]
    pub fn new(
        pool: PgPool,
        sign_in: Option<Arc<dyn SignIn>>,
        entitlements: Arc<dyn Entitlements>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                pool,
                sign_in,
                entitlements,
            }),
            signups: true,
            deletion_codes: DeletionCodes::Off,
        }
    }

    /// When deleting an account takes a mailed code; `Off` unless mail goes.
    #[must_use]
    pub fn with_deletion_codes(mut self, codes: DeletionCodes) -> Self {
        self.deletion_codes = codes;
        self
    }

    /// Closed account sign-ups still admit existing people and invited addresses.
    #[must_use]
    pub fn with_signups(mut self, enabled: bool) -> Self {
        self.signups = enabled;
        self
    }

    /// Whether people can sign themselves up: the provider has a screen for
    /// it, and account sign-ups are open.
    #[must_use]
    pub fn offers_sign_up(&self) -> bool {
        let provider = self.inner.sign_in.as_ref();
        self.signups && provider.is_some_and(|provider| provider.has_sign_up())
    }

    pub fn workspace_creation_note(&self) -> Option<&'static str> {
        self.inner.entitlements.workspace_creation_note()
    }

    /// Check deployment policy after the caller's membership has been authorized.
    pub async fn require_workspace_writable(
        &self,
        db: &mut PgConnection,
        workspace: WorkspaceId,
    ) -> Result<(), Error> {
        match self
            .inner
            .entitlements
            .write_restriction(db, workspace)
            .await?
        {
            Some(reason) => Err(Error::Restricted(reason)),
            None => Ok(()),
        }
    }

    /// Whether `person`, held by their lock, may own one more workspace under
    /// the build's cap. The cap counts the one made with their account, made
    /// yet or not: founding needs sign-ups open, so their next visit makes it.
    async fn require_workspace_capacity(
        &self,
        db: &mut PgConnection,
        person: PersonId,
    ) -> Result<(), Error> {
        let Some(cap) = self.inner.entitlements.limits().workspaces_per_person else {
            return Ok(());
        };
        let owned = store::count_owned_workspaces(db, person).await?;
        let default_to_make = usize::from(!store::has_default_workspace(db, person).await?);
        if owned + default_to_make < cap {
            return Ok(());
        }
        Err(Error::Forbidden(if cap == 1 {
            "An account can own 1 workspace.".into()
        } else {
            format!("An account can own {cap} workspaces.")
        }))
    }

    pub async fn workspace_write_restriction(
        &self,
        person: PersonId,
        workspace: WorkspaceId,
    ) -> Result<Option<String>, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let workspace = store::workspace(&mut tx, person, workspace).await?;
        let reason = self
            .inner
            .entitlements
            .write_restriction(&mut tx, workspace.id)
            .await?;
        commit(tx, reason).await
    }

    fn provider(&self) -> Result<&dyn SignIn, Error> {
        self.inner
            .sign_in
            .as_deref()
            .ok_or_else(|| Error::Forbidden("Sign-in is not configured.".into()))
    }

    /// [`scoped_on`] this service's pool.
    pub async fn scoped(&self, person: Option<PersonId>) -> Result<Tx<'static>, Error> {
        scoped_on(&self.inner.pool, person).await
    }

    // ── sign-in ─────────────────────────────────────────────────────────────

    /// Charge an attempt before contacting a provider. A refusal leaves the
    /// window unchanged and returns the seconds until its next opening.
    pub async fn sign_in_retry_after(
        &self,
        step: session::SignInStep,
        source: Option<IpAddr>,
    ) -> Result<Option<u64>, Error> {
        let mut tx = self.scoped(None).await?;
        let salt = store::sign_in_salt(&mut tx).await?;
        let bucket = session::source_bucket(salt, source);
        let retry = store::sign_in_retry_after(&mut tx, step, bucket).await?;
        commit(tx, ()).await?;
        if retry.is_some() {
            tracing::info!(
                target: "telmoni_security",
                event = "auth.rate_limited",
                step = step.name(),
                "sign-in refused: too many from one source"
            );
        }
        Ok(retry)
    }

    /// Start a sign-in: the URL to send the browser to, and the `state` that the
    /// caller must also hand the browser in a cookie, so the callback can tell
    /// the sign-in it finishes is the one this browser started. `email`, if
    /// valid, only prefills the provider's form. Where the person was going
    /// is the caller's to keep, in that cookie: nothing here stores it.
    #[tracing::instrument(level = "debug", skip_all, fields(screen = ?screen))]
    pub async fn begin_login(
        &self,
        screen: Screen,
        email: Option<&str>,
    ) -> Result<SignInStart, Error> {
        let provider = self.provider()?;
        let attempt = Attempt::start();
        let hint = email.and_then(|raw| sign_in_email(Some(raw)).ok());
        let url = provider.authorize_url(&attempt, screen, hint.as_deref())?;
        let mut tx = self.scoped(None).await?;
        store::save_attempt(
            &mut tx,
            &attempt.state,
            &attempt.nonce,
            &attempt.pkce_verifier,
        )
        .await?;
        tracing::debug!(
            event = "auth.sign_in.started",
            hinted = hint.is_some(),
            "sign-in started: off to the provider"
        );
        commit(
            tx,
            SignInStart {
                url,
                state: attempt.state,
            },
        )
        .await
    }

    /// End an abandoned sign-in. `began` is the `state` this browser's
    /// cookie holds, as for [`Self::finish_login`].
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn cancel_login(&self, began: &str, state: &str) -> Result<(), Error> {
        same_browser(began, state)?;
        let mut tx = self.scoped(None).await?;
        let attempt = store::take_attempt(&mut tx, state).await?;
        tracing::debug!(
            event = "auth.sign_in.cancelled",
            known = attempt.is_some(),
            "sign-in abandoned at the provider"
        );
        commit(tx, ()).await
    }

    /// Finish a sign-in from the callback: who signed in, and the provider's
    /// own session. `began` is the `state` this
    /// browser's cookie holds: a callback for a sign-in begun elsewhere is
    /// refused before anything is spent. The web layer then starts the
    /// session (it owns the cookie) and records it with
    /// [`Self::record_session`].
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn finish_login(
        &self,
        began: &str,
        state: &str,
        code: String,
    ) -> Result<Admitted, Error> {
        same_browser(began, state)?;
        let provider = self.provider()?;
        let mut tx = self.scoped(None).await?;
        let taken = store::take_attempt(&mut tx, state).await?;
        // Committed now, so the attempt is spent even if the exchange fails.
        let (nonce, pkce_verifier) = commit(tx, taken).await?.ok_or_else(|| {
            sign_in_refused(
                "attempt_unknown",
                "That sign-in expired or was already used. Start again.",
            )
        })?;
        let attempt = Attempt {
            state: state.to_owned(),
            nonce,
            pkce_verifier,
        };
        let started = std::time::Instant::now();
        let identity = provider.finish(code, &attempt).await?;
        tracing::debug!(
            duration_ms = telmoni_types::millis(started.elapsed()),
            verified = matches!(identity.email, Some(Email::Verified(_))),
            "the provider vouched for an identity"
        );
        let admitted = self.admit(&identity).await;
        if let (Err(Error::Forbidden(_)), Some(remote)) = (&admitted, &identity.provider_session) {
            // The provider has signed them in: left alive, its session would
            // carry "Try again" straight back to this refusal. A failure is
            // the provider's to log.
            let _ = provider.revoke_session(remote).await;
        }
        admitted
    }

    /// Whether the service takes who the provider vouched for: their account,
    /// or a refusal.
    async fn admit(&self, identity: &Identity) -> Result<Admitted, Error> {
        let address = match &identity.email {
            Some(Email::Verified(address)) => Some(address.as_str()),
            Some(Email::Unverified(_)) => {
                return Err(sign_in_refused("email_unverified", VERIFY_EMAIL));
            }
            None => None,
        };
        let email = sign_in_email(address)
            .map_err(|refusal| sign_in_refused("unusable_email", &refusal.to_string()))?;
        let name = identity.name.as_deref().and_then(provider_name);

        let mut tx = self.scoped(None).await?;
        store::lock_identity(&mut tx, &identity.issuer, &identity.subject, &email).await?;
        if store::email_held_by_other(&mut tx, &email, &identity.issuer, &identity.subject).await? {
            return Err(sign_in_refused(
                "email_held_by_another_account",
                "An account here already holds that address. Sign in with it.",
            ));
        }
        let known = store::identity_exists(&mut tx, &identity.issuer, &identity.subject).await?;
        if !self.signups && !known && !store::invited_email(&mut tx, &email).await? {
            return Err(sign_in_refused(
                "sign_ups_closed",
                "Sign-ups are closed. Ask somebody to invite you.",
            ));
        }
        let person = store::sign_in(
            &mut tx,
            &identity.issuer,
            &identity.subject,
            &email,
            // Only a verified address gets this far.
            true,
            name.as_deref(),
        )
        .await?;
        let admitted = commit(
            tx,
            Admitted {
                person,
                provider_session: identity.provider_session.clone(),
            },
        )
        .await?;
        tracing::info!(
            target: "telmoni_security",
            event = "auth.sign_in.completed",
            person_id = %person,
            new_account = !known,
            "signed in"
        );
        Ok(admitted)
    }

    /// Where to send the browser so the provider ends its session too, then
    /// comes back to `return_to`. `None`: there is nothing of the provider's
    /// to end.
    #[must_use]
    pub fn provider_logout_url(&self, provider_session: &str, return_to: &str) -> Option<String> {
        self.inner
            .sign_in
            .as_deref()?
            .logout_url(provider_session, return_to)
    }

    /// Record a session the web layer started: its token's SHA-256, never the
    /// token; when it lapses; the provider's session behind it; and its place.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn record_session(
        &self,
        person: PersonId,
        token_hash: TokenHash,
        expires_at: SystemTime,
        provider_session: Option<&str>,
        user_agent: Option<&str>,
        location: Option<&str>,
    ) -> Result<(), Error> {
        let expires = expires_at
            .duration_since(UNIX_EPOCH)
            .map_err(|_| {
                tracing::error!(
                    event = "auth.session_clock_wrong",
                    "a session would lapse before 1970: the clock is wrong"
                );
                Error::Internal
            })?
            .as_secs_f64();
        let mut tx = self.scoped(Some(person)).await?;
        store::create_session(
            &mut tx,
            token_hash,
            person,
            expires,
            provider_session,
            user_agent,
            location.and_then(session::location).as_deref(),
        )
        .await?;
        commit(tx, ()).await
    }

    /// Who the session belongs to, if it is a live one, by its token's hash,
    /// without marking it active: for a page's background loop.
    pub async fn person(&self, token_hash: Option<TokenHash>) -> Result<Option<Me>, Error> {
        let Some(token_hash) = token_hash else {
            return Ok(None);
        };
        let mut tx = self.scoped(None).await?;
        let session = store::held_session_for(&mut tx, token_hash).await?;
        commit(tx, session.map(|session| session.me)).await
    }

    /// The live session a token's hash names: who holds it, and how long it
    /// has left, in one look. `None` for a browser with no session.
    pub async fn session(&self, token_hash: Option<TokenHash>) -> Result<Option<SignedIn>, Error> {
        let Some(token_hash) = token_hash else {
            return Ok(None);
        };
        let mut tx = self.scoped(None).await?;
        let session = store::session_for(&mut tx, token_hash).await?;
        commit(tx, session).await
    }

    /// End a session, and deny the CLI sign-ins its person approved, by its
    /// token's hash: the provider's session it stood on, if any.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn logout(&self, token_hash: TokenHash) -> Result<Option<String>, Error> {
        let mut tx = self.scoped(None).await?;
        let provider_session = store::delete_session(&mut tx, token_hash).await?;
        let provider_session = commit(tx, provider_session).await?;
        tracing::info!(
            target: "telmoni_security",
            event = "auth.signed_out",
            provider_session = provider_session.is_some(),
            "signed out"
        );
        Ok(provider_session)
    }

    // ── the CLI's sign-in ───────────────────────────────────────────────────

    /// Start a CLI's sign-in (RFC 8628): a device code, kept as its hash, and a
    /// user code to answer it by; `user_agent` names the client.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn start_device_sign_in(
        &self,
        user_agent: Option<&str>,
    ) -> Result<DeviceStart, Error> {
        let device_code = new_token();
        let hash = session::hash(&device_code);
        let mut tx = self.scoped(None).await?;
        for _ in 0..USER_CODE_TRIES {
            let user_code = session::new_user_code();
            if let Some((expires_in, interval)) =
                store::start_device_sign_in(&mut tx, &hash, &user_code, user_agent).await?
            {
                commit(tx, ()).await?;
                tracing::debug!(
                    event = "auth.cli_sign_in.started",
                    "a CLI's sign-in started"
                );
                return Ok(DeviceStart {
                    device_code,
                    user_code,
                    expires_in,
                    interval,
                });
            }
        }
        // Every code drawn is another sign-in's: nearly all of them wait.
        Err(Error::Conflict(
            "Too many sign-ins are waiting. Try again in a few minutes.".into(),
        ))
    }

    /// A CLI's poll: once approved, it makes the approver's session and hands
    /// its token over this once; once denied, the sign-in is spent.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn poll_device_sign_in(
        &self,
        device_code: &str,
        location: Option<&str>,
    ) -> Result<DevicePoll, Error> {
        if !is_token(device_code) {
            return Ok(DevicePoll::Unknown);
        }
        let token = format!("{CLI_TOKEN_PREFIX}{}", new_token());
        let hash = TokenHash::from(session::hash(&token));
        let mut tx = self.scoped(None).await?;
        let (outcome, signed_in) = store::poll_device_sign_in(
            &mut tx,
            &session::hash(device_code),
            hash,
            location.and_then(session::location).as_deref(),
        )
        .await?;
        commit(tx, ()).await?;
        Ok(match (outcome.as_str(), signed_in) {
            ("authorization_pending", None) => DevicePoll::Pending,
            ("slow_down", None) => DevicePoll::SlowDown,
            ("access_denied", None) => DevicePoll::Denied,
            ("expired_token", None) => DevicePoll::Expired,
            ("invalid_grant", None) => DevicePoll::Unknown,
            ("signed_in", Some((person, seconds_left))) => {
                tracing::info!(
                    target: "telmoni_security",
                    event = "auth.cli_sign_in.completed",
                    person_id = %person,
                    "a CLI signed in"
                );
                DevicePoll::SignedIn(Created::new(hash, token), seconds_left)
            }
            _ => return Err(store::unreadable("app.poll_device_sign_in")),
        })
    }

    /// `person`, from the live browser session `browser`, lets the CLI on their
    /// own computer sign in as them: the code it redeems with the verifier of
    /// `challenge` (S256).
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn issue_cli_code(
        &self,
        person: PersonId,
        browser: TokenHash,
        challenge: &str,
        device: Option<&str>,
    ) -> Result<String, Error> {
        if !is_token(challenge) {
            return Err(Error::Invalid(
                "The client sent no usable PKCE challenge.".into(),
            ));
        }
        let device = device.and_then(|name| session::printable(name, name::MAX_LEN));
        let code = new_token();
        let mut tx = self.scoped(Some(person)).await?;
        store::issue_cli_code(
            &mut tx,
            browser,
            &session::hash(&code),
            challenge,
            device.as_deref(),
        )
        .await?;
        commit(tx, ()).await?;
        tracing::info!(
            target: "telmoni_security",
            event = "auth.cli_sign_in.approved",
            person_id = %person,
            "answered a CLI's sign-in"
        );
        Ok(code)
    }

    /// A CLI redeems the code its browser brought it: once, with the verifier
    /// it was issued for. The new session's token, shown this once, and its
    /// seconds left; `None` for anything else, the code spent.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn redeem_cli_code(
        &self,
        code: &str,
        verifier: &str,
        user_agent: Option<&str>,
        location: Option<&str>,
    ) -> Result<Option<(Created<TokenHash>, i64)>, Error> {
        if !is_token(code) {
            return Ok(None);
        }
        // A verifier RFC 7636 refuses matches no challenge, and still spends the code.
        let proof = pkce_challenge(verifier).unwrap_or_default();
        let token = format!("{CLI_TOKEN_PREFIX}{}", new_token());
        let hash = TokenHash::from(session::hash(&token));
        let mut tx = self.scoped(None).await?;
        let redeemed = store::redeem_cli_code(
            &mut tx,
            &session::hash(code),
            &proof,
            hash,
            user_agent,
            location.and_then(session::location).as_deref(),
        )
        .await?;
        let Some((person, seconds_left)) = commit(tx, redeemed).await? else {
            return Ok(None);
        };
        tracing::info!(
            target: "telmoni_security",
            event = "auth.cli_sign_in.completed",
            person_id = %person,
            "a CLI signed in"
        );
        Ok(Some((Created::new(hash, token), seconds_left)))
    }

    /// The CLI sign-in waiting on the code `typed`, for `person` to answer; a
    /// code naming none counts against them, as `app.hold_device_misses` says.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn device_request(
        &self,
        person: PersonId,
        typed: &str,
    ) -> Result<DeviceRequest, Error> {
        let code = session::user_code(typed).ok_or_else(no_sign_in_waiting)?;
        let mut tx = self.scoped(Some(person)).await?;
        let found = store::device_request(&mut tx, &code)
            .await
            .inspect_err(|e| too_many_codes(e, person))?;
        let (user_agent, seconds_ago) = commit(tx, found).await?.ok_or_else(no_sign_in_waiting)?;
        Ok(DeviceRequest {
            code,
            user_agent,
            seconds_ago,
        })
    }

    /// `person`, from the live browser session `browser`, approves or denies the
    /// CLI sign-in waiting on `typed`; refused and counted as [`Self::device_request`] is.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn answer_device_request(
        &self,
        person: PersonId,
        browser: TokenHash,
        typed: &str,
        approve: bool,
        device: Option<&str>,
    ) -> Result<(), Error> {
        let code = session::user_code(typed).ok_or_else(no_sign_in_waiting)?;
        let device = device.and_then(|name| session::printable(name, name::MAX_LEN));
        let mut tx = self.scoped(Some(person)).await?;
        let answered =
            store::answer_device_request(&mut tx, browser, &code, approve, device.as_deref())
                .await
                .inspect_err(|e| too_many_codes(e, person))?;
        // Committed either way: a miss counts.
        if !commit(tx, answered).await? {
            return Err(no_sign_in_waiting());
        }
        let event = if approve {
            "auth.cli_sign_in.approved"
        } else {
            "auth.cli_sign_in.denied"
        };
        tracing::info!(
            target: "telmoni_security",
            event,
            person_id = %person,
            "a CLI's sign-in answered"
        );
        Ok(())
    }

    /// Who a live CLI session belongs to, and its seconds left, by its
    /// token; `None` for anything else, a browser's session included.
    pub async fn cli_session(&self, token: &str) -> Result<Option<CliSession>, Error> {
        let Some(hash) = cli_token_hash(token) else {
            return Ok(None);
        };
        let mut tx = self.scoped(None).await?;
        let session = store::cli_session_for(&mut tx, hash).await?;
        commit(
            tx,
            session.map(|session| CliSession {
                me: session.me,
                seconds_left: session.seconds_left,
                token: hash,
            }),
        )
        .await
    }

    /// Sign a CLI out: end its session, by its token. Nothing says whether
    /// there was one.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn cli_logout(&self, token: &str) -> Result<(), Error> {
        let Some(hash) = cli_token_hash(token) else {
            return Ok(());
        };
        let mut tx = self.scoped(None).await?;
        let ended = store::delete_cli_session(&mut tx, hash).await?;
        if let Some(person) = commit(tx, ended).await? {
            tracing::info!(
                target: "telmoni_security",
                event = "auth.cli_signed_out",
                person_id = %person,
                "a CLI signed out"
            );
        }
        Ok(())
    }

    // ── MCP clients ─────────────────────────────────────────────────────

    /// Register a public client (RFC 7591) by its name and the addresses it
    /// may send people back to, which the caller has checked: its id, and
    /// its name as kept.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn register_mcp_client(
        &self,
        name: Option<&str>,
        redirect_uris: &[String],
    ) -> Result<(McpClientId, String), Error> {
        if redirect_uris.is_empty()
            || redirect_uris.len() > MCP_REDIRECT_URIS
            || redirect_uris
                .iter()
                .any(|uri| uri.len() > MCP_REDIRECT_URI_LEN)
        {
            return Err(Error::Invalid(format!(
                "Register one to {MCP_REDIRECT_URIS} redirect URIs, each at most {MCP_REDIRECT_URI_LEN} characters."
            )));
        }
        let name = name
            .and_then(|name| session::printable(name, name::MAX_LEN))
            .unwrap_or_else(|| UNNAMED_CLIENT.to_owned());
        let mut tx = self.scoped(None).await?;
        let client = store::register_mcp_client(&mut tx, &name, redirect_uris).await?;
        let client = commit(tx, client).await?;
        tracing::info!(
            target: "telmoni_security",
            event = "mcp.client_registered",
            client_id = %client,
            "an MCP client registered"
        );
        Ok((client, name))
    }

    /// The client a consent page names; `None` for one never registered or
    /// forgotten.
    pub async fn mcp_client(&self, client: McpClientId) -> Result<Option<McpClient>, Error> {
        let mut tx = self.scoped(None).await?;
        let found = store::mcp_client(&mut tx, client).await?;
        commit(
            tx,
            found.map(|(name, redirect_uris)| McpClient {
                name,
                redirect_uris,
            }),
        )
        .await
    }

    /// `person`, from the live browser session `browser`, lets `client` into
    /// `workspace`: the code it redeems from `redirect_uri` with the verifier
    /// of `challenge` (S256). A stranger to the workspace, or an address the
    /// client never registered, is `NotFound`.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    #[allow(clippy::too_many_arguments)]
    pub async fn issue_mcp_code(
        &self,
        person: PersonId,
        browser: TokenHash,
        client: McpClientId,
        workspace: WorkspaceId,
        redirect_uri: &str,
        challenge: &str,
    ) -> Result<String, Error> {
        if !is_pkce_challenge(challenge) {
            return Err(Error::Invalid(
                "The client sent no usable PKCE challenge.".into(),
            ));
        }
        let code = new_token();
        let mut tx = self.scoped(Some(person)).await?;
        let made = store::issue_mcp_code(
            &mut tx,
            browser,
            &session::hash(&code),
            client,
            workspace,
            redirect_uri,
            challenge,
        )
        .await?;
        if !commit(tx, made).await? {
            return Err(Error::NotFound);
        }
        tracing::info!(
            target: "telmoni_security",
            event = "mcp.client_approved",
            person_id = %person,
            workspace_id = %workspace,
            client_id = %client,
            "a member let an MCP client in"
        );
        Ok(code)
    }

    /// A client redeems its code: once, from the address and with the
    /// verifier it was issued for, and for `target`'s workspace when it names
    /// one. `None` for anything else, the code spent.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn redeem_mcp_code(
        &self,
        code: &str,
        client: McpClientId,
        redirect_uri: &str,
        verifier: &str,
        target: Option<WorkspaceId>,
    ) -> Result<Option<McpTokens>, Error> {
        if !is_token(code) {
            return Ok(None);
        }
        // A verifier §4.1 refuses matches no challenge, and still spends the code.
        let proof = pkce_challenge(verifier).unwrap_or_default();
        let (access, refresh, hashes) = mcp_pair();
        let mut tx = self.scoped(None).await?;
        let issued = store::redeem_mcp_code(
            &mut tx,
            &session::hash(code),
            client,
            redirect_uri,
            &proof,
            target,
            hashes,
        )
        .await?;
        let Some((grant, person, workspace, expires_in)) = commit(tx, issued).await? else {
            return Ok(None);
        };
        tracing::info!(
            target: "telmoni_security",
            event = "mcp.client_connected",
            person_id = %person,
            workspace_id = %workspace,
            grant_id = %grant,
            "an MCP client connected"
        );
        Ok(Some(McpTokens {
            access,
            refresh,
            expires_in,
        }))
    }

    /// A client renews its grant: a new pair, the old one spent. `None` once
    /// the grant lapsed or was revoked, or for another client's token or
    /// another workspace than `target`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn refresh_mcp_grant(
        &self,
        refresh: &str,
        client: McpClientId,
        target: Option<WorkspaceId>,
    ) -> Result<Option<McpTokens>, Error> {
        let Some(old) = prefixed_hash(refresh, telmoni_types::prefix::MCP_REFRESH_TOKEN) else {
            return Ok(None);
        };
        let (access, refresh, hashes) = mcp_pair();
        let mut tx = self.scoped(None).await?;
        let issued = store::refresh_mcp_grant(&mut tx, old, client, target, hashes).await?;
        Ok(commit(tx, issued)
            .await?
            .map(|(_, _, _, expires_in)| McpTokens {
                access,
                refresh,
                expires_in,
            }))
    }

    /// Whom a live access token acts for, and where; `None` for anything
    /// else, a CLI's or a browser's token included.
    pub async fn mcp_caller(&self, access: &str) -> Result<Option<McpCaller>, Error> {
        let Some(hash) = prefixed_hash(access, telmoni_types::prefix::MCP_ACCESS_TOKEN) else {
            return Ok(None);
        };
        let mut tx = self.scoped(None).await?;
        let grant = store::mcp_grant(&mut tx, hash).await?;
        commit(
            tx,
            grant.map(|(grant, person, workspace)| McpCaller {
                person,
                workspace,
                grant,
                access: hash,
            }),
        )
        .await
    }

    /// Why the deployment refuses this caller's next tool call, if it does.
    pub async fn mcp_call_restriction(
        &self,
        caller: &McpCaller,
    ) -> Result<Option<crate::CallRefusal>, Error> {
        self.inner
            .entitlements
            .mcp_call_restriction(caller.person, caller.workspace)
            .await
    }

    /// The caller's workspace, as its member sees it. The audit entry commits
    /// only with the read, under the same membership and grant.
    pub async fn mcp_workspace(&self, caller: McpCaller) -> Result<WorkspaceSummary, Error> {
        let mut tx = self.scoped(Some(caller.person)).await?;
        store::hold_workspace(&mut tx, caller.workspace).await?;
        store::audit_mcp(
            &mut tx,
            caller.workspace,
            caller.access,
            AuditAction::McpGetWorkspace,
        )
        .await?;
        let workspace = store::workspace(&mut tx, caller.person, caller.workspace).await?;
        commit(tx, workspace).await
    }

    /// The clients `person` let into their workspaces, newest first.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn connected_clients(&self, person: PersonId) -> Result<Vec<ConnectedClient>, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let clients = store::connected_clients(&mut tx).await?;
        commit(tx, clients).await
    }

    /// `person` ends one of their grants; another's, or one already gone, is
    /// `NotFound`.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn revoke_connected_client(
        &self,
        person: PersonId,
        grant: McpGrantId,
    ) -> Result<(), Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let ended = store::revoke_mcp_grant(&mut tx, grant).await?;
        if !commit(tx, ended).await? {
            return Err(Error::NotFound);
        }
        tracing::info!(
            target: "telmoni_security",
            event = "mcp.client_revoked",
            person_id = %person,
            grant_id = %grant,
            "a member revoked an MCP client"
        );
        Ok(())
    }

    // ── workspaces ───────────────────────────────────────────────────────

    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn workspaces(&self, person: PersonId) -> Result<Vec<WorkspaceSummary>, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let workspaces = store::workspaces_of(&mut tx, person).await?;
        commit(tx, workspaces).await
    }

    pub async fn workspace_page(
        &self,
        session: &CliSession,
        after: Option<MembershipId>,
    ) -> Result<(Vec<WorkspaceSummary>, Option<MembershipId>), Error> {
        const SIZE: usize = 100;
        let mut tx = self.scoped(Some(session.me.id)).await?;
        store::hold_device(&mut tx, session.token).await?;
        let rows = store::workspace_page(&mut tx, session.me.id, after, ask(SIZE)).await?;
        let next = (rows.len() > SIZE).then(|| rows[SIZE - 1].1);
        let page = rows
            .into_iter()
            .take(SIZE)
            .map(|(workspace, _)| workspace)
            .collect();
        commit(tx, (page, next)).await
    }

    /// The workspace, for a member. A stranger and a made-up id look alike.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn workspace(
        &self,
        person: PersonId,
        workspace: WorkspaceId,
    ) -> Result<WorkspaceSummary, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let workspace = store::workspace(&mut tx, person, workspace).await?;
        commit(tx, workspace).await
    }

    /// The workspace's dashboard, for a member: when it was made, and whose it is.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn workspace_detail(
        &self,
        person: PersonId,
        workspace: WorkspaceId,
    ) -> Result<(WorkspaceSummary, WorkspaceDetail), Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let workspace = store::workspace(&mut tx, person, workspace).await?;
        let detail = store::workspace_detail(&mut tx, workspace.id)
            .await?
            .ok_or(Error::NotFound)?;
        commit(tx, (workspace, detail)).await
    }

    /// For tests: a workspace founded without a form's request key.
    #[cfg(feature = "test-support")]
    pub async fn create_workspace(
        &self,
        person: PersonId,
        raw_name: &str,
    ) -> Result<WorkspaceSummary, Error> {
        self.create_workspace_once(person, raw_name, RequestId::generate())
            .await
    }

    /// Found another workspace from the form `request`; the founder becomes
    /// its owner. Sent again, the form founds nothing more and answers the
    /// workspace it founded.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = tracing::field::Empty))]
    pub async fn create_workspace_once(
        &self,
        actor: impl Into<Actor>,
        raw_name: &str,
        request: RequestId,
    ) -> Result<WorkspaceSummary, Error> {
        let Actor { person, cli } = actor.into();
        tracing::Span::current().record("person_id", tracing::field::display(person));
        let name = name::clean(raw_name)?;
        let mut tx = self.scoped(Some(person)).await?;
        founding_checks(&mut tx, person).await?;
        if let Some(token) = cli {
            store::hold_device(&mut tx, token).await?;
        }
        // Under the person's lock: a replay waits for the first, then finds it.
        if let Some(founded) = store::requested_workspace(&mut tx, person, request).await? {
            return commit(tx, founded).await;
        }
        self.require_workspace_capacity(&mut tx, person).await?;
        let workspace = self
            .found_workspace(&mut tx, person, &name, Origin::Requested(request))
            .await?;
        commit(tx, workspace).await
    }

    /// Initialize an authenticated console: the first visit founds the
    /// workspace made with the account, whether or not they belong to another.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn initialize_person(&self, person: PersonId) -> Result<(), Error> {
        let mut tx = self.scoped(Some(person)).await?;
        // Checked once, here: sign-in never records an unverified address.
        let (email, verified) = store::founder_email(&mut tx, person).await?;
        if !verified {
            return Err(Error::Forbidden(VERIFY_EMAIL.into()));
        }
        // Most visits find it, without waiting on the founding lock.
        if store::has_default_workspace(&mut tx, person).await? {
            return commit(tx, ()).await;
        }
        let name = first_workspace_name(&sign_in_email(email.as_deref())?);
        // Closed workspace sign-ups found nothing, and refuse nothing: the
        // person may still be invited.
        store::lock_person(&mut tx, person).await?;
        if !store::workspace_signups_open(&mut tx).await?
            || store::has_default_workspace(&mut tx, person).await?
        {
            return commit(tx, ()).await;
        }
        self.found_workspace(&mut tx, person, &name, Origin::Provisioned)
            .await?;
        commit(tx, ()).await
    }

    async fn found_workspace(
        &self,
        tx: &mut Tx<'_>,
        person: PersonId,
        name: &str,
        origin: Origin,
    ) -> Result<WorkspaceSummary, Error> {
        let id = WorkspaceId::generate();
        // The one made with the account is its default, for good.
        let is_default = matches!(origin, Origin::Provisioned);
        let request = match origin {
            Origin::Requested(request) => Some(request),
            Origin::Provisioned => None,
        };
        store::insert_workspace(tx, id, name, person, is_default, request).await?;
        store::add_member(tx, id, person, Role::Owner).await?;
        store::audit(tx, id, AuditAction::WorkspaceCreated, origin.detail()).await?;
        store::audit(tx, id, AuditAction::MemberCreated, "owner").await?;
        self.inner
            .entitlements
            .workspace_created(tx, person, id)
            .await?;
        tracing::info!(
            event = AuditAction::WorkspaceCreated.as_str(),
            workspace_id = %id,
            how = origin.detail(),
            "workspace founded"
        );
        Ok(WorkspaceSummary {
            id,
            name: name.to_owned(),
            role: Role::Owner,
            is_default,
        })
    }

    // ── members ─────────────────────────────────────────────────────────────

    /// Those in the workspace whose name or address holds `search`
    /// (everyone, for none), the first `limit` of them, and (for those who
    /// manage members) the invitations still open.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn members(
        &self,
        person: PersonId,
        workspace: WorkspaceId,
        search: &str,
        limit: i64,
    ) -> Result<Members, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let workspace = store::workspace(&mut tx, person, workspace).await?;
        let members = store::members_of(&mut tx, workspace.id, search, limit).await?;
        let invites = if can(workspace.role, Action::ManageMembers) {
            store::open_invites(&mut tx, workspace.id).await?
        } else {
            Vec::new()
        };
        commit(
            tx,
            Members {
                workspace,
                members,
                invites,
            },
        )
        .await
    }

    /// For tests: an invitation made without a form's request key; its
    /// link's token.
    #[cfg(feature = "test-support")]
    pub async fn create_invite(
        &self,
        person: PersonId,
        workspace: WorkspaceId,
        role: Role,
        email: Option<&str>,
    ) -> Result<String, Error> {
        self.create_invite_once(person, workspace, role, email, RequestId::generate())
            .await
            .map(|made| made.token)
    }

    /// Make an invitation link's token. Shown once: only its hash is kept.
    /// Sent to `email` when one is given: its owner then also finds it in
    /// their account. The caller mails the link. Replaying a submitted
    /// `request` never creates or mails a second invitation: it is refused.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person, %role))]
    pub async fn create_invite_once(
        &self,
        person: PersonId,
        workspace: WorkspaceId,
        role: Role,
        email: Option<&str>,
        request: RequestId,
    ) -> Result<NewInvite, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let workspace = workspace_allowing(
            &mut tx,
            person,
            workspace,
            Action::ManageMembers,
            "invite people",
        )
        .await?;
        let email = email
            .map(str::trim)
            .filter(|raw| !raw.is_empty())
            .map(invitation_email)
            .transpose()?;
        require_assignable(role)?;
        // Account deletion holds the sender while it ends the account.
        store::lock_person(&mut tx, person).await?;
        self.require_workspace_writable(&mut tx, workspace.id)
            .await?;
        let token = new_token();
        if !store::admit_invitation(
            &mut tx,
            workspace.id,
            request,
            role,
            email.as_deref(),
            &session::hash(&token),
        )
        .await?
        {
            // Even on replay, admission clears old invitations and usage.
            commit(tx, ()).await?;
            return Err(Error::Conflict(
                "That invitation was already created. Check pending invitations or create a new one."
                    .into(),
            ));
        }
        let detail = match &email {
            Some(e) => format!("{e}, as {role}"),
            None => format!("a link, as {role}"),
        };
        let action = AuditAction::MemberInvited;
        commit_audited(tx, workspace.id, action, &detail).await?;
        tracing::info!(
            event = action.as_str(),
            workspace_id = %workspace.id,
            addressed = email.is_some(),
            "invitation made"
        );
        Ok(NewInvite {
            token,
            email,
            workspace_name: workspace.name,
        })
    }

    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person, invite_id = %invite))]
    pub async fn revoke_invite(
        &self,
        person: PersonId,
        workspace: WorkspaceId,
        invite: InviteId,
    ) -> Result<(), Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let workspace = workspace_allowing(
            &mut tx,
            person,
            workspace,
            Action::ManageMembers,
            "revoke invitations",
        )
        .await?;
        let action = AuditAction::InviteRevoked;
        // Recorded first: it holds the workspace before the invitation, the
        // order the workspace's deletion takes them in.
        store::audit(&mut tx, workspace.id, action, "").await?;
        if store::delete_invite(&mut tx, workspace.id, invite).await? == 0 {
            return Err(Error::Conflict("That invitation is no longer open.".into()));
        }
        commit(tx, ()).await?;
        tracing::info!(event = action.as_str(), workspace_id = %workspace.id, "invitation revoked");
        Ok(())
    }

    /// What an invitation link offers. Anyone signed in who holds the token
    /// may look; holding it is the right.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn invite_preview(
        &self,
        person: PersonId,
        token: &str,
    ) -> Result<InvitePreview, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let preview = store::invite_preview(&mut tx, &session::hash(token))
            .await?
            .ok_or(Error::NotFound)?;
        commit(tx, preview).await
    }

    /// Join through an invitation. The workspace's id, to go to.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn accept_invite(&self, person: PersonId, token: &str) -> Result<WorkspaceId, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let workspace = store::accept_invite(&mut tx, &session::hash(token)).await?;
        let workspace = self.joined(tx, person, workspace).await?;
        tracing::info!(
            target: "telmoni_security",
            event = AuditAction::MemberJoined.as_str(),
            person_id = %person,
            "joined a workspace by invitation link"
        );
        Ok(workspace)
    }

    /// An acceptance's end: the workspace joined must take writes, then the
    /// joining commits. Its id.
    async fn joined(
        &self,
        mut tx: Tx<'_>,
        person: PersonId,
        workspace: WorkspaceId,
    ) -> Result<WorkspaceId, Error> {
        let workspace = store::workspace(&mut tx, person, workspace).await?;
        self.require_workspace_writable(&mut tx, workspace.id)
            .await?;
        commit(tx, workspace.id).await
    }

    /// Change a member's role. Nobody is made owner this way, and the
    /// owner's role is not changed.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person, %role))]
    pub async fn change_role(
        &self,
        person: PersonId,
        workspace: WorkspaceId,
        target: PersonId,
        role: Role,
    ) -> Result<(), Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let workspace = workspace_allowing(
            &mut tx,
            person,
            workspace,
            Action::ManageMembers,
            "change roles",
        )
        .await?;
        require_assignable(role)?;
        if role == Role::Admin {
            self.require_workspace_writable(&mut tx, workspace.id)
                .await?;
        }
        match store::member_role(&mut tx, workspace.id, target).await? {
            None => {
                return Err(Error::Conflict(MEMBERSHIP_GONE.into()));
            }
            Some(Role::Owner) => {
                return Err(Error::Forbidden(
                    "The owner's role cannot be changed: the owner is whoever founded the workspace."
                        .into(),
                ));
            }
            // Nothing to change, record or tell them.
            Some(current) if current == role => return commit(tx, ()).await,
            Some(_) => {}
        }
        let who = store::person_label(&mut tx, target).await?;
        let action = AuditAction::MemberRoleChanged;
        // A self-demotion gives up the authority that records this change.
        let detail = format!("{}, to {role}", name::isolate(&who));
        store::audit(&mut tx, workspace.id, action, &detail).await?;
        require_change(store::set_role(&mut tx, workspace.id, target, role).await?)?;
        commit(tx, ()).await?;
        tracing::info!(
            target: "telmoni_security",
            event = action.as_str(),
            workspace_id = %workspace.id,
            member_id = %target,
            %role,
            "a member's role changed"
        );
        Ok(())
    }

    /// Remove somebody, or (when `target` is the caller) leave. The owner
    /// can do neither: they delete the workspace, or their account.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn remove_member(
        &self,
        person: PersonId,
        workspace: WorkspaceId,
        target: PersonId,
    ) -> Result<(), Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let workspace = store::workspace(&mut tx, person, workspace).await?;
        let leaving = target == person;
        if !leaving && !can(workspace.role, Action::ManageMembers) {
            return Err(Action::ManageMembers.refusal("remove people"));
        }
        // Before the membership is read: one that ended while this waited
        // is found gone.
        store::lock_members(&mut tx, workspace.id).await?;
        match store::member_role(&mut tx, workspace.id, target).await? {
            None => {
                return Err(Error::Conflict(MEMBERSHIP_GONE.into()));
            }
            Some(Role::Owner) if leaving => {
                return Err(Error::Invalid(if workspace.is_default {
                    "The owner cannot leave: your default workspace ends when you delete your account."
                        .into()
                } else {
                    "The owner cannot leave: delete the workspace in its settings instead.".into()
                }));
            }
            Some(Role::Owner) => {
                return Err(Error::Forbidden("The owner cannot be removed.".into()));
            }
            Some(_) => {}
        }
        let (action, detail) = if leaving {
            (AuditAction::MemberLeft, String::new())
        } else {
            (
                AuditAction::MemberRemoved,
                store::person_label(&mut tx, target).await?,
            )
        };
        // Recorded first: a person leaving is still a member while they write it.
        store::audit(&mut tx, workspace.id, action, &detail).await?;
        require_change(store::remove_member(&mut tx, workspace.id, target).await?)?;
        commit(tx, ()).await?;
        tracing::info!(
            target: "telmoni_security",
            event = action.as_str(),
            workspace_id = %workspace.id,
            member_id = %target,
            "a member is out of the workspace"
        );
        Ok(())
    }

    // ── settings ────────────────────────────────────────────────────────────

    /// Rename. Links name the workspace by its id, so they keep working.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn rename_workspace(
        &self,
        person: PersonId,
        workspace: WorkspaceId,
        raw_name: &str,
    ) -> Result<WorkspaceSummary, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let mut workspace = workspace_allowing(
            &mut tx,
            person,
            workspace,
            Action::UpdateWorkspace,
            "rename it",
        )
        .await?;
        let name = name::clean(raw_name)?;
        self.require_workspace_writable(&mut tx, workspace.id)
            .await?;
        let previous = store::locked_workspace_name(&mut tx, workspace.id).await?;
        require_change(store::rename_workspace(&mut tx, workspace.id, &name).await?)?;
        let action = AuditAction::WorkspaceRenamed;
        if previous != name {
            let detail = format!("{} → {}", name::isolate(&previous), name::isolate(&name));
            store::audit(&mut tx, workspace.id, action, &detail).await?;
        }
        workspace.name = name;
        let workspace = commit(tx, workspace).await?;
        tracing::info!(event = action.as_str(), workspace_id = %workspace.id, "workspace renamed");
        Ok(workspace)
    }

    /// Delete a workspace and all it holds, once `confirm` is its
    /// [`deletion_phrase`]: its owner's alone, and never the one made with
    /// their account. A restriction on writes does not stop it.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn delete_workspace(
        &self,
        person: PersonId,
        workspace: WorkspaceId,
        confirm: &str,
    ) -> Result<(), Error> {
        self.end_workspace(person.into(), workspace, Some(confirm))
            .await
    }

    /// The same from a device, whose client names the workspace by its id and
    /// asks for any confirmation itself.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %session.me.id))]
    pub async fn delete_workspace_from_device(
        &self,
        session: &CliSession,
        workspace: WorkspaceId,
    ) -> Result<(), Error> {
        self.end_workspace(session.into(), workspace, None).await
    }

    async fn end_workspace(
        &self,
        Actor { person, cli }: Actor,
        workspace: WorkspaceId,
        confirm: Option<&str>,
    ) -> Result<(), Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let workspace = workspace_allowing(
            &mut tx,
            person,
            workspace,
            Action::DeleteWorkspace,
            "delete it",
        )
        .await?;
        if workspace.is_default {
            return Err(Error::Invalid(DEFAULT_STAYS.into()));
        }
        // Account deletion takes the person's lock before the workspace's.
        store::lock_person(&mut tx, person).await?;
        let name = store::locked_workspace_name(&mut tx, workspace.id).await?;
        if let Some(confirm) = confirm {
            let phrase = deletion_phrase(&name);
            if spaced(confirm) != phrase {
                return Err(Error::Invalid(format!(
                    "Type {} to confirm.",
                    name::isolate(&phrase)
                )));
            }
        }
        if let Some(token) = cli {
            store::hold_device(&mut tx, token).await?;
        }
        require_change(store::delete_workspace(&mut tx, workspace.id).await?)?;
        commit(tx, ()).await?;
        tracing::info!(
            target: "telmoni_security",
            event = WORKSPACE_DELETED,
            workspace_id = %workspace.id,
            "workspace deleted"
        );
        Ok(())
    }

    // ── account ─────────────────────────────────────────────────────────────

    /// The name to show for them; blank goes back to the provider's. Their
    /// own, so no word is refused: a real surname can read as a listed one.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn set_display_name(&self, person: PersonId, raw: &str) -> Result<(), Error> {
        let name = if raw.trim().is_empty() {
            None
        } else {
            Some(name::tidy(raw)?)
        };
        let mut tx = self.scoped(Some(person)).await?;
        store::set_display_name(&mut tx, person, name.as_deref()).await?;
        commit(tx, ()).await?;
        tracing::info!(
            event = "account.display_name_changed",
            cleared = name.is_none(),
            "display name changed"
        );
        Ok(())
    }

    /// The workspace a sign-in opens in; `None` for the one made with their
    /// account.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn set_home_workspace(
        &self,
        person: PersonId,
        workspace: Option<WorkspaceId>,
    ) -> Result<(), Error> {
        let mut tx = self.scoped(Some(person)).await?;
        // A stranger's id is not found here, rather than failing the row's policy.
        let workspace = match workspace {
            Some(id) => Some(store::workspace(&mut tx, person, id).await?.id),
            None => None,
        };
        store::set_home_workspace(&mut tx, person, workspace).await?;
        commit(tx, ()).await
    }

    /// Where a sign-in opens: their chosen workspace, else the one made
    /// with their account, else the oldest they own, else their oldest
    /// membership.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn landing_workspace(&self, person: PersonId) -> Result<Option<WorkspaceId>, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let landing = store::landing_workspace(&mut tx, person).await?;
        commit(tx, landing).await
    }

    /// The workspace chosen to open in, if any.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn home_workspace(&self, person: PersonId) -> Result<Option<WorkspaceId>, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let chosen = store::home_workspace(&mut tx, person).await?;
        commit(tx, chosen).await
    }

    /// Their live sessions; `current` is the asking browser's.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn sessions(
        &self,
        person: PersonId,
        current: TokenHash,
    ) -> Result<Vec<SessionSummary>, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let sessions = store::sessions_of(&mut tx, person, current).await?;
        commit(tx, sessions).await
    }

    /// A member's own devices, the same across their workspaces.
    pub async fn devices(
        &self,
        person: PersonId,
        workspace: WorkspaceId,
    ) -> Result<Vec<DeviceSession>, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        store::hold_workspace(&mut tx, workspace).await?;
        let devices = store::devices(&mut tx).await?;
        commit(tx, devices).await
    }

    /// End another of their sessions, by the id the list shows, and deny the
    /// CLI sign-ins they approved; this browser's own is ended by signing out.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn end_session(
        &self,
        person: PersonId,
        session: TokenHash,
        current: TokenHash,
    ) -> Result<(), Error> {
        if session == current {
            return Err(Error::Invalid(
                "Sign out to end this browser's session.".into(),
            ));
        }
        let mut tx = self.scoped(Some(person)).await?;
        // As signing out of the others does: approvals first.
        store::void_device_approvals(&mut tx).await?;
        let provider_session = store::delete_session_of(&mut tx, person, session)
            .await?
            .ok_or_else(|| Error::Conflict("That session has already ended.".into()))?;
        let provider_session = commit(tx, provider_session).await?;
        self.revoke_provider_sessions(provider_session.into_iter().collect())
            .await?;
        tracing::info!(
            target: "telmoni_security",
            event = "auth.session_ended",
            person_id = %person,
            "ended another session"
        );
        Ok(())
    }

    /// End every session of the person's, `current` too, in one transaction,
    /// and deny the CLI sign-ins they approved that are not yet sessions.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn end_all_sessions(
        &self,
        person: PersonId,
        current: TokenHash,
    ) -> Result<EndedEverywhere, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        // Approvals first, under the person's lock: a poll redeeming one
        // meanwhile is waited for, and the session it made ends with the rest.
        let voided = store::void_device_approvals(&mut tx).await?;
        let ended = store::delete_sessions_of(&mut tx, person).await?;
        let ended = commit(tx, ended).await?;
        let count = ended.len();
        let mut provider_session = None;
        let mut others = Vec::new();
        for (hash, session) in ended {
            if hash == current.as_bytes() {
                provider_session = session;
            } else {
                others.extend(session);
            }
        }
        tracing::info!(
            target: "telmoni_security",
            event = "auth.all_sessions_ended",
            person_id = %person,
            ended = count,
            approvals_denied = voided,
            "ended every session"
        );
        // This browser's goes through the provider's sign-out instead.
        let unconfirmed = match self.revoke_provider_sessions(others).await {
            Ok(()) => None,
            Err(Error::Conflict(reason)) => Some(reason),
            Err(e) => return Err(e),
        };
        Ok(EndedEverywhere {
            ended: count,
            provider_session,
            unconfirmed,
        })
    }

    /// Ask the provider to end each of its sessions, several at once, then
    /// once more for those it failed. The bound limits load on the provider.
    async fn revoke_provider_sessions(&self, sessions: Vec<String>) -> Result<(), Error> {
        let Some(provider) = self.inner.sign_in.as_deref() else {
            return Ok(());
        };
        let failed = revoke_each(provider, sessions).await;
        if failed.is_empty() || revoke_each(provider, failed).await.is_empty() {
            return Ok(());
        }
        Err(Error::Conflict(
            "The Telmoni sessions ended, but the identity provider could not confirm sign-out. \
             Sign out at your identity provider too."
                .into(),
        ))
    }

    /// Capture the provider redirect before account deletion removes the session.
    pub async fn account_logout_url(
        &self,
        person: PersonId,
        current: TokenHash,
        return_to: &str,
    ) -> Result<Option<String>, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let session = store::provider_session_of(&mut tx, person, current).await?;
        commit(
            tx,
            session.and_then(|s| self.provider_logout_url(&s, return_to)),
        )
        .await
    }

    /// The workspaces the person owns: what deleting their account deletes.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn owned_workspaces(&self, person: PersonId) -> Result<Vec<OwnedWorkspace>, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let owned = store::owned_workspaces(&mut tx, person).await?;
        commit(tx, owned).await
    }

    /// What deleting `person`'s account takes besides the typed phrases.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn deletion_check(&self, person: PersonId) -> Result<DeletionCheck, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let check = self.deletion_check_in(&mut tx, person).await?;
        commit(tx, check).await
    }

    async fn deletion_check_in(
        &self,
        tx: &mut Tx<'_>,
        person: PersonId,
    ) -> Result<DeletionCheck, Error> {
        if self.deletion_codes == DeletionCodes::Off {
            return Ok(DeletionCheck::Phrase);
        }
        let (email, verified) = store::founder_email(tx, person).await?;
        Ok(match (email.filter(|_| verified), self.deletion_codes) {
            (Some(email), _) => DeletionCheck::Code {
                email,
                sent: store::deletion_code_live(tx, person).await? == Some(true),
            },
            (None, DeletionCodes::Required) => DeletionCheck::Unavailable,
            (None, _) => DeletionCheck::Phrase,
        })
    }

    /// A new code for deleting `person`'s account, in place of any before
    /// it, to mail to the address it is for.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn new_deletion_code(&self, person: PersonId) -> Result<DeletionCodeMail, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let to = match self.deletion_check_in(&mut tx, person).await? {
            DeletionCheck::Code { email, .. } => email,
            DeletionCheck::Phrase => {
                return Err(Error::Invalid(
                    "Your account is deleted without a code.".to_owned(),
                ));
            }
            DeletionCheck::Unavailable => {
                return Err(Error::Forbidden(NO_VERIFIED_ADDRESS.to_owned()));
            }
        };
        let code = session::new_deletion_code();
        let hash = session::deletion_code_hash(person.0, &code);
        match store::put_deletion_code(&mut tx, person, &hash).await? {
            store::CodePut::Kept => commit(tx, DeletionCodeMail { to, code }).await,
            store::CodePut::TooSoon => Err(Error::Conflict(
                "A code went less than a minute ago. Wait a minute to send another.".to_owned(),
            )),
            store::CodePut::Spent => Err(Error::Forbidden(TOO_MANY_CODES.to_owned())),
        }
    }

    /// Whether `typed` is the code deleting `person`'s account takes, when it
    /// takes one. A wrong code is counted, whatever the deletion does next.
    async fn confirm_deletion_code(&self, person: PersonId, typed: &str) -> Result<(), Error> {
        let mut tx = self.scoped(Some(person)).await?;
        match self.deletion_check_in(&mut tx, person).await? {
            DeletionCheck::Phrase => return commit(tx, ()).await,
            DeletionCheck::Unavailable => {
                return Err(Error::Forbidden(NO_VERIFIED_ADDRESS.to_owned()));
            }
            DeletionCheck::Code { sent: false, .. } => {
                let expired = store::deletion_code_live(&mut tx, person).await?.is_some();
                return Err(Error::Invalid(if expired {
                    CODE_EXPIRED.to_owned()
                } else {
                    "Send yourself a code, then type it here. A code works for 15 minutes."
                        .to_owned()
                }));
            }
            DeletionCheck::Code { sent: true, .. } => {}
        }
        let Some(code) = session::deletion_code(typed) else {
            return Err(Error::Invalid(
                "Type the 6-digit code we emailed you.".to_owned(),
            ));
        };
        let hash = session::deletion_code_hash(person.0, &code);
        let check = store::check_deletion_code(&mut tx, person, &hash).await?;
        commit(tx, ()).await?;
        match check {
            store::CodeCheck::Right => Ok(()),
            store::CodeCheck::Wrong => {
                tracing::info!(
                    target: "telmoni_security",
                    event = "account.deletion_code_wrong",
                    person_id = %person,
                    "a wrong account deletion code"
                );
                Err(Error::Invalid(
                    "That code is not the one we emailed. Check it, or send a new one.".to_owned(),
                ))
            }
            store::CodeCheck::Missing => Err(Error::Invalid(CODE_EXPIRED.to_owned())),
            store::CodeCheck::Spent => Err(Error::Forbidden(TOO_MANY_CODES.to_owned())),
        }
    }

    /// Delete the account and every workspace it owns, once `typed` holds
    /// each one's `delete <name>` (`confirm` is `delete` for none), and
    /// `code` is the one mailed for it, when it takes one.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn delete_account(
        &self,
        person: PersonId,
        code: &str,
        confirm: &str,
        typed: &HashMap<WorkspaceId, String>,
    ) -> Result<(), Error> {
        self.confirm_deletion_code(person, code).await?;
        // Before any connection is taken, which the deployment may hold long.
        let _admitted = self.inner.entitlements.admit_deletion()?;
        let mut tx = self.scoped(Some(person)).await?;
        // They can found no workspace once what they own is listed, which
        // would be left without its owner.
        store::lock_person(&mut tx, person).await?;
        // What they own now, each named as typed: one gained since the page
        // was shown is refused, never deleted unconfirmed.
        let owned = store::owned_workspaces(&mut tx, person).await?;
        if owned.is_empty() && confirm.trim() != DELETION_WORD {
            return Err(Error::Invalid(format!("Type {DELETION_WORD} to confirm.")));
        }
        for workspace in &owned {
            let phrase = deletion_phrase(&workspace.name);
            if typed.get(&workspace.id).is_none_or(|t| spaced(t) != phrase) {
                return Err(Error::Invalid(format!(
                    "Type {} to delete {} with your account.",
                    name::isolate(&phrase),
                    name::isolate(&workspace.name)
                )));
            }
        }
        // The deployment first: other people's workspaces are touched only
        // once it has answered.
        self.inner
            .entitlements
            .account_deleting(&mut tx, person)
            .await?;
        let deleted = end_account(tx, person).await;
        if let Err(error) = &deleted {
            // The deployment may have let go of the account by now.
            tracing::warn!(
                event = "account.deletion_failed",
                person_id = %person,
                kind = error.kind(),
                "an account deletion failed after the deployment allowed it"
            );
        }
        let left = deleted?;
        // Each took its audit log with it: this is what stays of it.
        for workspace in &owned {
            tracing::info!(
                target: "telmoni_security",
                event = WORKSPACE_DELETED,
                workspace_id = %workspace.id,
                "workspace deleted with its owner's account"
            );
        }
        tracing::info!(
            target: "telmoni_security",
            event = "account.deleted",
            person_id = %person,
            workspaces_deleted = owned.len(),
            workspaces_left = left,
            "account deleted"
        );
        Ok(())
    }

    // ── audit log ──────────────────────────────────────────────────────────

    /// The workspace's audit log, newest first: at most `limit` lines, every
    /// line for `None`. Or why its plan does not include reading it.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn audit_log(
        &self,
        person: PersonId,
        workspace: WorkspaceId,
        limit: Option<i64>,
    ) -> Result<(WorkspaceSummary, AuditLog), Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let workspace = workspace_allowing(
            &mut tx,
            person,
            workspace,
            Action::ReadAuditLog,
            "read the audit log",
        )
        .await?;
        if let Some(why) = self
            .inner
            .entitlements
            .audit_log_not_included(workspace.id)
            .await?
        {
            return commit(tx, (workspace, AuditLog::NotIncluded(why))).await;
        }
        let events = store::audit_events(&mut tx, workspace.id, limit).await?;
        commit(tx, (workspace, AuditLog::Events(events))).await
    }

    // ── role changes ────────────────────────────────────────────────────────

    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person, change_id = %change))]
    pub async fn dismiss_role_change(
        &self,
        person: PersonId,
        change: RoleChangeId,
    ) -> Result<(), Error> {
        let mut tx = self.scoped(Some(person)).await?;
        store::dismiss_role_change(&mut tx, change).await?;
        commit(tx, ()).await
    }

    // ── invitations sent to them ────────────────────────────────────────────

    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn my_invites(&self, person: PersonId) -> Result<Vec<IncomingInvite>, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let invites = store::my_invites(&mut tx).await?;
        commit(tx, invites).await
    }

    /// Everything waiting in their account, in one look.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person))]
    pub async fn inbox(&self, person: PersonId) -> Result<Inbox, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let inbox = Inbox {
            invites: store::my_invites(&mut tx).await?,
            changes: store::role_changes(&mut tx).await?,
        };
        commit(tx, inbox).await
    }

    /// How many things wait in their account, as [`Inbox::waiting`] counts
    /// them, without loading them.
    pub async fn waiting(&self, person: PersonId) -> Result<usize, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let waiting = store::waiting(&mut tx).await?;
        commit(tx, waiting).await
    }

    /// The bell's full count and the five newest items still waiting.
    pub async fn recent_notifications(
        &self,
        person: PersonId,
    ) -> Result<Matches<Notification>, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let recent = store::recent_notifications(&mut tx).await?;
        commit(tx, recent).await
    }

    /// Join through one; the workspace's id.
    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person, invite_id = %invite))]
    pub async fn accept_my_invite(
        &self,
        person: PersonId,
        invite: InviteId,
    ) -> Result<WorkspaceId, Error> {
        let mut tx = self.scoped(Some(person)).await?;
        let id = store::accept_my_invite(&mut tx, invite)
            .await
            .map_err(|error| match error {
                Error::NotFound => Error::Conflict(INVITATION_GONE.into()),
                other => other,
            })?;
        let workspace = self.joined(tx, person, id).await?;
        tracing::info!(
            target: "telmoni_security",
            event = AuditAction::MemberJoined.as_str(),
            person_id = %person,
            invite_id = %invite,
            "joined a workspace by an invitation to their address"
        );
        Ok(workspace)
    }

    #[tracing::instrument(level = "debug", skip_all, fields(person_id = %person, invite_id = %invite))]
    pub async fn decline_my_invite(&self, person: PersonId, invite: InviteId) -> Result<(), Error> {
        let mut tx = self.scoped(Some(person)).await?;
        if !store::decline_my_invite(&mut tx, invite).await? {
            return Err(Error::Conflict(INVITATION_GONE.into()));
        }
        commit(tx, ()).await?;
        tracing::info!(
            event = AuditAction::InviteDeclined.as_str(),
            "invitation declined"
        );
        Ok(())
    }
}

#[cfg(test)]
mod admission_tests {
    use super::*;

    /// A provider's name is kept, on one line, only when something of it can be seen.
    #[test]
    fn a_provider_name_needs_visible_content() {
        for (raw, kept) in [
            ("  Ada\u{202e} Lovelace\n", Some("Ada Lovelace")),
            ("Ada\tKing,\r\n  Lovelace", Some("Ada King, Lovelace")),
            ("می\u{200c}خواهم", Some("می\u{200c}خواهم")),
            ("\u{200d}", None),
            (" \u{3164}\u{200b} ", None),
            ("", None),
        ] {
            assert_eq!(provider_name(raw).as_deref(), kept, "{raw:?}");
        }
        assert_eq!(
            provider_name(&"é".repeat(200)).unwrap().chars().count(),
            120
        );
    }
}
