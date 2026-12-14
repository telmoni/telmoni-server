//! Every SQL statement. Plain functions over a connection, so the service can
//! run several in one transaction.

use std::collections::HashMap;

use sqlx::{FromRow, PgConnection};
use telmoni_types::{
    AuditAction, Error, EvaluationId, InviteId, MemoryId, PersonId, RequestId, Role, RoleChangeId,
    TokenHash, WorkspaceId,
    dto::{
        AuditEvent, IncomingInvite, InvitePreview, InviteState, InviteSummary, Matches, Me, Member,
        OwnedWorkspace, RoleChange, SessionHolder, SessionSummary, WorkspaceDetail,
        WorkspaceSummary,
    },
    evaluation::{AgentTally, Evaluation, KindTally, Recorded, Run, Tests},
    memory::{Audience, Memory, Scope, Source, State as MemoryState, Version, View},
};
use uuid::Uuid;

use crate::service::SignedIn;

/// Whether the database holds exactly this build's tables, asked as the app:
/// the core's and then `build`'s own, each migration applied, by its
/// checksum, and none this build lacks. A database never migrated, or
/// migrated before the app could ask, is not.
///
/// # Errors
/// A migration log cannot be read for another reason.
pub async fn schema_is_current(
    app: &sqlx::PgPool,
    build: Option<&sqlx::migrate::Migrator>,
) -> Result<bool, sqlx::Error> {
    if !applied_as_built(app, &crate::migrator()).await? {
        return Ok(false);
    }
    match build {
        Some(build) => applied_as_built(app, build).await,
        None => Ok(true),
    }
}

/// Whether `migrator`'s log, which the app must be granted to read, holds
/// exactly its migrations.
async fn applied_as_built(
    app: &sqlx::PgPool,
    migrator: &sqlx::migrate::Migrator,
) -> Result<bool, sqlx::Error> {
    // The log's name is the build's own code, never input; sqlx keeps it
    // only in this field.
    let applied: Vec<(i64, Vec<u8>)> = match sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT version, checksum FROM {} WHERE success ORDER BY version",
        migrator.table_name
    )))
    .fetch_all(app)
    .await
    {
        Ok(applied) => applied,
        // No log, or one the app may not read.
        Err(e)
            if e.as_database_error()
                .and_then(|db| db.code())
                .is_some_and(|code| matches!(&*code, "42P01" | "42501")) =>
        {
            return Ok(false);
        }
        Err(e) => return Err(e),
    };
    let embedded: Vec<(i64, &[u8])> = migrator
        .iter()
        .filter(|migration| !migration.migration_type.is_down_migration())
        .map(|migration| (migration.version, &*migration.checksum))
        .collect();
    Ok(applied.len() == embedded.len()
        && applied
            .iter()
            .zip(&embedded)
            .all(|((version, checksum), (wanted, sum))| version == wanted && checksum == sum))
}

/// Whether row-level security binds the app's login and `telmoni_app`, the
/// role its queries run as: neither is a superuser, may bypass it, or is (or
/// belongs to) the tables' owner.
///
/// # Errors
/// The roles cannot be read.
pub async fn login_is_bound(app: &sqlx::PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT NOT bool_or(r.rolsuper OR r.rolbypassrls OR pg_has_role(r.oid, c.relowner, 'MEMBER'))
         FROM pg_roles r, pg_class c
         WHERE r.rolname IN (session_user, 'telmoni_app') AND c.oid = 'public.persons'::regclass",
    )
    .fetch_one(app)
    .await
}

/// A failed query as the person sees it, `Internal`, logged with its SQL
/// diagnostics: never error text, which may quote stored values.
pub fn database_error(e: sqlx::Error) -> Error {
    match e.as_database_error() {
        Some(db) => tracing::error!(
            event = "database.failed",
            code = db.code().as_deref(),
            constraint = db.constraint(),
            table = db.table(),
            "a database operation failed"
        ),
        None => {
            let kind = match e {
                sqlx::Error::PoolTimedOut => "pool_timeout",
                sqlx::Error::PoolClosed => "pool_closed",
                sqlx::Error::RowNotFound => "missing_row",
                sqlx::Error::Io(_) | sqlx::Error::Tls(_) => "connection",
                sqlx::Error::Decode(_) | sqlx::Error::ColumnDecode { .. } => "decode",
                _ => "other",
            };
            tracing::error!(
                event = "database.failed",
                kind,
                "a database operation failed"
            );
        }
    }
    Error::Internal
}

/// A `count(*)`, a bigint that is never negative.
fn count(n: i64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// A stored value that fails its own rule, which is the database's fault:
/// logged once by the column it came from, never with the value.
pub(crate) fn unreadable(column: &'static str) -> Error {
    tracing::error!(
        event = "database.unreadable_value",
        column,
        "a stored value fails its rule"
    );
    Error::Internal
}

/// A stored name (a role, a kind) read back as its type, or the column named
/// as unreadable.
fn stored<T: std::str::FromStr>(column: &'static str, text: &str) -> Result<T, Error> {
    text.parse().map_err(|_| unreadable(column))
}

/// Drop to `telmoni_app`, which the policies bind, acting as `person` (or
/// nobody) until the transaction ends: `Auth::scoped_on`'s first statements.
pub async fn act_as(db: &mut PgConnection, person: Option<PersonId>) -> Result<(), Error> {
    sqlx::query("SET LOCAL ROLE telmoni_app")
        .execute(&mut *db)
        .await
        .map_err(database_error)?;
    sqlx::query("SELECT set_config('app.person_id', $1, true)")
        .bind(person.map_or_else(String::new, |p| p.0.to_string()))
        .execute(db)
        .await
        .map_err(database_error)?;
    Ok(())
}

/// Wait for the advisory lock `sql` takes on `id`, held until the
/// transaction ends.
async fn xact_lock(db: &mut PgConnection, sql: &'static str, id: Uuid) -> Result<(), Error> {
    sqlx::query(sql)
        .bind(id)
        .execute(db)
        .await
        .map_err(database_error)?;
    Ok(())
}

/// For the `app.*` functions, which raise errors meant for people: their
/// SQLSTATE says which kind, their message says what happened.
pub fn raised(e: sqlx::Error) -> Error {
    if let Some(db) = e.as_database_error() {
        let message = db.message().to_owned();
        match db.code().as_deref() {
            Some("P0002") => return Error::NotFound,
            Some("22023") => return Error::Invalid(message),
            Some("42501") => return Error::Forbidden(message),
            // A cap reached: nothing more fits until something goes.
            Some("54000") => return Error::Conflict(message),
            _ => {}
        }
    }
    database_error(e)
}

// ── sign-in ─────────────────────────────────────────────────────────────────

pub async fn sign_in_salt(db: &mut PgConnection) -> Result<Uuid, Error> {
    sqlx::query_scalar("SELECT app.sign_in_salt()")
        .fetch_one(db)
        .await
        .map_err(database_error)
}

pub async fn sign_in_retry_after(
    db: &mut PgConnection,
    step: crate::session::SignInStep,
    bucket: i32,
) -> Result<Option<u64>, Error> {
    let seconds: Option<i32> = sqlx::query_scalar("SELECT app.sign_in_retry_after($1, $2)")
        .bind(step.name())
        .bind(bucket)
        .fetch_one(db)
        .await
        .map_err(database_error)?;
    seconds
        .map(u64::try_from)
        .transpose()
        .map_err(|_| unreadable("sign_in_retry_after"))
}

pub async fn save_attempt(
    db: &mut PgConnection,
    state: &str,
    nonce: &str,
    verifier: &str,
) -> Result<(), Error> {
    sqlx::query("SELECT app.save_login_attempt($1, $2, $3)")
        .bind(state)
        .bind(nonce)
        .bind(verifier)
        .execute(db)
        .await
        .map_err(database_error)?;
    Ok(())
}

/// One-time: the attempt is deleted as it is read, so a callback replays nothing.
pub async fn take_attempt(
    db: &mut PgConnection,
    state: &str,
) -> Result<Option<(String, String)>, Error> {
    sqlx::query_as("SELECT nonce, pkce_verifier FROM app.take_login_attempt($1)")
        .bind(state)
        .fetch_optional(db)
        .await
        .map_err(database_error)
}

/// Record who the provider vouched for, new or returning (`app.sign_in`):
/// their id.
pub async fn sign_in(
    db: &mut PgConnection,
    issuer: &str,
    subject: &str,
    email: &str,
    email_verified: bool,
    name: Option<&str>,
) -> Result<PersonId, Error> {
    sqlx::query("SELECT app.forget_expired_sessions()")
        .execute(&mut *db)
        .await
        .map_err(database_error)?;
    let id: Uuid = sqlx::query_scalar("SELECT app.sign_in($1, $2, $3, $4, $5, $6)")
        .bind(PersonId::generate().0)
        .bind(issuer)
        .bind(subject)
        .bind(email)
        .bind(email_verified)
        .bind(name)
        .fetch_one(db)
        .await
        .map_err(database_error)?;
    Ok(id.into())
}

/// One sign-in at a time for an identity, and for an address.
pub async fn lock_identity(
    db: &mut PgConnection,
    issuer: &str,
    subject: &str,
    email: &str,
) -> Result<(), Error> {
    sqlx::query(
        "SELECT pg_advisory_xact_lock(app.identity_lock($1, $2)),
                pg_advisory_xact_lock(app.address_lock($3))",
    )
    .bind(issuer)
    .bind(subject)
    .bind(email)
    .execute(db)
    .await
    .map_err(database_error)?;
    Ok(())
}

pub async fn identity_exists(
    db: &mut PgConnection,
    issuer: &str,
    subject: &str,
) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT app.identity_known($1, $2)")
        .bind(issuer)
        .bind(subject)
        .fetch_one(db)
        .await
        .map_err(database_error)
}

