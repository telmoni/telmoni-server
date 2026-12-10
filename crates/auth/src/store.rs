//! Every SQL statement. Plain functions over a connection, so the service can
//! run several in one transaction.

use sqlx::{FromRow, PgConnection};
use telmoni_types::{
    AuditAction, Error, InviteId, PersonId, RequestId, Role, RoleChangeId, TokenHash, WorkspaceId,
    dto::{
        AuditEvent, IncomingInvite, InvitePreview, InviteState, InviteSummary, Matches, Me, Member,
        OwnedWorkspace, RoleChange, SessionHolder, SessionSummary, WorkspaceDetail,
        WorkspaceSummary,
    },
};
use uuid::Uuid;

use crate::service::SignedIn;

/// Whether the database holds exactly this build's tables, asked as the app:
/// each migration applied, by its checksum, and none this build lacks. A
/// database never migrated, or migrated before the app could ask, is not.
///
/// # Errors
/// The migration log cannot be read for another reason.
pub async fn schema_is_current(app: &sqlx::PgPool) -> Result<bool, sqlx::Error> {
    let applied: Vec<(i64, Vec<u8>)> = match sqlx::query_as(
        "SELECT version, checksum FROM _sqlx_migrations WHERE success ORDER BY version",
    )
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
    let migrator = crate::migrator();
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

/// A role as a row holds it: the `workspace_role` domain is `Role`'s.
pub fn stored_role(column: &'static str, role: &str) -> Result<Role, Error> {
    role.parse().map_err(|_| unreadable(column))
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
            role: stored_role("workspace_members.role", &self.role)?,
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
    sqlx::query("SELECT pg_advisory_xact_lock(app.person_lock($1))")
        .bind(person.0)
        .execute(db)
        .await
        .map_err(database_error)?;
    Ok(())
}

/// Competing billing actions fail before waiting for a provider or a billing connection.
pub async fn try_billing_action(db: &mut PgConnection, person: PersonId) -> Result<(), Error> {
    let held: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(app.billing_lock($1))")
        .bind(person.0)
        .fetch_one(db)
        .await
        .map_err(database_error)?;
    if !held {
        return Err(Error::Conflict(
            "A billing change is already in progress. Please try again shortly.".into(),
        ));
    }
    Ok(())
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
         ORDER BY array_position(ARRAY['owner', 'admin', 'member'], m.role), label,
                  m.created_at
         LIMIT $3",
    )
    .bind(workspace.0)
    .bind(search)
    .bind(limit)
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
                role: stored_role("workspace_members.role", &r.role)?,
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
    role.map(|role| stored_role("workspace_members.role", &role))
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
                role: stored_role("invites.role", &r.role)?,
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
            role: stored_role("invites.role", &row.role)?,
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
    sqlx::query("SELECT pg_advisory_xact_lock(app.billing_lock($1))")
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
    sqlx::query("SELECT pg_advisory_xact_lock(app.members_lock($1))")
        .bind(workspace.0)
        .execute(db)
        .await
        .map_err(database_error)?;
    Ok(())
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
                action: r
                    .action
                    .parse()
                    .map_err(|_| unreadable("audit_events.action"))?,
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
                old_role: stored_role("role_changes.old_role", &r.old_role)?,
                new_role: stored_role("role_changes.new_role", &r.new_role)?,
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
                role: stored_role("invites.role", &r.role)?,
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
            stored_role("workspace_members.role", "private-role-fixture"),
            Err(Error::Internal)
        );
        let output = captured.text();
        assert!(output.contains("event=\"database.unreadable_value\""));
        assert!(output.contains("workspace_members.role"));
        assert!(!output.contains("private-role-fixture"));
    }
}