pub async fn email_held_by_other(
    db: &mut PgConnection,
    email: &str,
    issuer: &str,
    subject: &str,
) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT app.address_taken($1, $2, $3)")
        .bind(email)
        .bind(issuer)
        .bind(subject)
        .fetch_one(db)
        .await
        .map_err(database_error)
}

pub async fn invited_email(db: &mut PgConnection, email: &str) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT app.invited_email($1)")
        .bind(email)
        .fetch_one(db)
        .await
        .map_err(database_error)
}

pub async fn founder_email(
    db: &mut PgConnection,
    person: PersonId,
) -> Result<(Option<String>, bool), Error> {
    sqlx::query_as("SELECT email, email_verified FROM persons WHERE id = $1")
        .bind(person.0)
        .fetch_optional(db)
        .await
        .map_err(database_error)?
        .ok_or(Error::Unauthenticated)
}

pub async fn workspace_signups_open(db: &mut PgConnection) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT coalesce((SELECT enabled FROM feature_flags WHERE key = 'signup'
                          ORDER BY created_at DESC, id DESC LIMIT 1), true)",
    )
    .fetch_one(db)
    .await
    .map_err(database_error)
}

/// Record a session for the person acting.
pub async fn create_session(
    db: &mut PgConnection,
    token_hash: TokenHash,
    person: PersonId,
    expires_at_unix: f64,
    provider_session: Option<&str>,
    user_agent: Option<&str>,
    location: Option<&str>,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO sessions (token_hash, person_id, expires_at, provider_session, user_agent, location)
         VALUES ($1, $2, to_timestamp($3), $4, left($5, 400), $6)",
    )
    .bind(token_hash.as_bytes())
    .bind(person.0)
    .bind(expires_at_unix)
    .bind(provider_session)
    .bind(user_agent)
    .bind(location)
    .execute(db)
    .await
    .map_err(database_error)?;
    Ok(())
}

#[derive(FromRow)]
struct SessionPersonRow {
    id: Uuid,
    email: Option<String>,
    name: Option<String>,
    display_name: Option<String>,
    label: String,
    seconds_left: i64,
}

impl SessionPersonRow {
    fn signed_in(self) -> SignedIn {
        SignedIn {
            me: Me {
                id: self.id.into(),
                email: self.email,
                name: self.name,
                display_name: self.display_name,
                label: self.label,
            },
            seconds_left: self.seconds_left,
        }
    }
}

/// A live session as `function` vouches for it, with its person's label.
macro_rules! session_query {
    ($function:literal) => {
        concat!(
            "SELECT s.*, app.person_label(s.display_name, s.name, s.email) AS label FROM ",
            $function,
            "($1) s"
        )
    };
}

async fn session_from(
    db: &mut PgConnection,
    sql: &'static str,
    token_hash: &[u8],
) -> Result<Option<SignedIn>, Error> {
    let row: Option<SessionPersonRow> = sqlx::query_as(sql)
        .bind(token_hash)
        .fetch_optional(db)
        .await
        .map_err(database_error)?;
    Ok(row.map(SessionPersonRow::signed_in))
}

/// Who a browser's live session belongs to, asked before anybody is acting.
pub async fn session_for(
    db: &mut PgConnection,
    token_hash: TokenHash,
) -> Result<Option<SignedIn>, Error> {
    session_from(db, session_query!("app.session"), token_hash.as_bytes()).await
}

/// The same, without marking it active: a page's background loop asking.
pub async fn held_session_for(
    db: &mut PgConnection,
    token_hash: TokenHash,
) -> Result<Option<SignedIn>, Error> {
    session_from(
        db,
        session_query!("app.session_held"),
        token_hash.as_bytes(),
    )
    .await
}

/// Who a CLI's live session belongs to, by its token's hash, asked before
/// anybody is acting.
pub async fn cli_session_for(
    db: &mut PgConnection,
    token_hash: TokenHash,
) -> Result<Option<SignedIn>, Error> {
    session_from(db, session_query!("app.cli_session"), token_hash.as_bytes()).await
}

/// Sign out: the provider's session the ended one stood on, if any.
pub async fn delete_session(
    db: &mut PgConnection,
    token_hash: TokenHash,
) -> Result<Option<String>, Error> {
    sqlx::query_scalar("SELECT app.end_session($1)")
        .bind(token_hash.as_bytes())
        .fetch_one(db)
        .await
        .map_err(database_error)
}

/// Sign a CLI out, by its token's hash: whose session it was, if one.
pub async fn delete_cli_session(
    db: &mut PgConnection,
    token_hash: TokenHash,
) -> Result<Option<PersonId>, Error> {
    let person: Option<Uuid> = sqlx::query_scalar("SELECT app.end_cli_session($1)")
        .bind(token_hash.as_bytes())
        .fetch_one(db)
        .await
        .map_err(database_error)?;
    Ok(person.map(PersonId::from))
}

/// A CLI's sign-in begun (`app.start_device_sign_in`): its lifetime and poll
/// interval, in seconds; `None` when the user code is another's.
pub async fn start_device_sign_in(
    db: &mut PgConnection,
    code_hash: &[u8],
    user_code: &str,
    user_agent: Option<&str>,
) -> Result<Option<(i32, i32)>, Error> {
    sqlx::query_as("SELECT expires_in, poll_interval FROM app.start_device_sign_in($1, $2, $3)")
        .bind(code_hash)
        .bind(user_code)
        .bind(user_agent)
        .fetch_optional(db)
        .await
        .map_err(database_error)
}

/// A CLI's poll (`app.poll_device_sign_in`): RFC 8628's word for it, and,
/// approved, whom `token_hash`'s session signs in and its seconds left.
pub async fn poll_device_sign_in(
    db: &mut PgConnection,
    code_hash: &[u8],
    token_hash: TokenHash,
    location: Option<&str>,
) -> Result<(String, Option<(PersonId, i64)>), Error> {
    let (outcome, person, seconds_left): (String, Option<Uuid>, Option<i64>) = sqlx::query_as(
        "SELECT outcome, person, seconds_left FROM app.poll_device_sign_in($1, $2, $3)",
    )
    .bind(code_hash)
    .bind(token_hash.as_bytes())
    .bind(location)
    .fetch_one(db)
    .await
    .map_err(database_error)?;
    Ok((outcome, person.map(PersonId::from).zip(seconds_left)))
}

/// The CLI sign-in waiting on `code` (`app.device_request`): its client and
/// the seconds since it asked; a cap reached past too many misses.
pub async fn device_request(
    db: &mut PgConnection,
    code: &str,
) -> Result<Option<(Option<String>, i64)>, Error> {
    sqlx::query_as("SELECT user_agent, seconds_ago FROM app.device_request($1)")
        .bind(code)
        .fetch_optional(db)
        .await
        .map_err(raised)
}

/// The acting person, from the browser session `browser`, approves or denies
/// the CLI sign-in waiting on `code` (`app.answer_device_request`): whether one was.
pub async fn answer_device_request(
    db: &mut PgConnection,
    browser: TokenHash,
    code: &str,
    approve: bool,
) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT app.answer_device_request($1, $2, $3)")
        .bind(browser.as_bytes())
        .bind(code)
        .bind(approve)
        .fetch_one(db)
        .await
        .map_err(raised)
}

/// Deny the acting person's approved codes no CLI has redeemed
/// (`app.void_device_approvals`): how many.
pub async fn void_device_approvals(db: &mut PgConnection) -> Result<i64, Error> {
    sqlx::query_scalar("SELECT app.void_device_approvals()")
        .fetch_one(db)
        .await
        .map_err(database_error)
}

// ── workspaces ───────────────────────────────────────────────────────────

#[derive(FromRow)]
struct WorkspaceRow {
    id: Uuid,
    name: String,
    role: String,
    is_default: bool,
}

/// The workspaces of the person `$1` as [`WorkspaceRow`]s, those `rest` of
/// the query holds.
macro_rules! workspace_rows {
    ($rest:literal) => {
        concat!(
            "SELECT w.id, w.name, m.role, w.is_default
             FROM workspace_members m JOIN workspaces w ON w.id = m.workspace_id
             WHERE m.person_id = $1",
            $rest
        )
    };
}

impl WorkspaceRow {
    fn into_summary(self) -> Result<WorkspaceSummary, Error> {
        Ok(WorkspaceSummary {
            id: self.id.into(),
            name: self.name,
            role: stored::<Role>("workspace_members.role", &self.role)?,
            is_default: self.is_default,
        })
    }
}

/// The workspace `person` founded from the form `request`, if any.
pub async fn requested_workspace(
    db: &mut PgConnection,
    person: PersonId,
    request: RequestId,
) -> Result<Option<WorkspaceSummary>, Error> {
    let row: Option<WorkspaceRow> = sqlx::query_as(workspace_rows!(
        " AND w.created_by = $1 AND w.request_id = $2"
    ))
    .bind(person.0)
    .bind(request.0)
    .fetch_optional(db)
    .await
    .map_err(database_error)?;
    row.map(WorkspaceRow::into_summary).transpose()
}

/// Every workspace the person belongs to, oldest membership first.
pub async fn workspaces_of(
    db: &mut PgConnection,
    person: PersonId,
) -> Result<Vec<WorkspaceSummary>, Error> {
    let rows: Vec<WorkspaceRow> = sqlx::query_as(workspace_rows!(" ORDER BY m.created_at, w.id"))
        .bind(person.0)
        .fetch_all(db)
        .await
        .map_err(database_error)?;
    rows.into_iter().map(WorkspaceRow::into_summary).collect()
}

/// Whether the workspace made with their account is there.
pub async fn has_default_workspace(db: &mut PgConnection, person: PersonId) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM workspaces WHERE created_by = $1 AND is_default)",
    )
    .bind(person.0)
    .fetch_one(db)
    .await
    .map_err(database_error)
}

/// The workspace, if the person belongs to it. A stranger is told it is not
/// found, as for a workspace nobody holds.
pub async fn workspace(
    db: &mut PgConnection,
    person: PersonId,
    id: WorkspaceId,
) -> Result<WorkspaceSummary, Error> {
    let row: Option<WorkspaceRow> = sqlx::query_as(workspace_rows!(" AND w.id = $2"))
        .bind(person.0)
        .bind(id.0)
        .fetch_optional(db)
        .await
        .map_err(database_error)?;
    row.map(WorkspaceRow::into_summary)
        .transpose()?
        .ok_or(Error::NotFound)
}

/// When a workspace the acting person belongs to was made, and whose it is.
pub async fn workspace_detail(
    db: &mut PgConnection,
    workspace: WorkspaceId,
) -> Result<Option<WorkspaceDetail>, Error> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT app.utc(w.created_at), app.person_label(p.display_name, p.name, p.email)
         FROM workspaces w
         JOIN workspace_members m ON m.workspace_id = w.id AND m.role = 'owner'
         JOIN persons p ON p.id = m.person_id
         WHERE w.id = $1",
    )
    .bind(workspace.0)
    .fetch_optional(db)
    .await
    .map_err(database_error)?;
    Ok(row.map(|(created_at, owner)| WorkspaceDetail { created_at, owner }))
}

/// `is_default` for the one made with its founder's account; `request` for
/// the form that founded one.
pub async fn insert_workspace(
    db: &mut PgConnection,
    id: WorkspaceId,
    name: &str,
    created_by: PersonId,
    is_default: bool,
    request: Option<RequestId>,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO workspaces (id, name, created_by, is_default, request_id)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id.0)
    .bind(name)
    .bind(created_by.0)
    .bind(is_default)
    .bind(request.map(|r| r.0))
    .execute(db)
    .await
    .map_err(database_error)?;
    Ok(())
}

pub async fn add_member(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    person: PersonId,
    role: Role,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, person_id, role) VALUES ($1, $2, $3)",
    )
    .bind(workspace.0)
    .bind(person.0)
    .bind(role.as_str())
    .execute(db)
    .await
    .map_err(database_error)?;
    Ok(())
}

pub async fn count_owned_workspaces(
    db: &mut PgConnection,
    person: PersonId,
) -> Result<usize, Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM workspace_members WHERE person_id = $1 AND role = 'owner'",
    )
    .bind(person.0)
    .fetch_one(db)
    .await
    .map(count)
    .map_err(database_error)
}

/// Rows deleted: zero when the policy refused (not its owner, or the one
/// made with their account) or it is gone. Everything it holds goes with it.
pub async fn delete_workspace(db: &mut PgConnection, workspace: WorkspaceId) -> Result<u64, Error> {
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
        .bind(workspace.0)
        .execute(db)
        .await
        .map(|r| r.rows_affected())
        .map_err(database_error)
}

/// A rename's audit entry and a deletion's confirmation need the name that holds at the write.
/// The weaker row lock lets foreign-key checks for audit events proceed.
pub async fn locked_workspace_name(
    db: &mut PgConnection,
    workspace: WorkspaceId,
) -> Result<String, Error> {
    sqlx::query_scalar("SELECT name FROM workspaces WHERE id = $1 FOR NO KEY UPDATE")
        .bind(workspace.0)
        .fetch_optional(db)
        .await
        .map_err(database_error)?
        .ok_or(Error::NotFound)
}

/// Serialise what one person founds and sends (founding, invitations,
/// deleting their account) until the transaction ends, so an ownership check
/// holds through commit.
pub async fn lock_person(db: &mut PgConnection, person: PersonId) -> Result<(), Error> {
    xact_lock(
        db,
        "SELECT pg_advisory_xact_lock(app.person_lock($1))",
        person.0,
    )
    .await
}

/// Whether the account's billing lock was free and is now held: competing
/// billing actions fail before waiting for a provider or a billing connection.
pub async fn try_billing_action(db: &mut PgConnection, person: PersonId) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(app.billing_lock($1))")
        .bind(person.0)
        .fetch_one(db)
        .await
        .map_err(database_error)
}

// ── members ─────────────────────────────────────────────────────────────────

#[derive(FromRow)]
struct MemberRow {
    person_id: Uuid,
    label: String,
    has_name: bool,
    email: Option<String>,
    role: String,
    added_at: String,
    total: i64,
}

/// Those of the workspace's members whose name or address holds `search`
/// (all of them, for none): the owner first, then admins, then members, each
/// by what the page calls them. The first `limit`, and how many there are.
pub async fn members_of(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    search: &str,
    limit: i64,
) -> Result<Matches<Member>, Error> {
    let rows: Vec<MemberRow> = sqlx::query_as(
        "SELECT m.person_id, app.person_label(p.display_name, p.name, p.email) AS label,
                (p.display_name IS NOT NULL OR p.name IS NOT NULL) AS has_name,
                p.email, m.role, app.utc(m.created_at) AS added_at, count(*) OVER () AS total
         FROM workspace_members m JOIN persons p ON p.id = m.person_id
         WHERE m.workspace_id = $1
           AND ($2 = ''
                OR strpos(lower(app.person_label(p.display_name, p.name, p.email)), lower($2)) > 0
                OR strpos(lower(p.email), lower($2)) > 0)
         ORDER BY array_position($4::text[], m.role), label, m.created_at
         LIMIT $3",
    )
    .bind(workspace.0)
    .bind(search)
    .bind(limit)
    // Owner, then admins, then members: `Role`'s own order.
    .bind(
        Role::ALL
            .iter()
            .map(|role| role.as_str())
            .collect::<Vec<_>>(),
    )
    .fetch_all(db)
    .await
    .map_err(database_error)?;
    let total = rows.first().map_or(0, |r| r.total);
    let shown = rows
        .into_iter()
        .map(|r| {
            Ok(Member {
                person: r.person_id.into(),
                label: r.label,
                has_name: r.has_name,
                email: r.email,
                role: stored::<Role>("workspace_members.role", &r.role)?,
                added_at: r.added_at,
            })
        })
        .collect::<Result<_, Error>>()?;
    Ok(Matches {
        shown,
        total: count(total),
    })
}

pub async fn member_role(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    person: PersonId,
) -> Result<Option<Role>, Error> {
    let role: Option<String> = sqlx::query_scalar(
        "SELECT role FROM workspace_members WHERE workspace_id = $1 AND person_id = $2",
    )
    .bind(workspace.0)
    .bind(person.0)
    .fetch_optional(db)
    .await
    .map_err(database_error)?;
    role.map(|role| stored::<Role>("workspace_members.role", &role))
        .transpose()
}

/// Rows changed; zero when the policies refused (or nobody matched).
pub async fn set_role(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    person: PersonId,
    role: Role,
) -> Result<u64, Error> {
    sqlx::query("UPDATE workspace_members SET role = $3 WHERE workspace_id = $1 AND person_id = $2")
        .bind(workspace.0)
        .bind(person.0)
        .bind(role.as_str())
        .execute(db)
        .await
        .map(|r| r.rows_affected())
        .map_err(database_error)
}

pub async fn remove_member(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    person: PersonId,
) -> Result<u64, Error> {
    sqlx::query("DELETE FROM workspace_members WHERE workspace_id = $1 AND person_id = $2")
        .bind(workspace.0)
        .bind(person.0)
        .execute(db)
        .await
        .map(|r| r.rows_affected())
        .map_err(database_error)
}

// ── invites ─────────────────────────────────────────────────────────────────

pub async fn admit_invitation(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    request: RequestId,
    role: Role,
    email: Option<&str>,
    token_hash: &[u8],
) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT app.admit_invitation($1, $2, $3, $4, $5)")
        .bind(workspace.0)
        .bind(request.0)
        .bind(role.as_str())
        .bind(email)
        .bind(token_hash)
        .fetch_one(db)
        .await
        .map_err(raised)
}

#[derive(FromRow)]
struct InviteRow {
    id: Uuid,
    role: String,
    email: Option<String>,
    hours_left: i64,
}

/// The invitations still open: unused and unexpired, newest first.
pub async fn open_invites(
    db: &mut PgConnection,
    workspace: WorkspaceId,
) -> Result<Vec<InviteSummary>, Error> {
    let rows: Vec<InviteRow> = sqlx::query_as(
        "SELECT id, role, email, app.hours_left(expires_at) AS hours_left
         FROM invites
         WHERE workspace_id = $1 AND accepted_at IS NULL AND expires_at > now()
         ORDER BY created_at DESC",
    )
    .bind(workspace.0)
    .fetch_all(db)
    .await
    .map_err(database_error)?;
    rows.into_iter()
        .map(|r| {
            Ok(InviteSummary {
                id: r.id.into(),
                role: stored::<Role>("invites.role", &r.role)?,
                email: r.email,
                hours_left: r.hours_left,
            })
        })
        .collect()
}

pub async fn delete_invite(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    invite: InviteId,
) -> Result<u64, Error> {
    sqlx::query("DELETE FROM invites WHERE workspace_id = $1 AND id = $2 AND accepted_at IS NULL")
        .bind(workspace.0)
        .bind(invite.0)
        .execute(db)
        .await
        .map(|r| r.rows_affected())
        .map_err(database_error)
}

#[derive(FromRow)]
struct InvitePreviewRow {
    workspace_name: String,
    workspace_id: Uuid,
    role: String,
    expired: bool,
    used: bool,
    already_member: bool,
}

/// What an invitation link offers, to whoever holds its token.
pub async fn invite_preview(
    db: &mut PgConnection,
    token_hash: &[u8],
) -> Result<Option<InvitePreview>, Error> {
    let row: Option<InvitePreviewRow> = sqlx::query_as("SELECT * FROM app.invite_preview($1)")
        .bind(token_hash)
        .fetch_optional(db)
        .await
        .map_err(database_error)?;
    row.map(|row| {
        // Membership first: someone already in has nothing to accept,
        // whatever became of the link.
        let state = if row.already_member {
            InviteState::AlreadyMember
        } else if row.used {
            InviteState::Used
        } else if row.expired {
            InviteState::Expired
        } else {
            InviteState::Open
        };
        Ok(InvitePreview {
            workspace_name: row.workspace_name,
            workspace_id: row.workspace_id.into(),
            role: stored::<Role>("invites.role", &row.role)?,
            state,
        })
    })
    .transpose()
}

/// Join through an invitation; the workspace's id.
pub async fn accept_invite(db: &mut PgConnection, token_hash: &[u8]) -> Result<WorkspaceId, Error> {
    let workspace: Uuid = sqlx::query_scalar("SELECT app.accept_invite($1)")
        .bind(token_hash)
        .fetch_one(db)
        .await
        .map_err(raised)?;
    Ok(workspace.into())
}

// ── settings ────────────────────────────────────────────────────────────────

pub async fn rename_workspace(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    name: &str,
) -> Result<u64, Error> {
    sqlx::query("UPDATE workspaces SET name = $2 WHERE id = $1")
        .bind(workspace.0)
        .bind(name)
        .execute(db)
        .await
        .map(|r| r.rows_affected())
        .map_err(database_error)
}

// ── account ─────────────────────────────────────────────────────────────────

/// The name they chose, or none. A home they no longer belong to goes with
/// the change: the row is checked whole, and such a home would refuse it.
pub async fn set_display_name(
    db: &mut PgConnection,
    person: PersonId,
    name: Option<&str>,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE persons SET display_name = $2,
             home_workspace_id = CASE WHEN app.role_in(home_workspace_id) IS NOT NULL
                                      THEN home_workspace_id END
         WHERE id = $1",
    )
    .bind(person.0)
    .bind(name)
    .execute(db)
    .await
    .map_err(database_error)?;
    Ok(())
}

pub async fn set_home_workspace(
    db: &mut PgConnection,
    person: PersonId,
    workspace: Option<WorkspaceId>,
) -> Result<(), Error> {
    sqlx::query("UPDATE persons SET home_workspace_id = $2 WHERE id = $1")
        .bind(person.0)
        .bind(workspace.map(|w| w.0))
        .execute(db)
        .await
        .map_err(|e| gone(e, "persons_home_workspace_id_fkey").unwrap_or_else(database_error))?;
    Ok(())
}

/// Where a sign-in opens: the workspace they chose, then the one made with
/// their account, then the oldest they own, then their oldest membership.
pub async fn landing_workspace(
    db: &mut PgConnection,
    person: PersonId,
) -> Result<Option<WorkspaceId>, Error> {
    let landing: Option<Uuid> = sqlx::query_scalar(
        "SELECT w.id FROM workspace_members m
         JOIN workspaces w ON w.id = m.workspace_id
         JOIN persons p ON p.id = m.person_id
         WHERE m.person_id = $1
         ORDER BY (w.id = p.home_workspace_id) DESC NULLS LAST,
                  (w.is_default AND w.created_by = p.id) DESC,
                  (m.role = 'owner') DESC, m.created_at, w.id
         LIMIT 1",
    )
    .bind(person.0)
    .fetch_optional(db)
    .await
    .map_err(database_error)?;
    Ok(landing.map(WorkspaceId::from))
}

/// The workspace they chose a sign-in to open in, if any and they still belong.
pub async fn home_workspace(
    db: &mut PgConnection,
    person: PersonId,
) -> Result<Option<WorkspaceId>, Error> {
    let chosen: Option<Uuid> = sqlx::query_scalar(
        "SELECT w.id FROM persons p
         JOIN workspaces w ON w.id = p.home_workspace_id
         JOIN workspace_members m ON m.workspace_id = w.id AND m.person_id = p.id
         WHERE p.id = $1",
    )
    .bind(person.0)
    .fetch_optional(db)
    .await
    .map_err(database_error)?;
    Ok(chosen.map(WorkspaceId::from))
}

#[derive(FromRow)]
struct SessionRow {
    token_hash: Vec<u8>,
    user_agent: Option<String>,
    location: Option<String>,
    kind: String,
    signed_in_at: String,
    idle_seconds: i64,
}

/// The person's live sessions, newest first; `current` is the asking
/// browser's.
pub async fn sessions_of(
    db: &mut PgConnection,
    person: PersonId,
    current: TokenHash,
) -> Result<Vec<SessionSummary>, Error> {
    let rows: Vec<SessionRow> = sqlx::query_as(
        "SELECT token_hash, user_agent, location, kind, app.utc(created_at) AS signed_in_at,
                floor(extract(epoch FROM now() - last_active_at))::bigint AS idle_seconds
         FROM sessions WHERE person_id = $1 AND expires_at > now()
         ORDER BY created_at DESC",
    )
    .bind(person.0)
    .fetch_all(db)
    .await
    .map_err(database_error)?;
    rows.into_iter()
        .map(|r| {
            let session = <[u8; 32]>::try_from(r.token_hash)
                .map(TokenHash::from)
                .map_err(|_| unreadable("sessions.token_hash"))?;
            let holder = match (r.kind.as_str(), session == current) {
                ("cli", _) => SessionHolder::Cli,
                ("browser", true) => SessionHolder::ThisBrowser,
                ("browser", false) => SessionHolder::OtherBrowser,
                _ => return Err(unreadable("sessions.kind")),
            };
            Ok(SessionSummary {
                id: session,
                user_agent: r.user_agent,
                location: r.location,
                signed_in_at: r.signed_in_at,
                idle_seconds: r.idle_seconds,
                holder,
            })
        })
        .collect()
}

/// End one of the person's sessions, by its hash. Never anyone else's.
pub async fn delete_session_of(
    db: &mut PgConnection,
    person: PersonId,
    token_hash: TokenHash,
) -> Result<Option<Option<String>>, Error> {
    sqlx::query_scalar(
        "DELETE FROM sessions WHERE person_id = $1 AND token_hash = $2 RETURNING provider_session",
    )
    .bind(person.0)
    .bind(token_hash.as_bytes())
    .fetch_optional(db)
    .await
    .map_err(database_error)
}

/// Every session of the person's, ended: each one's token hash and the
/// provider's session it stood on.
pub async fn delete_sessions_of(
    db: &mut PgConnection,
    person: PersonId,
) -> Result<Vec<(Vec<u8>, Option<String>)>, Error> {
    sqlx::query_as(
        "DELETE FROM sessions WHERE person_id = $1 RETURNING token_hash, provider_session",
    )
    .bind(person.0)
    .fetch_all(db)
    .await
    .map_err(database_error)
}

pub async fn provider_session_of(
    db: &mut PgConnection,
    person: PersonId,
    token_hash: TokenHash,
) -> Result<Option<String>, Error> {
    let found: Option<Option<String>> = sqlx::query_scalar(
        "SELECT provider_session FROM sessions WHERE person_id = $1 AND token_hash = $2",
    )
    .bind(person.0)
    .bind(token_hash.as_bytes())
    .fetch_optional(db)
    .await
    .map_err(database_error)?;
    Ok(found.flatten())
}

/// The workspaces the person owns, with how many people are in each.
pub async fn owned_workspaces(
    db: &mut PgConnection,
    person: PersonId,
) -> Result<Vec<OwnedWorkspace>, Error> {
    let rows: Vec<(Uuid, String, i64)> = sqlx::query_as(
        "SELECT w.id, w.name,
                (SELECT count(*) FROM workspace_members c WHERE c.workspace_id = w.id)
         FROM workspace_members m JOIN workspaces w ON w.id = m.workspace_id
         WHERE m.person_id = $1 AND m.role = 'owner' ORDER BY w.name, w.id",
    )
    .bind(person.0)
    .fetch_all(db)
    .await
    .map_err(database_error)?;
    Ok(rows
        .into_iter()
        .map(|(id, name, members)| OwnedWorkspace {
            id: id.into(),
            name,
            members,
        })
        .collect())
}

/// Whether the acting person's account is still there.
pub async fn person_exists(db: &mut PgConnection, person: PersonId) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM persons WHERE id = $1)")
        .bind(person.0)
        .fetch_one(db)
        .await
        .map_err(database_error)
}

/// Wait for the account's billing action in flight, and hold off the next,
/// until the transaction ends.
pub async fn lock_billing(db: &mut PgConnection, person: PersonId) -> Result<(), Error> {
    xact_lock(
        db,
        "SELECT pg_advisory_xact_lock(app.billing_lock($1))",
        person.0,
    )
    .await
}

/// Hold the person's own row until the commit.
pub async fn lock_person_row(db: &mut PgConnection, person: PersonId) -> Result<(), Error> {
    sqlx::query("SELECT 1 FROM persons WHERE id = $1 FOR UPDATE")
        .bind(person.0)
        .execute(db)
        .await
        .map_err(database_error)?;
    Ok(())
}

pub async fn delete_person(db: &mut PgConnection, person: PersonId) -> Result<u64, Error> {
    sqlx::query("DELETE FROM persons WHERE id = $1")
        .bind(person.0)
        .execute(db)
        .await
        .map(|r| r.rows_affected())
        .map_err(database_error)
}

pub async fn count_members(db: &mut PgConnection, workspace: WorkspaceId) -> Result<usize, Error> {
    sqlx::query_scalar("SELECT count(*) FROM workspace_members WHERE workspace_id = $1")
        .bind(workspace.0)
        .fetch_one(db)
        .await
        .map(count)
        .map_err(database_error)
}

/// The workspace's members lock, before a membership there is read to be
/// ended: a removal and an account's deletion wait their turn.
pub async fn lock_members(db: &mut PgConnection, workspace: WorkspaceId) -> Result<(), Error> {
    xact_lock(
        db,
        "SELECT pg_advisory_xact_lock(app.members_lock($1))",
        workspace.0,
    )
    .await
}

// ── audit log ───────────────────────────────────────────────────────────────

/// Record what the acting person did (`app.audit`). A workspace deleted
/// while the record waited for it is not found.
pub async fn audit(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    action: AuditAction,
    detail: &str,
) -> Result<(), Error> {
    sqlx::query("SELECT app.audit($1, $2, $3)")
        .bind(workspace.0)
        .bind(action.as_str())
        .bind(detail)
        .execute(db)
        .await
        .map_err(|e| gone(e, "audit_events_workspace_id_fkey").unwrap_or_else(raised))?;
    Ok(())
}

/// `Error::NotFound` when `e` is the foreign key `constraint` finding the
/// row it names deleted, a race lost to a deletion; else `e` back.
pub fn gone(e: sqlx::Error, constraint: &str) -> Result<Error, sqlx::Error> {
    match e.as_database_error() {
        Some(db)
            if db.code().as_deref() == Some("23503") && db.constraint() == Some(constraint) =>
        {
            Ok(Error::NotFound)
        }
        _ => Err(e),
    }
}

#[derive(FromRow)]
struct AuditRow {
    at: String,
    actor_id: Option<Uuid>,
    actor_label: String,
    action: String,
    detail: String,
}

/// The workspace's events, newest first: at most `limit` of them, every one
/// for `None` (`LIMIT NULL` is no limit).
pub async fn audit_events(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    limit: Option<i64>,
) -> Result<Vec<AuditEvent>, Error> {
    let rows: Vec<AuditRow> = sqlx::query_as(
        "SELECT app.utc(at) AS at, actor_id, actor_label, action, detail
         FROM audit_events
         WHERE workspace_id = $1
         ORDER BY audit_events.at DESC, id DESC LIMIT $2::bigint",
    )
    .bind(workspace.0)
    .bind(limit)
    .fetch_all(db)
    .await
    .map_err(database_error)?;
    rows.into_iter()
        .map(|r| {
            Ok(AuditEvent {
                action: stored("audit_events.action", &r.action)?,
                at: r.at,
                actor_id: r.actor_id.map(Into::into),
                actor: r.actor_label,
                detail: r.detail,
            })
        })
        .collect()
}

// ── role changes ───────────────────────────────────────────────────────────

#[derive(FromRow)]
struct RoleChangeRow {
    id: Uuid,
    workspace_name: String,
    old_role: String,
    new_role: String,
    changed_at: String,
}

pub async fn role_changes(db: &mut PgConnection) -> Result<Vec<RoleChange>, Error> {
    let rows: Vec<RoleChangeRow> = sqlx::query_as(
        "SELECT r.id, w.name AS workspace_name, r.old_role, r.new_role,
                app.utc(r.changed_at) AS changed_at
         FROM role_changes r JOIN workspaces w ON w.id = r.workspace_id
         ORDER BY r.changed_at DESC, r.id DESC",
    )
    .fetch_all(db)
    .await
    .map_err(database_error)?;
    rows.into_iter()
        .map(|r| {
            Ok(RoleChange {
                id: r.id.into(),
                workspace_name: r.workspace_name,
                old_role: stored::<Role>("role_changes.old_role", &r.old_role)?,
                new_role: stored::<Role>("role_changes.new_role", &r.new_role)?,
                changed_at: r.changed_at,
            })
        })
        .collect()
}

pub async fn dismiss_role_change(db: &mut PgConnection, change: RoleChangeId) -> Result<(), Error> {
    sqlx::query("DELETE FROM role_changes WHERE id = $1")
        .bind(change.0)
        .execute(db)
        .await
        .map_err(database_error)?;
    Ok(())
}

// ── invitations sent to an address ──────────────────────────────────────────

#[derive(FromRow)]
struct IncomingRow {
    id: Uuid,
    workspace_name: String,
    role: String,
    invited_by: String,
    hours_left: i64,
}

pub async fn my_invites(db: &mut PgConnection) -> Result<Vec<IncomingInvite>, Error> {
    let rows: Vec<IncomingRow> = sqlx::query_as(
        "SELECT id, workspace_name, role, invited_by, app.hours_left(expires_at) AS hours_left
         FROM app.my_invites()",
    )
    .fetch_all(db)
    .await
    .map_err(database_error)?;
    rows.into_iter()
        .map(|r| {
            Ok(IncomingInvite {
                id: r.id.into(),
                workspace_name: r.workspace_name,
                role: stored::<Role>("invites.role", &r.role)?,
                invited_by: r.invited_by,
                hours_left: r.hours_left,
            })
        })
        .collect()
}

pub async fn accept_my_invite(
    db: &mut PgConnection,
    invite: InviteId,
) -> Result<WorkspaceId, Error> {
    let workspace: Uuid = sqlx::query_scalar("SELECT app.accept_my_invite($1)")
        .bind(invite.0)
        .fetch_one(db)
        .await
        .map_err(raised)?;
    Ok(workspace.into())
}

/// Decline one of the acting person's invitations, recorded in its
/// workspace's log; `false` when there was none to decline.
pub async fn decline_my_invite(db: &mut PgConnection, invite: InviteId) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT app.decline_my_invite($1)")
        .bind(invite.0)
        .fetch_one(db)
        .await
        .map_err(raised)
}

// ── what waits ──────────────────────────────────────────────────────────────

/// What waits in the person's account, counted as [`crate::service::Inbox`]
/// lists it: invitations and role changes.
pub async fn waiting(db: &mut PgConnection) -> Result<usize, Error> {
    sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM app.my_invites())
              + (SELECT count(*) FROM role_changes r JOIN workspaces w ON w.id = r.workspace_id)",
    )
    .fetch_one(db)
    .await
    .map(count)
    .map_err(database_error)
}

/// What to call a person in a record (`app.person_label`).
pub async fn person_label(db: &mut PgConnection, person: PersonId) -> Result<String, Error> {
    sqlx::query_scalar(
        "SELECT app.person_label(p.display_name, p.name, p.email)
         FROM (SELECT 1) AS one LEFT JOIN persons p ON p.id = $1",
    )
    .bind(person.0)
    .fetch_one(db)
    .await
    .map_err(database_error)
}

// ── what machines share: memories and evaluations ──────────────────────────

/// Hold the workspace the acting person is in until the transaction ends
/// (`app.hold_workspace_member`), before any row of it, the order its
/// deletion takes them in: a deletion under way is waited out, then not found.
pub async fn hold_workspace(db: &mut PgConnection, workspace: WorkspaceId) -> Result<(), Error> {
    let held: bool = sqlx::query_scalar("SELECT app.hold_workspace_member($1)")
        .bind(workspace.0)
        .fetch_one(db)
        .await
        .map_err(database_error)?;
    held.then_some(()).ok_or(Error::NotFound)
}

/// Hold the workspace's feed until the transaction ends (`app.sync_lock`).
pub async fn lock_sync(db: &mut PgConnection, workspace: WorkspaceId) -> Result<(), Error> {
    xact_lock(
        db,
        "SELECT pg_advisory_xact_lock(app.sync_lock($1))",
        workspace.0,
    )
    .await
}

/// A memory of the acting person's as it stands: whose agents it is for, and
/// its newest version and that version's state.
pub struct MemoryHead {
    pub audience: Audience,
    pub version: i64,
    pub state: MemoryState,
}

/// The acting person's memory, locked until the transaction ends; `None`
/// when they hold none by that id there.
pub async fn lock_memory(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    id: MemoryId,
) -> Result<Option<MemoryHead>, Error> {
    let row: Option<(String, i64, String)> = sqlx::query_as(
        "SELECT m.audience, m.version, v.state
         FROM memories m
         JOIN memory_versions v
           ON v.workspace_id = m.workspace_id AND v.memory_id = m.id AND v.version = m.version
         WHERE m.workspace_id = $1 AND m.id = $2
         FOR UPDATE OF m",
    )
    .bind(workspace.0)
    .bind(id.0)
    .fetch_optional(db)
    .await
    .map_err(database_error)?;
    row.map(|(audience, version, state)| {
        Ok(MemoryHead {
            audience: stored("memories.audience", &audience)?,
            version,
            state: stored("memory_versions.state", &state)?,
        })
    })
    .transpose()
}

/// A new memory of the acting person's, at its first version and the end of
/// the feed; false when its id is taken in the workspace.
pub async fn insert_memory(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    id: MemoryId,
    author: PersonId,
    audience: Audience,
) -> Result<bool, Error> {
    sqlx::query(
        "INSERT INTO memories (workspace_id, id, author_id, audience, version, seq)
         VALUES ($1, $2, $3, $4, 1, nextval('sync_feed'))
         ON CONFLICT DO NOTHING",
    )
    .bind(workspace.0)
    .bind(id.0)
    .bind(author.0)
    .bind(audience.as_str())
    .execute(db)
    .await
    .map(|done| done.rows_affected() == 1)
    // Their membership ended while the write waited.
    .map_err(|e| gone(e, "memories_workspace_id_author_id_fkey").unwrap_or_else(database_error))
}

/// Version `version` of a memory, made from `base` by the change `request`.
pub async fn insert_memory_version(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    id: MemoryId,
    (version, base): (i64, i64),
    request: RequestId,
    memory: &Memory,
) -> Result<(), Error> {
    let (scope, repository, paths): (_, _, &[String]) = match &memory.scope {
        Scope::Everywhere => ("everywhere", None, &[]),
        Scope::Project { repository } => ("project", Some(repository), &[]),
        Scope::Paths { repository, paths } => ("paths", Some(repository), paths),
    };
    let (source, client, model) = match &memory.source {
        Source::Developer => ("developer", None, None),
        Source::Agent { client, model } => ("agent", Some(client), model.as_ref()),
    };
    sqlx::query(
        "INSERT INTO memory_versions (workspace_id, memory_id, version, base, request_id, fact,
             reason, kind, scope, repository, paths, clients, models, state, source,
             source_client, source_model)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)",
    )
    .bind(workspace.0)
    .bind(id.0)
    .bind(version)
    .bind(base)
    .bind(request.0)
    .bind(&memory.fact)
    .bind(&memory.reason)
    .bind(memory.kind.as_str())
    .bind(scope)
    .bind(repository)
    .bind(paths)
    .bind(&memory.clients)
    .bind(&memory.models)
    .bind(memory.state.as_str())
    .bind(source)
    .bind(client)
    .bind(model)
    .execute(db)
    .await
    .map_err(database_error)?;
    Ok(())
}

/// Make `version` the memory's newest and move it to the end of the feed;
/// false when it is no longer the acting person's to change.
pub async fn advance_memory(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    id: MemoryId,
    version: i64,
) -> Result<bool, Error> {
    sqlx::query(
        "UPDATE memories SET version = $3, seq = nextval('sync_feed')
         WHERE workspace_id = $1 AND id = $2",
    )
    .bind(workspace.0)
    .bind(id.0)
    .bind(version)
    .execute(db)
    .await
    .map(|done| done.rows_affected() == 1)
    .map_err(database_error)
}

#[derive(FromRow)]
struct MemoryRow {
    memory_id: Uuid,
    audience: String,
    head: i64,
    seq: i64,
    version: i64,
    base: i64,
    written_at: String,
    fact: String,
    reason: Option<String>,
    kind: String,
    scope: String,
    repository: Option<String>,
    paths: Vec<String>,
    clients: Vec<String>,
    models: Vec<String>,
    state: String,
    source: String,
    source_client: Option<String>,
    source_model: Option<String>,
}

impl MemoryRow {
    fn version(self) -> Result<Version, Error> {
        let scope = match (self.scope.as_str(), self.repository) {
            ("everywhere", None) => Scope::Everywhere,
            ("project", Some(repository)) => Scope::Project { repository },
            ("paths", Some(repository)) => Scope::Paths {
                repository,
                paths: self.paths,
            },
            _ => return Err(unreadable("memory_versions.scope")),
        };
        let source = match (self.source.as_str(), self.source_client) {
            ("developer", None) => Source::Developer,
            ("agent", Some(client)) => Source::Agent {
                client,
                model: self.source_model,
            },
            _ => return Err(unreadable("memory_versions.source")),
        };
        Ok(Version {
            version: self.version,
            base: self.base,
            written_at: self.written_at,
            memory: Memory {
                fact: self.fact,
                reason: self.reason,
                kind: stored("memory_versions.kind", &self.kind)?,
                scope,
                clients: self.clients,
                models: self.models,
                state: stored("memory_versions.state", &self.state)?,
                source,
            },
        })
    }
}

/// The columns of the version `v` a [`MemoryRow`] reads, once for both
/// queries that fill one.
macro_rules! memory_columns {
    () => {
        "v.version, v.base,
         app.utc(v.written_at) AS written_at, v.fact, v.reason, v.kind, v.scope,
         v.repository, v.paths, v.clients, v.models, v.state, v.source,
         v.source_client, v.source_model"
    };
}

/// The memories the query `$picked` names, as their author reads them, in
/// its order (`ord`), each with its place in the feed: `$picked` selects
/// `workspace_id, id, audience, version, seq, ord` from `memories`.
macro_rules! memory_views {
    ($picked:literal) => {
        concat!(
            "WITH p AS (",
            $picked,
            ")
             SELECT p.id AS memory_id, p.audience, p.version AS head, p.seq, ",
            memory_columns!(),
            "
             FROM p
             JOIN memory_versions h
               ON h.workspace_id = p.workspace_id AND h.memory_id = p.id AND h.version = p.version
             JOIN memory_versions v
               ON v.workspace_id = p.workspace_id AND v.memory_id = p.id
              AND (v.version = p.version OR (v.version > h.base AND v.version < p.version))
             ORDER BY p.ord, v.version DESC"
        )
    };
}

/// Rows grouped into views, each with its place in the feed: a memory's
/// newest version comes first, its rivals after it.
fn memory_views(rows: Vec<MemoryRow>) -> Result<Vec<(i64, View)>, Error> {
    let mut views: Vec<(i64, View)> = Vec::new();
    for row in rows {
        let id = MemoryId::from(row.memory_id);
        let (seq, head, audience) = (row.seq, row.head, row.audience.clone());
        let version = row.version()?;
        match views.last_mut() {
            Some((_, view)) if view.id == id => view.rivals.push(version),
            _ if version.version == head => views.push((
                seq,
                View {
                    id,
                    audience: stored("memories.audience", &audience)?,
                    head: version,
                    rivals: Vec::new(),
                },
            )),
            _ => return Err(unreadable("memories.version")),
        }
    }
    Ok(views)
}

/// The acting person's memories there changed after `since`, oldest change
/// first: at most `limit`, each with its place in the feed.
pub async fn memories_since(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    since: i64,
    limit: i64,
) -> Result<Vec<(i64, View)>, Error> {
    let rows: Vec<MemoryRow> = sqlx::query_as(memory_views!(
        "SELECT workspace_id, id, audience, version, seq, row_number() OVER (ORDER BY seq) AS ord
         FROM memories WHERE workspace_id = $1 AND seq > $2 ORDER BY seq LIMIT $3"
    ))
    .bind(workspace.0)
    .bind(since)
    .bind(limit)
    .fetch_all(db)
    .await
    .map_err(database_error)?;
    memory_views(rows)
}

/// The acting person's memories there, last changed first: at most `limit`.
pub async fn memories(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    limit: i64,
) -> Result<Vec<View>, Error> {
    let rows: Vec<MemoryRow> = sqlx::query_as(memory_views!(
        "SELECT workspace_id, id, audience, version, seq,
                row_number() OVER (ORDER BY seq DESC) AS ord
         FROM memories WHERE workspace_id = $1 ORDER BY seq DESC LIMIT $2"
    ))
    .bind(workspace.0)
    .bind(limit)
    .fetch_all(db)
    .await
    .map_err(database_error)?;
    Ok(memory_views(rows)?
        .into_iter()
        .map(|(_, view)| view)
        .collect())
}

/// One memory of the acting person's, as they read it.
pub async fn memory(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    id: MemoryId,
) -> Result<Option<View>, Error> {
    let rows: Vec<MemoryRow> = sqlx::query_as(memory_views!(
        "SELECT workspace_id, id, audience, version, seq, 1 AS ord
         FROM memories WHERE workspace_id = $1 AND id = $2"
    ))
    .bind(workspace.0)
    .bind(id.0)
    .fetch_all(db)
    .await
    .map_err(database_error)?;
    Ok(memory_views(rows)?.pop().map(|(_, view)| view))
}

/// One version of the acting person's memory `$2` in the workspace `$1`,
/// the one `$which` names, with whose agents the memory is for.
macro_rules! memory_version {
    ($which:literal) => {
        concat!(
            "SELECT m.id AS memory_id, m.audience, m.version AS head, m.seq, ",
            memory_columns!(),
            "
             FROM memory_versions v
             JOIN memories m ON m.workspace_id = v.workspace_id AND m.id = v.memory_id
             WHERE v.workspace_id = $1 AND v.memory_id = $2 AND ",
            $which
        )
    };
}

fn audience_and_version(row: MemoryRow) -> Result<(Audience, Version), Error> {
    let audience = stored("memories.audience", &row.audience)?;
    Ok((audience, row.version()?))
}

/// The version of the acting person's memory that the change `request` made,
/// if it made one.
pub async fn memory_made_by(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    id: MemoryId,
    request: RequestId,
) -> Result<Option<Version>, Error> {
    let row: Option<MemoryRow> = sqlx::query_as(memory_version!("v.request_id = $3"))
        .bind(workspace.0)
        .bind(id.0)
        .bind(request.0)
        .fetch_optional(db)
        .await
        .map_err(database_error)?;
    row.map(MemoryRow::version).transpose()
}

/// Version `version` of the acting person's memory, and whose agents the
/// memory is for.
pub async fn memory_version(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    id: MemoryId,
    version: i64,
) -> Result<Option<(Audience, Version)>, Error> {
    let row: Option<MemoryRow> = sqlx::query_as(memory_version!("v.version = $3"))
        .bind(workspace.0)
        .bind(id.0)
        .bind(version)
        .fetch_optional(db)
        .await
        .map_err(database_error)?;
    row.map(audience_and_version).transpose()
}

#[derive(FromRow)]
struct EvaluationRow {
    id: Uuid,
    label: String,
    kind: String,
    repository: String,
    baseline: Option<String>,
    set_name: Option<String>,
    new_release: bool,
    blind: bool,
    judge: Option<String>,
    seq: i64,
    recorded_at: String,
}

#[derive(FromRow)]
struct RunRow {
    evaluation_id: Uuid,
    client: String,
    client_version: Option<String>,
    model: Option<String>,
    mode: Option<String>,
    effort: Option<String>,
    ended: String,
    tests: Option<String>,
    files: Option<i64>,
    added: Option<i64>,
    removed: Option<i64>,
    seconds: Option<i64>,
    tokens: Option<i64>,
    requests: Option<i64>,
    score: Option<f64>,
    kept: bool,
}

/// A stored count back as the record's, or the column named as unreadable.
fn measure(column: &'static str, value: Option<i64>) -> Result<Option<u32>, Error> {
    value
        .map(|n| u32::try_from(n).map_err(|_| unreadable(column)))
        .transpose()
}

impl RunRow {
    fn run(self) -> Result<Run, Error> {
        Ok(Run {
            client: self.client,
            client_version: self.client_version,
            model: self.model,
            mode: self.mode,
            effort: self.effort,
            ended: stored("evaluation_runs.ended", &self.ended)?,
            tests: self
                .tests
                .map(|tests| stored("evaluation_runs.tests", &tests))
                .transpose()?,
            files: measure("evaluation_runs.files", self.files)?,
            added: measure("evaluation_runs.added", self.added)?,
            removed: measure("evaluation_runs.removed", self.removed)?,
            seconds: measure("evaluation_runs.seconds", self.seconds)?,
            tokens: measure("evaluation_runs.tokens", self.tokens)?,
            requests: measure("evaluation_runs.requests", self.requests)?,
            score: self.score,
            kept: self.kept,
        })
    }
}

/// `rows`, each with its runs, in the order given, beside its place in the
/// feed.
async fn with_runs(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    rows: Vec<EvaluationRow>,
) -> Result<Vec<(i64, Recorded)>, Error> {
    let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
    let runs: Vec<RunRow> = sqlx::query_as(
        "SELECT evaluation_id, client, client_version, model, mode, effort, ended, tests, files,
                added, removed, seconds, tokens, requests, score, kept
         FROM evaluation_runs
         WHERE workspace_id = $1 AND evaluation_id = ANY($2)
         ORDER BY evaluation_id, position",
    )
    .bind(workspace.0)
    .bind(&ids)
    .fetch_all(&mut *db)
    .await
    .map_err(database_error)?;
    let mut by_record: HashMap<Uuid, Vec<Run>> = HashMap::new();
    for run in runs {
        by_record
            .entry(run.evaluation_id)
            .or_default()
            .push(run.run()?);
    }
    rows.into_iter()
        .map(|row| {
            let evaluation = Evaluation {
                id: row.id.into(),
                label: row.label,
                kind: row.kind,
                repository: row.repository,
                baseline: row
                    .baseline
                    .map(|tests| stored("evaluations.baseline", &tests))
                    .transpose()?,
                set: row.set_name,
                new_release: row.new_release,
                blind: row.blind,
                judge: row.judge,
                runs: by_record.remove(&row.id).unwrap_or_default(),
            };
            Ok((
                row.seq,
                Recorded {
                    evaluation,
                    recorded_at: row.recorded_at,
                },
            ))
        })
        .collect()
}

/// The records `$rest` of the query picks from the workspace `$1`.
macro_rules! evaluation_rows {
    ($rest:literal) => {
        concat!(
            "SELECT id, label, kind, repository, baseline, set_name, new_release, blind, judge,
                    seq, app.utc(recorded_at) AS recorded_at
             FROM evaluations WHERE workspace_id = $1",
            $rest
        )
    };
}

/// One record in the workspace.
pub async fn evaluation(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    id: EvaluationId,
) -> Result<Option<Recorded>, Error> {
    let rows: Vec<EvaluationRow> = sqlx::query_as(evaluation_rows!(" AND id = $2"))
        .bind(workspace.0)
        .bind(id.0)
        .fetch_all(&mut *db)
        .await
        .map_err(database_error)?;
    Ok(with_runs(db, workspace, rows)
        .await?
        .pop()
        .map(|(_, recorded)| recorded))
}

/// The records sent there after `since`, oldest first: at most `limit`, each
/// with its place in the feed.
pub async fn evaluations_since(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    since: i64,
    limit: i64,
) -> Result<Vec<(i64, Recorded)>, Error> {
    let rows: Vec<EvaluationRow> =
        sqlx::query_as(evaluation_rows!(" AND seq > $2 ORDER BY seq LIMIT $3"))
            .bind(workspace.0)
            .bind(since)
            .bind(limit)
            .fetch_all(&mut *db)
            .await
            .map_err(database_error)?;
    with_runs(db, workspace, rows).await
}

/// The records sent there, newest first: at most `limit`.
pub async fn evaluations(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    limit: i64,
) -> Result<Vec<Recorded>, Error> {
    let rows: Vec<EvaluationRow> = sqlx::query_as(evaluation_rows!(" ORDER BY seq DESC LIMIT $2"))
        .bind(workspace.0)
        .bind(limit)
        .fetch_all(&mut *db)
        .await
        .map_err(database_error)?;
    Ok(with_runs(db, workspace, rows)
        .await?
        .into_iter()
        .map(|(_, recorded)| recorded)
        .collect())
}

/// A record the acting person sends, at the end of the feed, with its runs in
/// their order.
pub async fn insert_evaluation(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    sender: PersonId,
    evaluation: &Evaluation,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO evaluations (workspace_id, id, sent_by, label, kind, repository, baseline,
             set_name, new_release, blind, judge, seq)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, nextval('sync_feed'))",
    )
    .bind(workspace.0)
    .bind(evaluation.id.0)
    .bind(sender.0)
    .bind(&evaluation.label)
    .bind(&evaluation.kind)
    .bind(&evaluation.repository)
    .bind(evaluation.baseline.map(Tests::as_str))
    .bind(&evaluation.set)
    .bind(evaluation.new_release)
    .bind(evaluation.blind)
    .bind(&evaluation.judge)
    .execute(&mut *db)
    .await
    .map_err(database_error)?;
    for (position, run) in (0_i16..).zip(&evaluation.runs) {
        sqlx::query(
            "INSERT INTO evaluation_runs (workspace_id, evaluation_id, position, client,
                 client_version, model, mode, effort, ended, tests, files, added, removed,
                 seconds, tokens, requests, score, kept)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16,
                     $17, $18)",
        )
        .bind(workspace.0)
        .bind(evaluation.id.0)
        .bind(position)
        .bind(&run.client)
        .bind(&run.client_version)
        .bind(&run.model)
        .bind(&run.mode)
        .bind(&run.effort)
        .bind(run.ended.as_str())
        .bind(run.tests.map(Tests::as_str))
        .bind(run.files.map(i64::from))
        .bind(run.added.map(i64::from))
        .bind(run.removed.map(i64::from))
        .bind(run.seconds.map(i64::from))
        .bind(run.tokens.map(i64::from))
        .bind(run.requests.map(i64::from))
        .bind(run.score)
        .bind(run.kept)
        .execute(&mut *db)
        .await
        .map_err(database_error)?;
    }
    Ok(())
}

#[derive(FromRow)]
struct TallyRow {
    kind: String,
    evaluations: i64,
    none_kept: i64,
    client: String,
    model: Option<String>,
    runs: i64,
    kept: i64,
}

/// For each kind of work recorded there, how often each agent's run was
/// kept: kinds by name, agents most often kept first.
pub async fn evaluation_tallies(
    db: &mut PgConnection,
    workspace: WorkspaceId,
) -> Result<Vec<KindTally>, Error> {
    let rows: Vec<TallyRow> = sqlx::query_as(
        "WITH records AS (
             SELECT e.id, e.kind, NOT EXISTS (SELECT 1 FROM evaluation_runs r
                 WHERE r.workspace_id = e.workspace_id AND r.evaluation_id = e.id AND r.kept)
                 AS none_kept
             FROM evaluations e WHERE e.workspace_id = $1
         ), kinds AS (
             SELECT kind, count(*) AS evaluations, count(*) FILTER (WHERE none_kept) AS none_kept
             FROM records GROUP BY kind
         )
         SELECT k.kind, k.evaluations, k.none_kept, r.client, r.model, count(*) AS runs,
                count(*) FILTER (WHERE r.kept) AS kept
         FROM kinds k
         JOIN records e ON e.kind = k.kind
         JOIN evaluation_runs r ON r.workspace_id = $1 AND r.evaluation_id = e.id
         GROUP BY k.kind, k.evaluations, k.none_kept, r.client, r.model
         ORDER BY k.kind, kept DESC, runs DESC, r.client, r.model NULLS FIRST",
    )
    .bind(workspace.0)
    .fetch_all(db)
    .await
    .map_err(database_error)?;
    let mut tallies: Vec<KindTally> = Vec::new();
    for row in rows {
        let agent = AgentTally {
            client: row.client,
            model: row.model,
            runs: row.runs,
            kept: row.kept,
        };
        match tallies.last_mut() {
            Some(tally) if tally.kind == row.kind => tally.agents.push(agent),
            _ => tallies.push(KindTally {
                kind: row.kind,
                evaluations: row.evaluations,
                none_kept: row.none_kept,
                agents: vec![agent],
            }),
        }
    }
    Ok(tallies)
}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;
    use telmoni_log::test_support::Capture;

    #[sqlx::test]
    async fn diagnostics_keep_codes_but_never_database_or_decode_values(pool: sqlx::PgPool) {
        let marker = "private-value-fixture";
        let database = sqlx::query("SELECT $1::text::integer")
            .bind(marker)
            .execute(&pool)
            .await
            .unwrap_err();
        assert!(database.to_string().contains(marker));
        let captured = Capture::start();
        database_error(database);
        database_error(sqlx::Error::Decode(std::io::Error::other(marker).into()));
        database_error(sqlx::Error::Protocol(marker.into()));
        let output = captured.text();
        assert!(output.contains("22P02"));
        assert!(output.contains("decode"));
        assert!(!output.contains(marker));
    }

    /// A stored value that fails its rule is logged by its column, never as
    /// the value itself.
    #[test]
    fn an_unreadable_value_is_named_by_its_column_only() {
        let captured = Capture::start();
        assert_eq!(
            stored::<Role>("workspace_members.role", "private-role-fixture"),
            Err(Error::Internal)
        );
        let output = captured.text();
        assert!(output.contains("event=\"database.unreadable_value\""));
        assert!(output.contains("workspace_members.role"));
        assert!(!output.contains("private-role-fixture"));
    }
}
