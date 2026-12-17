//! Row-level security, tested around the Rust code: raw SQL as `telmoni_app`,
//! as if a handler forgot its check. Each of these must be refused by the
//! database itself.

use sqlx::{PgPool, Postgres, Transaction};
use telmoni_auth::service::{SIGN_IN_ATTEMPT_MINUTES, Stale, Verdict};
use telmoni_auth::test_support::{
    auth, blocked_on_lock, evaluated, join, lock_person, person, remembered, session,
};
use telmoni_types::{
    Error, MemoryId, PersonId, RequestId, Role, TokenHash, WorkspaceId,
    memory::{Audience, State},
};

/// A transaction as the app acting for `person` (or for nobody), as the
/// service opens every one.
async fn acting_as(pool: &PgPool, person: Option<PersonId>) -> Transaction<'static, Postgres> {
    auth(pool).scoped(person).await.unwrap()
}

async fn count(tx: &mut Transaction<'_, Postgres>, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(&mut **tx)
        .await
        .unwrap()
}

async fn affected(tx: &mut Transaction<'_, Postgres>, sql: &str) -> Result<u64, sqlx::Error> {
    // A savepoint, so a refused statement does not abort the whole test transaction.
    sqlx::query("SAVEPOINT s").execute(&mut **tx).await.unwrap();
    let result = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(&mut **tx)
        .await
        .map(|r| r.rows_affected());
    if result.is_err() {
        sqlx::query("ROLLBACK TO SAVEPOINT s")
            .execute(&mut **tx)
            .await
            .unwrap();
    }
    result
}

/// Ada owns "Lab"; Grace is its admin and Linus a member. Mallory belongs
/// to nothing.
struct World {
    workspace: WorkspaceId,
    ada: PersonId,
    grace: PersonId,
    linus: PersonId,
    mallory: PersonId,
}

async fn world(pool: &PgPool) -> World {
    let auth = auth(pool);
    let ada = person(pool, "ada").await;
    let workspace = auth.create_workspace(ada, "Lab").await.unwrap();
    let (grace, linus, mallory) = (
        person(pool, "grace").await,
        person(pool, "linus").await,
        person(pool, "mallory").await,
    );
    join(pool, workspace.id, grace, Role::Admin).await;
    join(pool, workspace.id, linus, Role::Member).await;
    World {
        workspace: workspace.id,
        ada,
        grace,
        linus,
        mallory,
    }
}

/// Lab holding one open invitation, Ada's doing.
async fn held_by_lab(pool: &PgPool, w: &World) {
    auth(pool)
        .create_invite(
            w.ada,
            w.workspace,
            Role::Member,
            Some("invited@example.com"),
        )
        .await
        .unwrap();
}

/// Two CLI sign-ins waiting on an answer: `BCDFGHJK` and `CDFGHJKL`.
async fn two_device_requests(pool: &PgPool) {
    sqlx::query(
        "INSERT INTO device_authorizations (device_code_hash, user_code, expires_at)
         VALUES ($1, 'BCDFGHJK', now() + interval '10 minutes'),
                ($2, 'CDFGHJKL', now() + interval '10 minutes')",
    )
    .bind([5u8; 32].as_slice())
    .bind([6u8; 32].as_slice())
    .execute(pool)
    .await
    .unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_acting_sees_nothing(pool: PgPool) {
    let w = world(&pool).await;
    session(&pool, &[7u8; 32], w.ada).await;
    let mut tx = acting_as(&pool, None).await;
    for table in [
        "workspaces",
        "workspace_members",
        "audit_events",
        "persons",
        "sessions",
    ] {
        assert_eq!(count(&mut tx, table).await, 0, "{table}");
    }
}

/// A person sees themselves and those they share a workspace with, and
/// changes only their own choices: never an address, a verification, an
/// identity or anyone else's row, and no home workspace of a stranger's.
#[sqlx::test(migrations = "./migrations")]
async fn people_see_their_workspaces_and_change_only_their_own_choices(pool: PgPool) {
    let w = world(&pool).await;
    let stranger_workspace = auth(&pool)
        .create_workspace(w.mallory, "Elsewhere")
        .await
        .unwrap()
        .id
        .0;
    let mut tx = acting_as(&pool, Some(w.linus)).await;
    assert_eq!(count(&mut tx, "persons").await, 3, "Ada, Grace and himself");
    for column in [
        "email = 'taken@example.com'",
        "email_verified = false",
        "subject = 'other'",
    ] {
        assert!(
            affected(
                &mut tx,
                &format!("UPDATE persons SET {column} WHERE id = '{}'", w.linus)
            )
            .await
            .is_err(),
            "{column}"
        );
    }
    assert_eq!(
        affected(
            &mut tx,
            &format!(
                "UPDATE persons SET display_name = 'Ada?' WHERE id = '{}'",
                w.ada
            )
        )
        .await
        .unwrap(),
        0
    );
    assert!(
        affected(
            &mut tx,
            &format!(
                "UPDATE persons SET home_workspace_id = '{stranger_workspace}' WHERE id = '{}'",
                w.linus
            )
        )
        .await
        .is_err(),
        "not a stranger's workspace"
    );
    assert_eq!(
        affected(
            &mut tx,
            &format!(
                "UPDATE persons SET display_name = 'Linus' WHERE id = '{}'",
                w.linus
            )
        )
        .await
        .unwrap(),
        1
    );
    assert_eq!(
        affected(
            &mut tx,
            &format!("DELETE FROM persons WHERE id = '{}'", w.mallory)
        )
        .await
        .unwrap(),
        0
    );
    assert!(
        affected(
            &mut tx,
            "INSERT INTO persons (id, issuer, subject) VALUES (gen_random_uuid(), 'x', 'y')"
        )
        .await
        .is_err(),
        "people are made only by signing in"
    );
}

/// Sessions are their person's alone: another's is neither seen, ended, nor
/// started in their name.
#[sqlx::test(migrations = "./migrations")]
async fn sessions_are_their_persons_own(pool: PgPool) {
    let w = world(&pool).await;
    session(&pool, &[7u8; 32], w.ada).await;
    let mut tx = acting_as(&pool, Some(w.grace)).await;
    assert_eq!(count(&mut tx, "sessions").await, 0);
    assert_eq!(affected(&mut tx, "DELETE FROM sessions").await.unwrap(), 0);
    assert!(
        affected(
            &mut tx,
            &format!("INSERT INTO sessions (token_hash, person_id, expires_at) VALUES ('\\x08', '{}', now())", w.ada)
        )
        .await
        .is_err()
    );
}

/// A deletion code is its person's alone: another's is neither seen, spent,
/// replaced, nor planted in their name, even by someone sharing a workspace.
#[sqlx::test(migrations = "./migrations")]
async fn deletion_codes_are_their_persons_own(pool: PgPool) {
    use telmoni_auth::service::DeletionCodes;
    let w = world(&pool).await;
    auth(&pool)
        .with_deletion_codes(DeletionCodes::WhenVerified)
        .new_deletion_code(w.ada)
        .await
        .unwrap();
    let mut tx = acting_as(&pool, Some(w.grace)).await;
    assert_eq!(count(&mut tx, "deletion_codes").await, 0);
    for sql in [
        "DELETE FROM deletion_codes".to_owned(),
        "UPDATE deletion_codes SET misses = 0, code_hash = '\\x00'".to_owned(),
    ] {
        assert_eq!(affected(&mut tx, &sql).await.unwrap(), 0, "{sql}");
    }
    assert!(
        affected(
            &mut tx,
            &format!(
                "INSERT INTO deletion_codes (person_id, code_hash, expires_at) VALUES ('{}', sha256('x'), now())",
                w.linus
            )
        )
        .await
        .is_err()
    );
    // Nor is one handed to someone else.
    let mut own = acting_as(&pool, Some(w.ada)).await;
    assert!(
        affected(
            &mut own,
            "UPDATE deletion_codes SET person_id = gen_random_uuid()"
        )
        .await
        .is_err()
    );
}

/// Identity lookups, writes and session cleanup are confined to the sign-in scope.
#[sqlx::test(migrations = "./migrations")]
async fn identity_helpers_require_an_unscoped_transaction(pool: PgPool) {
    let w = world(&pool).await;
    let a = auth(&pool);
    let address = "invitee@example.com";
    a.create_invite(w.ada, w.workspace, Role::Member, Some(address))
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO sessions (person_id, token_hash, provider_session, expires_at, kind, machine_id)
                 VALUES ($1, 'live', 'test', now() + interval '1 hour', 'browser', NULL),
                        ($1, 'expired', NULL, now() - interval '1 hour', 'browser', NULL),
                        ($1, 'expired-cli', NULL, now() - interval '1 hour', 'cli', gen_random_uuid())",
    )
    .bind(w.ada.0)
    .execute(&pool)
    .await
    .unwrap();
    for (scope, allowed) in [(Some(w.mallory), false), (None, true)] {
        let mut tx = acting_as(&pool, scope).await;
        let results: (bool, bool, bool, bool, bool, bool) = sqlx::query_as(
            "SELECT app.identity_known('test','ada'),
                    app.address_taken('ada@example.com','test','mallory'),
                    app.invited_email($1), EXISTS (SELECT 1 FROM app.session('live')),
                    app.sign_in($2,'test','ada','ada@example.com',true,'Ada') IS NOT NULL,
                    app.end_session('live') IS NOT NULL",
        )
        .bind(address)
        .bind(w.ada.0)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(
            results,
            (allowed, allowed, allowed, allowed, allowed, allowed)
        );
        sqlx::query("SELECT app.forget_expired_sessions()")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(remaining, if allowed { 0 } else { 3 });
    }
}

/// The app may charge a network before authentication, never inspect or clear its history.
#[sqlx::test(migrations = "./migrations")]
async fn sign_in_windows_are_private_and_charged_only_before_sign_in(pool: PgPool) {
    let ada = person(&pool, "ada").await;
    for scope in [None, Some(ada)] {
        let mut tx = acting_as(&pool, scope).await;
        for table in ["sign_in_salt", "sign_in_windows"] {
            for query in ["SELECT * FROM", "DELETE FROM"] {
                let err = affected(&mut tx, &format!("{query} {table}"))
                    .await
                    .unwrap_err();
                assert_eq!(
                    err.as_database_error().unwrap().code().as_deref(),
                    Some("42501")
                );
            }
        }
        let salt: Option<uuid::Uuid> = sqlx::query_scalar("SELECT app.sign_in_salt()")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(salt.is_some(), scope.is_none());
        let charge = affected(&mut tx, "SELECT app.sign_in_retry_after('start', 4999)").await;
        if scope.is_none() {
            charge.unwrap();
            for invalid in ["'unknown', 0", "'start', -1", "'start', 5000"] {
                let err = affected(
                    &mut tx,
                    &format!("SELECT app.sign_in_retry_after({invalid})"),
                )
                .await
                .unwrap_err();
                assert_eq!(
                    err.as_database_error().unwrap().code().as_deref(),
                    Some("23514")
                );
            }
        } else {
            assert_eq!(
                charge
                    .unwrap_err()
                    .as_database_error()
                    .unwrap()
                    .code()
                    .as_deref(),
                Some("42501")
            );
        }
        tx.commit().await.unwrap();
    }
    let count: i32 = sqlx::query_scalar("SELECT cardinality(attempts) FROM sign_in_windows")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

/// Only the signed-out scope may start an attempt, and its cookie and verifier expire together.
#[sqlx::test(migrations = "./migrations")]
async fn a_login_attempt_lasts_as_long_as_its_cookie(pool: PgPool) {
    let ada = person(&pool, "ada").await;
    for scope in [Some(ada), None] {
        let mut tx = acting_as(&pool, scope).await;
        let started: i64 = sqlx::query_scalar(
            "SELECT extract(epoch FROM now())::bigint
             FROM app.save_login_attempt('state', 'nonce', 'verifier')",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let expires: Option<i64> = sqlx::query_scalar(
            "SELECT extract(epoch FROM expires_at)::bigint FROM login_attempts WHERE state = 'state'",
        )
        .fetch_optional(&pool)
        .await
        .unwrap();
        assert_eq!(
            expires,
            scope
                .is_none()
                .then_some(started + SIGN_IN_ATTEMPT_MINUTES * 60)
        );
    }
}

/// Each kind of session is taken and ended only by its own check; the app starts only a browser's.
#[sqlx::test(migrations = "./migrations")]
async fn a_session_is_taken_only_as_its_own_kind(pool: PgPool) {
    let w = world(&pool).await;
    sqlx::query(
        "INSERT INTO sessions (token_hash, person_id, expires_at, kind, machine_id)
         VALUES ('browser', $1, now() + interval '1 hour', 'browser', NULL),
                ('cli', $1, now() + interval '1 hour', 'cli', gen_random_uuid())",
    )
    .bind(w.ada.0)
    .execute(&pool)
    .await
    .unwrap();
    let kinds = async || -> Vec<String> {
        sqlx::query_scalar("SELECT kind FROM sessions ORDER BY kind")
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    for (scope, allowed) in [(Some(w.ada), false), (None, true)] {
        let mut tx = acting_as(&pool, scope).await;
        let taken: (bool, bool, bool, bool) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM app.session('browser')),
                    EXISTS (SELECT 1 FROM app.session('cli')),
                    EXISTS (SELECT 1 FROM app.cli_session('cli')),
                    EXISTS (SELECT 1 FROM app.cli_session('browser'))",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(taken, (allowed, false, allowed, false), "{scope:?}");
        sqlx::query("SELECT app.end_session('cli'), app.end_cli_session('browser')")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(kinds().await, ["browser", "cli"], "{scope:?}");
    }
    let mut tx = acting_as(&pool, None).await;
    let ended: Option<uuid::Uuid> = sqlx::query_scalar("SELECT app.end_cli_session('cli')")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(ended, Some(w.ada.0));
    tx.commit().await.unwrap();
    assert_eq!(kinds().await, ["browser"]);

    let mut tx = acting_as(&pool, Some(w.ada)).await;
    let insert = |columns: &str, values: &str| {
        format!(
            "INSERT INTO sessions (token_hash, person_id, expires_at{columns})
             VALUES ('\\x09', '{}', now() + interval '1 hour'{values})",
            w.ada
        )
    };
    assert!(
        affected(&mut tx, &insert(", kind", ", 'cli'"))
            .await
            .is_err()
    );
    assert!(
        affected(
            &mut tx,
            &insert(", kind, machine_id", ", 'cli', gen_random_uuid()")
        )
        .await
        .is_err(),
        "the CLI's"
    );
    assert_eq!(
        affected(&mut tx, &insert("", "")).await.unwrap(),
        1,
        "a browser's"
    );
}

/// The machines of two people in the same workspace are private, even
/// when one knows the other's session hash.
#[sqlx::test(migrations = "./migrations")]
async fn machines_belong_only_to_their_signed_in_person(pool: PgPool) {
    let w = world(&pool).await;
    sqlx::query(
        "INSERT INTO sessions (token_hash, person_id, expires_at, kind, machine_id)
         VALUES ('ada', $1, now() + interval '1 hour', 'cli', gen_random_uuid()),
                ('grace', $2, now() + interval '1 hour', 'cli', gen_random_uuid()),
                ('old', $1, now() - interval '1 hour', 'cli', gen_random_uuid()),
                ('browser', $1, now() + interval '1 hour', 'browser', NULL)",
    )
    .bind(w.ada.0)
    .bind(w.grace.0)
    .execute(&pool)
    .await
    .unwrap();
    for person in [Some(w.ada), Some(w.grace), None] {
        let mut tx = acting_as(&pool, person).await;
        let seen: (i64, bool, bool, bool, bool) = sqlx::query_as(
            "SELECT count(machine_id), app.hold_machine('ada') IS NOT NULL,
                    app.hold_machine('grace') IS NOT NULL, app.hold_machine('old') IS NOT NULL,
                    app.hold_machine('browser') IS NOT NULL FROM sessions",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let ada = person == Some(w.ada);
        let grace = person == Some(w.grace);
        assert_eq!(
            seen,
            (
                i64::from(ada) * 2 + i64::from(grace),
                ada,
                grace,
                false,
                false
            )
        );
        assert_eq!(
            affected(
                &mut tx,
                "DELETE FROM sessions WHERE person_id <> app.person_id()"
            )
            .await
            .unwrap(),
            0
        );
    }
    let a = auth(&pool);
    assert_eq!(a.machines(w.ada, w.workspace).await.unwrap().len(), 1);
    assert_eq!(
        a.machines(w.mallory, w.workspace).await,
        Err(Error::NotFound)
    );
}

/// A sign-out while the machine waits for the feed lock wins over its pending write.
#[sqlx::test(migrations = "./migrations")]
async fn a_machine_waiting_to_sync_loses_its_sign_in(pool: PgPool) {
    let w = world(&pool).await;
    let a = auth(&pool);
    let browser = TokenHash::from([1u8; 32]);
    session(&pool, browser.as_bytes(), w.ada).await;
    let start = a.start_device_sign_in(None).await.unwrap();
    a.answer_device_request(w.ada, browser, &start.user_code, true, None)
        .await
        .unwrap();
    let telmoni_auth::service::DevicePoll::SignedIn(token, _) = a
        .poll_device_sign_in(&start.device_code, None)
        .await
        .unwrap()
    else {
        panic!("expected an approved sign-in")
    };
    let cli = a.cli_session(token.secret()).await.unwrap().unwrap();
    let mut held = acting_as(&pool, Some(w.ada)).await;
    sqlx::query("SELECT pg_advisory_xact_lock(app.sync_lock($1))")
        .bind(w.workspace.0)
        .execute(&mut *held)
        .await
        .unwrap();
    let logout = async {
        blocked_on_lock(&pool, &mut held).await;
        a.cli_logout(token.secret()).await.unwrap();
        held.commit().await.unwrap();
    };
    let record = evaluated();
    let (result, ()) = tokio::join!(a.record_evaluation(&cli, w.workspace, &record), logout);
    assert!(matches!(result, Err(Error::Unauthenticated)));
    assert!(
        a.evaluations(w.ada, w.workspace)
            .await
            .unwrap()
            .0
            .is_empty()
    );
    assert!(a.machines(w.ada, w.workspace).await.unwrap().is_empty());
}

/// A session is marked active by its own check, at most once a minute, and never by a background recheck; the app cannot write the mark, nor change a location.
#[sqlx::test(migrations = "./migrations")]
async fn a_session_is_marked_active_at_most_once_a_minute(pool: PgPool) {
    let w = world(&pool).await;
    sqlx::query(
        "INSERT INTO sessions (token_hash, person_id, expires_at, kind, last_active_at, machine_id)
         VALUES ('browser', $1, now() + interval '1 hour', 'browser', now() - interval '30 seconds', NULL),
                ('cli', $1, now() + interval '1 hour', 'cli', now() - interval '30 seconds', gen_random_uuid())",
    )
    .bind(w.ada.0)
    .execute(&pool)
    .await
    .unwrap();
    let idle = async || -> Vec<f64> {
        sqlx::query_scalar(
            "SELECT extract(epoch FROM now() - last_active_at)::float8 FROM sessions ORDER BY kind",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let use_both = async |scope: Option<PersonId>| {
        let mut tx = acting_as(&pool, scope).await;
        sqlx::query("SELECT (SELECT count(*) FROM app.session('browser')), (SELECT count(*) FROM app.cli_session('cli'))")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    use_both(None).await;
    assert!(
        idle().await.iter().all(|&s| s >= 30.0),
        "within the minute: no write"
    );
    sqlx::query("UPDATE sessions SET last_active_at = now() - interval '2 minutes'")
        .execute(&pool)
        .await
        .unwrap();
    let mut tx = acting_as(&pool, None).await;
    let held: i64 = sqlx::query_scalar("SELECT count(*) FROM app.session_held('browser')")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let cli: i64 = sqlx::query_scalar("SELECT count(*) FROM app.session_held('cli')")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!((held, cli), (1, 0), "a browser's alone");
    assert!(
        idle().await.iter().all(|&s| s >= 120.0),
        "a background recheck marks nothing"
    );
    use_both(Some(w.ada)).await;
    assert!(
        idle().await.iter().all(|&s| s >= 120.0),
        "not while a person acts"
    );
    use_both(None).await;
    assert!(idle().await.iter().all(|&s| s < 5.0), "after it: written");

    let granted: Vec<String> = sqlx::query_scalar(
        "SELECT a || ' ' || p FROM (VALUES ('last_active_at','INSERT'), ('last_active_at','UPDATE'),
         ('location','UPDATE'), ('kind','INSERT'), ('kind','UPDATE'), ('machine_id','INSERT'),
         ('machine_id','UPDATE'), ('machine_name','INSERT'), ('machine_name','UPDATE')) v(a,p)
         WHERE has_column_privilege('telmoni_app', 'sessions', a, p) ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(granted.is_empty(), "unexpected column grants: {granted:?}");
    let mut tx = acting_as(&pool, Some(w.ada)).await;
    assert!(
        affected(&mut tx, "UPDATE sessions SET last_active_at = now()")
            .await
            .is_err()
    );
}

/// A CLI's sign-in is started and polled by nobody, answered by somebody, and its tables are closed to the app.
#[sqlx::test(migrations = "./migrations")]
async fn a_cli_sign_in_keeps_each_step_to_its_scope(pool: PgPool) {
    let w = world(&pool).await;
    let device = [5u8; 32];
    let start = "SELECT expires_in, poll_interval
                 FROM app.start_device_sign_in($1, 'BCDFGHJK', 'telmoni-cli/test')";
    let poll = "SELECT outcome, person FROM app.poll_device_sign_in($1, '\\x0b', NULL)";

    let mut tx = acting_as(&pool, Some(w.ada)).await;
    let started: Option<(i32, i32)> = sqlx::query_as(start)
        .bind(device.as_slice())
        .fetch_optional(&mut *tx)
        .await
        .unwrap();
    assert_eq!(started, None, "somebody starts none");
    tx.commit().await.unwrap();

    let mut tx = acting_as(&pool, None).await;
    let started: Option<(i32, i32)> = sqlx::query_as(start)
        .bind(device.as_slice())
        .fetch_optional(&mut *tx)
        .await
        .unwrap();
    assert_eq!(
        started,
        Some((600, 5)),
        "ten minutes, polled every five seconds"
    );
    let answered: (bool, bool) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM app.device_request('BCDFGHJK')),
                app.answer_device_request('\\x01', 'BCDFGHJK', true, NULL)",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(answered, (false, false), "nobody answers it");
    tx.commit().await.unwrap();

    let mut tx = acting_as(&pool, Some(w.grace)).await;
    for table in ["device_authorizations", "device_code_misses"] {
        assert!(
            affected(&mut tx, &format!("SELECT 1 FROM {table}"))
                .await
                .is_err(),
            "{table}"
        );
    }
    let polled: Option<(String, Option<uuid::Uuid>)> = sqlx::query_as(poll)
        .bind(device.as_slice())
        .fetch_optional(&mut *tx)
        .await
        .unwrap();
    assert_eq!(polled, None, "somebody polls none");
    session(&pool, b"graces", w.grace).await;
    let answered: bool =
        sqlx::query_scalar("SELECT app.answer_device_request('graces', 'BCDFGHJK', true, NULL)")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert!(answered);
    tx.commit().await.unwrap();

    let mut tx = acting_as(&pool, None).await;
    let polled: (String, Option<uuid::Uuid>) = sqlx::query_as(poll)
        .bind(device.as_slice())
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(
        polled,
        ("signed_in".into(), Some(w.grace.0)),
        "its approver's"
    );
    tx.commit().await.unwrap();
    let session: (String, String) =
        sqlx::query_as("SELECT kind, user_agent FROM sessions WHERE token_hash = '\\x0b'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(session, ("cli".into(), "telmoni-cli/test".into()));
}

/// Two polls of one approved code at once hand over one session: the second finds the code spent.
#[sqlx::test(migrations = "./migrations")]
async fn two_polls_of_one_approved_code_make_one_session(pool: PgPool) {
    let w = world(&pool).await;
    let device = [5u8; 32];
    sqlx::query(
        "INSERT INTO device_authorizations (device_code_hash, user_code, expires_at, state, approved_by)
         VALUES ($1, 'BCDFGHJK', now() + interval '10 minutes', 'approved', $2)",
    )
    .bind(device.as_slice())
    .bind(w.ada.0)
    .execute(&pool)
    .await
    .unwrap();
    let poll = "SELECT outcome FROM app.poll_device_sign_in($1, $2, NULL)";
    let mut first = acting_as(&pool, None).await;
    let outcome: String = sqlx::query_scalar(poll)
        .bind(device.as_slice())
        .bind([1u8; 32].as_slice())
        .fetch_one(&mut *first)
        .await
        .unwrap();
    assert_eq!(outcome, "signed_in");
    let mut racing = acting_as(&pool, None).await;
    let second = tokio::spawn(async move {
        let outcome: String = sqlx::query_scalar(poll)
            .bind(device.as_slice())
            .bind([2u8; 32].as_slice())
            .fetch_one(&mut *racing)
            .await
            .unwrap();
        racing.commit().await.unwrap();
        outcome
    });
    blocked_on_lock(&pool, &mut first).await;
    first.commit().await.unwrap();
    assert_eq!(second.await.unwrap(), "invalid_grant");
    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE kind = 'cli'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(sessions, 1);
}

/// An approval racing a sign-out of the others is voided if it came first, and refused if it came after.
#[sqlx::test(migrations = "./migrations")]
async fn an_approval_racing_a_sign_out_everywhere_is_voided_or_refused(pool: PgPool) {
    let w = world(&pool).await;
    let a = auth(&pool);
    let (kept, stolen) = (TokenHash::from([1u8; 32]), TokenHash::from([2u8; 32]));
    session(&pool, kept.as_bytes(), w.ada).await;
    session(&pool, stolen.as_bytes(), w.ada).await;
    two_device_requests(&pool).await;
    let state = async |code: &str| -> String {
        sqlx::query_scalar("SELECT state FROM device_authorizations WHERE user_code = $1")
            .bind(code)
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let answer = "SELECT app.answer_device_request($1, $2, true, NULL)";

    // Approved first, from the browser signing out: the sign-out waits for it, then voids it.
    let mut approving = acting_as(&pool, Some(w.ada)).await;
    let approved: bool = sqlx::query_scalar(answer)
        .bind(kept.as_bytes())
        .bind("BCDFGHJK")
        .fetch_one(&mut *approving)
        .await
        .unwrap();
    assert!(approved);
    let signing_out = {
        let a = a.clone();
        tokio::spawn(async move { a.end_all_sessions(w.ada, kept).await })
    };
    blocked_on_lock(&pool, &mut approving).await;
    approving.commit().await.unwrap();
    assert_eq!(signing_out.await.unwrap().map(|e| e.ended), Ok(2));
    assert_eq!(state("BCDFGHJK").await, "denied");

    // After it, no session of theirs approves anything, this browser's included.
    for session in [kept, stolen] {
        let mut late = acting_as(&pool, Some(w.ada)).await;
        let refused = sqlx::query_scalar::<_, bool>(answer)
            .bind(session.as_bytes())
            .bind("CDFGHJKL")
            .fetch_one(&mut *late)
            .await
            .unwrap_err();
        assert_eq!(
            refused
                .as_database_error()
                .and_then(|db| db.code())
                .as_deref(),
            Some("42501")
        );
    }
    assert_eq!(state("CDFGHJKL").await, "pending");
}

/// A sign-out everywhere racing a poll that redeems an approval waits for it, then ends the session it made.
#[sqlx::test(migrations = "./migrations")]
async fn a_sign_out_everywhere_ends_a_session_redeemed_meanwhile(pool: PgPool) {
    let w = world(&pool).await;
    let a = auth(&pool);
    let kept = TokenHash::from([1u8; 32]);
    session(&pool, kept.as_bytes(), w.ada).await;
    sqlx::query(
        "INSERT INTO device_authorizations (device_code_hash, user_code, expires_at, state, approved_by)
         VALUES ($1, 'BCDFGHJK', now() + interval '2 minutes', 'approved', $2)",
    )
    .bind([5u8; 32].as_slice())
    .bind(w.ada.0)
    .execute(&pool)
    .await
    .unwrap();
    let mut polling = acting_as(&pool, None).await;
    let outcome: String =
        sqlx::query_scalar("SELECT outcome FROM app.poll_device_sign_in($1, $2, NULL)")
            .bind([5u8; 32].as_slice())
            .bind([9u8; 32].as_slice())
            .fetch_one(&mut *polling)
            .await
            .unwrap();
    assert_eq!(outcome, "signed_in");
    let signing_out = {
        let a = a.clone();
        tokio::spawn(async move { a.end_all_sessions(w.ada, kept).await })
    };
    blocked_on_lock(&pool, &mut polling).await;
    polling.commit().await.unwrap();
    assert_eq!(
        signing_out.await.unwrap().map(|e| e.ended),
        Ok(2),
        "this browser's and the redeemed one"
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// Under a repeatable-read default, an approval behind a sign-out is still refused, and a sign-out behind an approval still voids it.
#[sqlx::test(migrations = "./migrations")]
async fn device_lock_orders_hold_under_a_repeatable_read_default(pool: PgPool) {
    let w = world(&pool).await;
    let repeatable = telmoni_auth::test_support::repeatable_pool(&pool);
    let a = auth(&repeatable);
    let (kept, stolen, taken) = (
        TokenHash::from([1u8; 32]),
        TokenHash::from([2u8; 32]),
        TokenHash::from([3u8; 32]),
    );
    for hash in [kept, stolen, taken] {
        session(&pool, hash.as_bytes(), w.ada).await;
    }
    two_device_requests(&pool).await;

    // A session ended under the person's lock while an approval from it waits.
    let mut ending = pool.begin().await.unwrap();
    lock_person(&mut ending, w.ada).await;
    sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
        .bind(taken.as_bytes())
        .execute(&mut *ending)
        .await
        .unwrap();
    let approving = {
        let a = a.clone();
        tokio::spawn(async move {
            a.answer_device_request(w.ada, taken, "CDFGHJKL", true, None)
                .await
        })
    };
    blocked_on_lock(&pool, &mut ending).await;
    ending.commit().await.unwrap();
    assert!(matches!(approving.await.unwrap(), Err(Error::Forbidden(_))));

    // An approval in flight while every session is signed out.
    let mut approval = acting_as(&pool, Some(w.ada)).await;
    let approved: bool =
        sqlx::query_scalar("SELECT app.answer_device_request($1, 'BCDFGHJK', true, NULL)")
            .bind(stolen.as_bytes())
            .fetch_one(&mut *approval)
            .await
            .unwrap();
    assert!(approved);
    let signing_out = {
        let a = a.clone();
        tokio::spawn(async move { a.end_all_sessions(w.ada, kept).await })
    };
    blocked_on_lock(&pool, &mut approval).await;
    approval.commit().await.unwrap();
    assert_eq!(signing_out.await.unwrap().map(|e| e.ended), Ok(2));
    let states: Vec<String> =
        sqlx::query_scalar("SELECT state FROM device_authorizations ORDER BY user_code")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(states, ["denied", "pending"]);
}

/// The app role may rewrite only the columns the service changes: never
/// which workspace is someone's default, or whose membership a row is.
#[sqlx::test(migrations = "./migrations")]
async fn an_admin_cannot_rewrite_what_the_matrix_keeps_from_them(pool: PgPool) {
    let w = world(&pool).await;
    let elsewhere = auth(&pool)
        .create_workspace(w.grace, "Graces")
        .await
        .unwrap()
        .id
        .0;
    let mut tx = acting_as(&pool, Some(w.grace)).await;
    let workspace = w.workspace.0;
    for (what, sql) in [
        (
            "which is a default",
            "UPDATE workspaces SET is_default = true".to_owned(),
        ),
        (
            "whose membership",
            format!(
                "UPDATE workspace_members SET person_id = '{}' WHERE person_id = '{}'",
                w.mallory, w.linus
            ),
        ),
        (
            "which workspace",
            format!(
                "UPDATE workspace_members SET workspace_id = '{elsewhere}' WHERE workspace_id = '{workspace}' AND person_id = '{}'",
                w.linus
            ),
        ),
    ] {
        assert!(affected(&mut tx, &sql).await.is_err(), "{what}");
    }
}

/// An event is recorded only in a workspace its writer belongs to: another
/// tenant's would reach that tenant's log.
#[sqlx::test(migrations = "./migrations")]
async fn an_event_is_recorded_only_in_ones_own_workspace(pool: PgPool) {
    let w = world(&pool).await;
    let theirs = auth(&pool)
        .create_workspace(w.mallory, "Elsewhere")
        .await
        .unwrap()
        .id
        .0;
    let mut tx = acting_as(&pool, Some(w.grace)).await;
    let refused = affected(
        &mut tx,
        &format!("SELECT app.audit('{theirs}', 'workspace.renamed', '')"),
    )
    .await;
    assert!(
        matches!(&refused, Err(e) if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("42501")),
        "{refused:?}"
    );
}

/// Nor one their role does not let them make: the log would tell of a
/// change that never happened.
#[sqlx::test(migrations = "./migrations")]
async fn an_event_needs_the_role_its_action_does(pool: PgPool) {
    let w = world(&pool).await;
    let record = format!(
        "SELECT app.audit('{}', 'workspace.renamed', 'Lab → Mine')",
        w.workspace.0
    );
    for (who, runs) in [(w.linus, false), (w.grace, true), (w.ada, true)] {
        let mut tx = acting_as(&pool, Some(who)).await;
        let recorded = affected(&mut tx, &record).await;
        assert_eq!(
            recorded
                .as_ref()
                .err()
                .and_then(|e| e.as_database_error())
                .and_then(|d| d.code())
                .as_deref(),
            (!runs).then_some("42501"),
            "{recorded:?}"
        );
        // Their own leaving is any member's to record.
        let left = format!("SELECT app.audit('{}', 'member.left', '')", w.workspace.0);
        assert!(affected(&mut tx, &left).await.is_ok());
    }
    let recorded: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_events WHERE action = 'workspace.renamed'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(recorded, 0, "nothing was committed");
}

/// The app runs only the `app.*` functions granted to it by name: those that
/// work inside the others (joining by a row, writing the log, the holds,
/// the triggers) are not its to call, and every new one starts closed.
/// An MCP client connected by Ada and by Linus, each to Lab, and Linus's
/// browser session (`linus-browser`): what the MCP tests start from.
async fn connected(pool: &PgPool, w: &World) -> uuid::Uuid {
    let client: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO mcp_clients (name, redirect_uris) VALUES ('Editor', ARRAY['https://editor.example/cb'])
         RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO mcp_grants (client_id, workspace_id, person_id, access_hash, access_expires_at,
                                 refresh_hash, expires_at)
         VALUES ($1, $2, $3, $5, now() + interval '1 hour', $6, now() + interval '90 days'),
                ($1, $2, $4, $7, now() + interval '1 hour', $8, now() + interval '90 days')",
    )
    .bind(client)
    .bind(w.workspace.0)
    .bind(w.ada.0)
    .bind(w.linus.0)
    .bind([11u8; 32].as_slice())
    .bind([12u8; 32].as_slice())
    .bind([21u8; 32].as_slice())
    .bind([22u8; 32].as_slice())
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO sessions (token_hash, person_id, expires_at) VALUES ('linus-browser', $1, now() + interval '1 day')",
    )
    .bind(w.linus.0)
    .execute(pool)
    .await
    .unwrap();
    client
}

/// A person reads and ends only their own MCP grants, never a token's hash,
/// and writes none directly; codes are the functions' alone. Every function
/// a client calls refuses once somebody is acting, and a code is issued only
/// to a member, for an address the client registered.
#[sqlx::test(migrations = "./migrations")]
async fn mcp_grants_are_their_persons_own(pool: PgPool) {
    let w = world(&pool).await;
    let client = connected(&pool, &w).await;

    let mut linus = acting_as(&pool, Some(w.linus)).await;
    assert_eq!(count(&mut linus, "mcp_grants").await, 1);
    assert_eq!(count(&mut linus, "mcp_clients").await, 1);
    for sql in [
        "SELECT access_hash FROM mcp_grants",
        "SELECT refresh_hash FROM mcp_grants",
        "SELECT redirect_uris FROM mcp_clients",
        "SELECT 1 FROM mcp_codes",
        "INSERT INTO mcp_clients (name, redirect_uris) VALUES ('x', ARRAY['https://x.example'])",
        "UPDATE mcp_grants SET expires_at = now() + interval '1000 days'",
    ] {
        assert!(affected(&mut linus, sql).await.is_err(), "{sql}");
    }
    let own = format!("DELETE FROM mcp_grants WHERE person_id = '{}'", w.ada);
    assert_eq!(affected(&mut linus, &own).await.unwrap(), 0);
    // Not for a stranger, nor for an address the client never registered.
    for (workspace, uri, made) in [
        (w.workspace, "https://evil.example/cb", false),
        (
            WorkspaceId::from(uuid::Uuid::now_v7()),
            "https://editor.example/cb",
            false,
        ),
        (w.workspace, "https://editor.example/cb", true),
    ] {
        let issued: bool =
            sqlx::query_scalar("SELECT app.issue_mcp_code('linus-browser', $1, $2, $3, $4, $5)")
                .bind([30u8; 32].as_slice())
                .bind(client)
                .bind(workspace.0)
                .bind(uri)
                .bind("E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM")
                .fetch_one(&mut *linus)
                .await
                .unwrap();
        assert_eq!(issued, made, "{uri}");
    }
    // Acting as anyone, the client's own steps find nothing.
    let (registered, redeemed, refreshed, grant): (Option<uuid::Uuid>, i64, i64, i64) =
        sqlx::query_as(
            "SELECT app.register_mcp_client('x', ARRAY['https://x.example']),
                    (SELECT count(*) FROM app.redeem_mcp_code($1, $2, 'https://editor.example/cb', '', NULL, $3, $4)),
                    (SELECT count(*) FROM app.refresh_mcp_grant($5, $2, NULL, $3, $4)),
                    (SELECT count(*) FROM app.mcp_grant($6))",
        )
        .bind([30u8; 32].as_slice())
        .bind(client)
        .bind([31u8; 32].as_slice())
        .bind([32u8; 32].as_slice())
        .bind([22u8; 32].as_slice())
        .bind([21u8; 32].as_slice())
        .fetch_one(&mut *linus)
        .await
        .unwrap();
    assert_eq!((registered, redeemed, refreshed, grant), (None, 0, 0, 0));
    assert_eq!(
        affected(&mut linus, "DELETE FROM mcp_grants")
            .await
            .unwrap(),
        1
    );
    linus.rollback().await.unwrap();

    let mut mallory = acting_as(&pool, Some(w.mallory)).await;
    assert_eq!(count(&mut mallory, "mcp_grants").await, 0);
    assert_eq!(count(&mut mallory, "mcp_clients").await, 0);
    mallory.rollback().await.unwrap();

    // A grant, and a code waiting, end with the membership they were given in.
    sqlx::query(
        "INSERT INTO mcp_codes (code_hash, client_id, workspace_id, person_id, redirect_uri, challenge, expires_at)
         VALUES ($1, $2, $3, $4, 'https://editor.example/cb', 'E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM',
                 now() + interval '5 minutes')",
    )
    .bind([30u8; 32].as_slice())
    .bind(client)
    .bind(w.workspace.0)
    .bind(w.linus.0)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("DELETE FROM workspace_members WHERE person_id = $1")
        .bind(w.linus.0)
        .execute(&pool)
        .await
        .unwrap();
    let left: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM mcp_grants WHERE person_id = $1),
                (SELECT count(*) FROM mcp_codes WHERE person_id = $1)",
    )
    .bind(w.linus.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, (0, 0));
}

#[sqlx::test(migrations = "./migrations")]
async fn the_app_runs_only_the_functions_it_is_granted(pool: PgPool) {
    let closed: Vec<String> = sqlx::query_scalar(
        "SELECT p.proname::text FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
         WHERE n.nspname = 'app' AND NOT has_function_privilege('telmoni_app', p.oid, 'EXECUTE')
         ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        closed,
        [
            "deny_device_approvals",
            "guard_invitation",
            "hold_device_misses",
            "hold_inviter",
            "hold_manager",
            "invalidate_memory_feed",
            "is_member",
            "join_by",
            "live_session",
            "mcp_register_lock",
            "notify_role_change",
            "recipient_lock",
            "revoke_member_grants",
            "write_audit",
        ]
    );
    // And the open ones are exactly those granted, by signature: a function
    // made after the migration's revoke, or an overload, would be open.
    let mut open: Vec<String> = sqlx::query_scalar(
        "SELECT p.oid::regprocedure::text FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
         WHERE n.nspname = 'app' AND has_function_privilege('telmoni_app', p.oid, 'EXECUTE')",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    open.sort();
    let mut granted = [
        "app.accept_invite(bytea)",
        "app.accept_my_invite(uuid)",
        "app.address_lock(text)",
        "app.address_taken(text,text,text)",
        "app.admit_invitation(uuid,uuid,text,text,bytea)",
        "app.agent_form_fresh(uuid)",
        "app.agent_form_lifetime()",
        "app.agent_form_skew()",
        "app.agent_history_window()",
        "app.agent_questions_in_last_day()",
        "app.agent_questions_lock()",
        "app.agent_slots_in_use()",
        "app.answer_device_request(bytea,text,boolean,text)",
        "app.audit(uuid,text,text)",
        "app.billing_lock(uuid)",
        "app.cli_session(bytea)",
        "app.decline_my_invite(uuid)",
        "app.device_request(text)",
        "app.end_cli_session(bytea)",
        "app.end_session(bytea)",
        "app.fail_agent_turn(uuid)",
        "app.forget_expired_sessions()",
        "app.has_members(uuid)",
        "app.hold_machine(bytea)",
        "app.hold_workspace_member(uuid)",
        "app.hours_left(timestamp with time zone)",
        "app.identity_known(text,text)",
        "app.identity_lock(text,text)",
        "app.invite_preview(bytea)",
        "app.issue_mcp_code(bytea,bytea,uuid,uuid,text,text)",
        "app.mcp_client(uuid)",
        "app.mcp_grant(bytea)",
        "app.redeem_mcp_code(bytea,uuid,text,text,uuid,bytea,bytea)",
        "app.refresh_mcp_grant(bytea,uuid,uuid,bytea,bytea)",
        "app.register_mcp_client(text,text[])",
        "app.invited_email(text)",
        "app.is_founding(uuid)",
        "app.managed_workspaces()",
        "app.manages(uuid)",
        "app.members_lock(uuid)",
        "app.my_invites()",
        "app.person_id()",
        "app.person_label(text,text,text)",
        "app.person_lock(uuid)",
        "app.poll_device_sign_in(bytea,bytea,text)",
        "app.prune_agent()",
        "app.publish_memory(uuid,uuid,bigint)",
        "app.role_in(uuid)",
        "app.runs(uuid,uuid)",
        "app.save_login_attempt(text,text,text)",
        "app.session(bytea)",
        "app.session_held(bytea)",
        "app.shares_workspace(uuid)",
        "app.sign_in(uuid,text,text,text,boolean,text)",
        "app.sign_in_retry_after(text,integer)",
        "app.sign_in_salt()",
        "app.start_device_sign_in(bytea,text,text)",
        "app.sync_lock(uuid)",
        "app.take_login_attempt(text)",
        "app.utc(timestamp with time zone)",
        "app.void_device_approvals()",
    ];
    granted.sort_unstable();
    assert_eq!(open, granted);
}

/// The roles a row may hold are `Role`'s, name for name.
#[sqlx::test(migrations = "./migrations")]
async fn the_role_domain_is_the_role_type(pool: PgPool) {
    for role in Role::ALL {
        let ok = sqlx::query("SELECT $1::workspace_role")
            .bind(role.as_str())
            .execute(&pool)
            .await;
        assert!(ok.is_ok(), "{role}");
    }
    assert!(
        sqlx::query("SELECT 'guest'::workspace_role")
            .execute(&pool)
            .await
            .is_err()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_stranger_sees_nothing_and_cannot_write(pool: PgPool) {
    let w = world(&pool).await;
    held_by_lab(&pool, &w).await;
    let mut tx = acting_as(&pool, Some(w.mallory)).await;
    for table in ["workspaces", "workspace_members", "invites", "audit_events"] {
        assert_eq!(count(&mut tx, table).await, 0, "{table}");
    }
    let workspace = w.workspace.0;
    for (what, sql) in [
        (
            "rename it",
            format!("UPDATE workspaces SET name = 'pwned' WHERE id = '{workspace}'"),
        ),
        (
            "delete it",
            format!("DELETE FROM workspaces WHERE id = '{workspace}'"),
        ),
        ("revoke its invitations", "DELETE FROM invites".to_owned()),
    ] {
        assert_eq!(affected(&mut tx, &sql).await.unwrap(), 0, "{what}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_joins_without_being_let_in(pool: PgPool) {
    let w = world(&pool).await;
    let workspace = w.workspace.0;
    let mut tx = acting_as(&pool, Some(w.mallory)).await;
    for role in ["member", "admin", "owner"] {
        assert!(
            affected(&mut tx, &format!("INSERT INTO workspace_members (workspace_id, person_id, role) VALUES ('{workspace}', '{}', '{role}')", w.mallory)).await.is_err(),
            "a stranger must not make themselves {role}"
        );
    }
}

/// A member reads the workspace and who belongs, and changes none of it:
/// not a role or the workspace itself. The log and the open invitations,
/// which hold addresses, are not theirs to read.
#[sqlx::test(migrations = "./migrations")]
async fn a_member_reads_the_workspace_and_changes_none_of_it(pool: PgPool) {
    let w = world(&pool).await;
    held_by_lab(&pool, &w).await;
    let mut tx = acting_as(&pool, Some(w.linus)).await;
    for (table, rows) in [("workspaces", 1), ("workspace_members", 3)] {
        assert_eq!(count(&mut tx, table).await, rows, "{table}");
    }
    for table in ["audit_events", "invites"] {
        assert_eq!(count(&mut tx, table).await, 0, "but not {table}");
    }
    for (what, sql) in [
        (
            "rename the workspace",
            "UPDATE workspaces SET name = 'renamed'".to_owned(),
        ),
        (
            "promote themselves",
            format!(
                "UPDATE workspace_members SET role = 'admin' WHERE person_id = '{}'",
                w.linus
            ),
        ),
        ("revoke an invitation", "DELETE FROM invites".to_owned()),
        ("delete the workspace", "DELETE FROM workspaces".to_owned()),
    ] {
        assert_eq!(affected(&mut tx, &sql).await.unwrap(), 0, "{what}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_admin_cannot_touch_the_owner_or_crown_anyone(pool: PgPool) {
    let w = world(&pool).await;
    let mut tx = acting_as(&pool, Some(w.grace)).await;
    assert_eq!(
        affected(
            &mut tx,
            &format!(
                "DELETE FROM workspace_members WHERE person_id = '{}'",
                w.ada
            )
        )
        .await
        .unwrap(),
        0
    );
    assert_eq!(
        affected(
            &mut tx,
            &format!(
                "UPDATE workspace_members SET role = 'member' WHERE person_id = '{}'",
                w.ada
            )
        )
        .await
        .unwrap(),
        0
    );
    assert!(
        affected(
            &mut tx,
            &format!(
                "UPDATE workspace_members SET role = 'owner' WHERE person_id = '{}'",
                w.linus
            )
        )
        .await
        .is_err()
    );
    assert_eq!(
        affected(&mut tx, "DELETE FROM workspaces").await.unwrap(),
        0,
        "deleting it is its owner's alone"
    );
    // What an admin may do: rename, and manage members other than the owner.
    assert_eq!(
        affected(&mut tx, "UPDATE workspaces SET name = 'Lab 2'")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        affected(
            &mut tx,
            &format!(
                "UPDATE workspace_members SET role = 'admin' WHERE person_id = '{}'",
                w.linus
            )
        )
        .await
        .unwrap(),
        1
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn the_owner_cannot_leave(pool: PgPool) {
    let w = world(&pool).await;
    let mut tx = acting_as(&pool, Some(w.ada)).await;
    assert_eq!(
        affected(
            &mut tx,
            &format!(
                "DELETE FROM workspace_members WHERE person_id = '{}'",
                w.ada
            )
        )
        .await
        .unwrap(),
        0
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn the_app_role_cannot_switch_security_off(pool: PgPool) {
    let w = world(&pool).await;
    let mut tx = acting_as(&pool, Some(w.ada)).await;
    let bypass: bool =
        sqlx::query_scalar("SELECT rolbypassrls FROM pg_roles WHERE rolname = current_user")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert!(!bypass);
    assert!(
        affected(&mut tx, "ALTER TABLE workspaces DISABLE ROW LEVEL SECURITY")
            .await
            .is_err()
    );
}

/// Sign-in state and the shared documentation index have row security on, with no policy or grant to open them.
#[sqlx::test(migrations = "./migrations")]
async fn internal_tables_have_row_security_on(pool: PgPool) {
    let mut tx = acting_as(&pool, None).await;
    let missing: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM unnest(ARRAY['sign_in_salt', 'sign_in_windows',
                                       'agent_passages', 'login_attempts', 'device_authorizations',
                                       'device_code_misses', 'mcp_clients', 'mcp_codes',
                                       'mcp_grants']) AS name
         WHERE NOT row_security_active(name::regclass) ORDER BY name",
    )
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    assert!(missing.is_empty(), "missing row security: {missing:?}");
}

/// Membership lookups use the membership rows visible to their caller.
#[sqlx::test(migrations = "./migrations")]
async fn membership_predicates_preserve_caller_visibility(pool: PgPool) {
    let raised: Vec<String> = sqlx::query_scalar(
        "SELECT proname::text FROM pg_proc WHERE pronamespace = 'app'::regnamespace
         AND proname IN ('is_member','runs','has_members') AND prosecdef ORDER BY proname",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        raised.is_empty(),
        "membership predicates run as table owner: {raised:?}"
    );
}

/// Assistant writes cannot retarget history, replace indexed text or backdate admissions.
#[sqlx::test(migrations = "./migrations")]
async fn assistant_writes_are_granted_by_column(pool: PgPool) {
    let extra: Vec<String> = sqlx::query_scalar(
        "SELECT t || '.' || a FROM (VALUES
         ('agent_conversations','workspace_id','UPDATE'), ('agent_turns','conversation_id','UPDATE'),
         ('agent_usage','asked_at','INSERT'), ('agent_usage','asked_at','UPDATE'),
         ('agent_usage','person_id','UPDATE'), ('agent_usage','request_id','UPDATE'),
         ('agent_slots','deadline','UPDATE'), ('agent_slots','person_id','UPDATE'),
         ('agent_passages','body','UPDATE')) v(t,a,p)
         WHERE has_column_privilege('telmoni_app', t, a, p) ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(extra.is_empty(), "unexpected column grants: {extra:?}");
}

/// Opening an anonymous transaction clears any identity inherited from the connection.
#[sqlx::test(migrations = "./migrations")]
async fn anonymous_scope_initializes_its_identity(pool: PgPool) {
    let person = PersonId::generate();
    let shared = sqlx::postgres::PgPoolOptions::new()
        .after_connect(move |db, _| {
            Box::pin(async move {
                sqlx::query("SELECT set_config('app.person_id', $1, false)")
                    .bind(person.0.to_string())
                    .execute(db)
                    .await?;
                Ok(())
            })
        })
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    let mut tx = acting_as(&shared, None).await;
    let actor: Option<uuid::Uuid> = sqlx::query_scalar("SELECT app.person_id()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert!(
        actor.is_none(),
        "anonymous scope inherited a connection identity"
    );
}

/// A workspace goes with its founder's account, or when its owner deletes
/// it: never the one made with their account, whoever asks.
#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_ends_with_its_founder_or_by_its_owner(pool: PgPool) {
    let cascade: String = sqlx::query_scalar(
        "SELECT confdeltype::text FROM pg_constraint
         WHERE conrelid = 'workspaces'::regclass AND confrelid = 'persons'::regclass",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(cascade, "c");
    let w = world(&pool).await;
    let a = auth(&pool);
    a.initialize_person(w.ada).await.unwrap();
    for (who, deleted) in [(w.grace, 0), (w.linus, 0), (w.mallory, 0), (w.ada, 1)] {
        let mut tx = acting_as(&pool, Some(who)).await;
        assert_eq!(
            affected(&mut tx, "DELETE FROM workspaces").await.unwrap(),
            deleted,
            "Lab goes for its owner alone, and her default not at all"
        );
    }
    // A second default is refused, whoever would make it.
    let second = sqlx::query(
        "INSERT INTO workspaces (id, name, created_by, is_default)
         VALUES (gen_random_uuid(), 'Second', $1, true)",
    )
    .bind(w.ada.0)
    .execute(&pool)
    .await
    .unwrap_err();
    assert_eq!(
        second.as_database_error().and_then(|e| e.constraint()),
        Some("workspaces_one_default"),
        "one default a person"
    );
}

/// Recording a management event requires its authority before the log is touched.
#[sqlx::test(migrations = "./migrations")]
async fn audit_checks_the_class_of_action_before_recording(pool: PgPool) {
    let w = world(&pool).await;
    // The sentinel distinguishes a refusal at admission from a write reaching the log.
    sqlx::query("ALTER TABLE audit_events ADD CONSTRAINT test_sentinel CHECK (false) NOT VALID")
        .execute(&pool)
        .await
        .unwrap();
    let mut observed = Vec::new();
    for action in ["member.invited", "workspace.renamed", "workspace.created"] {
        let mut tx = acting_as(&pool, Some(w.linus)).await;
        let error = sqlx::query("SELECT app.audit($1, $2, '')")
            .bind(w.workspace.0)
            .bind(action)
            .execute(&mut *tx)
            .await
            .unwrap_err();
        observed.push(
            error
                .as_database_error()
                .unwrap()
                .code()
                .unwrap()
                .into_owned(),
        );
    }
    assert_eq!(observed, ["42501", "42501", "42501"]);
}

/// An invitation can only be issued by the operation that charges its allowance.
#[sqlx::test(migrations = "./migrations")]
async fn invitations_require_admission(pool: PgPool) {
    let direct: bool =
        sqlx::query_scalar("SELECT has_any_column_privilege('telmoni_app','invites','INSERT')")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!direct, "direct insertion skips invitation admission");
}

// ── what machines share: memories and evaluations ───────────────────────────

/// A memory is its author's alone: their other machines read it, and no other
/// member, the owner included, reads or changes it, even by raw SQL; whoever
/// runs the workspace reads a proposal for the team, to review it, and no
/// agent of theirs is given it. An outsider is not told the workspace is there.
#[sqlx::test(migrations = "./migrations")]
async fn a_memory_is_its_authors_alone(pool: PgPool) {
    let w = world(&pool).await;
    let a = auth(&pool);
    let id = MemoryId::generate();
    let mut proposal = remembered(
        MemoryId::generate(),
        0,
        "Migrations edit the creating file.",
    );
    proposal.audience = Audience::Team;
    proposal.memory.state = State::Proposed;
    for change in [remembered(id, 0, "Use pnpm."), proposal] {
        a.write_memory(w.linus, w.workspace, &change, Stale::Keep)
            .await
            .unwrap();
    }
    // His other machine reads both.
    let read = a.memories_since(w.linus, w.workspace, 0).await.unwrap();
    assert_eq!(read.items.len(), 2);
    for peer in [w.grace, w.ada] {
        let read = a.memories_since(peer, w.workspace, 0).await.unwrap();
        assert!(read.items.is_empty(), "{peer}");
        assert_eq!(read.cursor, 0);
        let mut tx = acting_as(&pool, Some(peer)).await;
        for (table, personal) in [
            ("memories", format!("memories WHERE id = '{id}'")),
            (
                "memory_versions",
                format!("memory_versions WHERE memory_id = '{id}'"),
            ),
        ] {
            assert_eq!(count(&mut tx, table).await, 1, "{table}: the proposal");
            assert_eq!(count(&mut tx, &personal).await, 0, "{table}");
        }
        for (what, sql) in [
            (
                "move it on",
                format!("UPDATE memories SET version = 9 WHERE id = '{id}'"),
            ),
            (
                "take it",
                format!("UPDATE memories SET seq = 0 WHERE id = '{id}'"),
            ),
        ] {
            assert_eq!(affected(&mut tx, &sql).await.unwrap(), 0, "{what}");
        }
        let written = affected(
            &mut tx,
            &format!(
                "INSERT INTO memory_versions (workspace_id, memory_id, version, base, request_id,
                     fact, kind, scope, repository, paths, clients, models, state, source)
                 VALUES ('{}', '{id}', 2, 1, gen_random_uuid(), 'Use npm.', 'preference',
                     'project', 'acme/api', '{{}}', '{{}}', '{{}}', 'active', 'developer')",
                w.workspace
            ),
        )
        .await;
        assert!(written.is_err(), "{written:?}");
        // Its id is taken, and nothing of it is said.
        let taken = a
            .write_memory(
                peer,
                w.workspace,
                &remembered(id, 0, "Mine now."),
                Stale::Keep,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&taken, Error::Conflict(m) if !m.contains("pnpm")),
            "{taken:?}"
        );
    }
    assert_eq!(
        a.memories_since(w.mallory, w.workspace, 0)
            .await
            .unwrap_err(),
        Error::NotFound
    );
    let mut tx = acting_as(&pool, Some(w.mallory)).await;
    for table in ["memories", "memory_versions"] {
        assert_eq!(count(&mut tx, table).await, 0, "{table}");
    }
    let versions: i64 = sqlx::query_scalar("SELECT count(*) FROM memory_versions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(versions, 2, "no one else's write was kept");
}

/// Nothing reaches the team unreviewed, even by raw SQL: no member publishes
/// a proposal or sets what the team is given, and only whoever runs the
/// workspace records a review. Once accepted, another member reads the
/// accepted version alone, never the proposal's words; an outsider, nothing.
#[sqlx::test(migrations = "./migrations")]
async fn nothing_reaches_the_team_unreviewed(pool: PgPool) {
    let w = world(&pool).await;
    let a = auth(&pool);
    let tim = person(&pool, "tim").await;
    join(&pool, w.workspace, tim, Role::Member).await;
    let (ws, id) = (w.workspace, MemoryId::generate());
    let mut proposal = remembered(id, 0, "Migrations edit the creating file.");
    proposal.audience = Audience::Team;
    proposal.memory.state = State::Proposed;
    a.write_memory(w.linus, ws, &proposal, Stale::Keep)
        .await
        .unwrap();
    for who in [w.linus, w.grace, w.ada, tim] {
        let mut tx = acting_as(&pool, Some(who)).await;
        let published: bool = sqlx::query_scalar("SELECT app.publish_memory($1, $2, 1)")
            .bind(ws.0)
            .bind(id.0)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert!(!published, "{who}");
        let set = affected(
            &mut tx,
            &format!("UPDATE team_memories SET accepted = 1, seq = 1 WHERE memory_id = '{id}'"),
        )
        .await;
        assert!(set.is_err(), "{who}: {set:?}");
    }
    for who in [w.linus, tim] {
        let mut tx = acting_as(&pool, Some(who)).await;
        let reviewed = affected(
            &mut tx,
            &format!(
                "INSERT INTO memory_reviews (workspace_id, memory_id, version, request_id,
                     outcome, accepted, reviewer_id, reviewer_label)
                 VALUES ('{ws}', '{id}', 1, gen_random_uuid(), 'accepted', 2, '{who}', 'x')"
            ),
        )
        .await;
        assert!(reviewed.is_err(), "{who}: {reviewed:?}");
    }
    let mut tx = acting_as(&pool, Some(tim)).await;
    for table in [
        "memories",
        "team_memories",
        "memory_versions",
        "memory_reviews",
    ] {
        assert_eq!(count(&mut tx, table).await, 0, "{table} before review");
    }
    drop(tx);
    a.review_memory(
        w.grace,
        ws,
        id,
        (1, RequestId::generate()),
        Verdict::Edit {
            fact: "Migrations edit the file that created the table.".into(),
            reason: None,
        },
    )
    .await
    .unwrap();
    let mut tx = acting_as(&pool, Some(tim)).await;
    assert_eq!(count(&mut tx, "memories").await, 0);
    for table in ["team_memories", "memory_versions", "memory_reviews"] {
        assert_eq!(count(&mut tx, table).await, 1, "{table} once accepted");
    }
    let proposed = count(
        &mut tx,
        "memory_versions WHERE fact = 'Migrations edit the creating file.'",
    )
    .await;
    assert_eq!(
        proposed, 0,
        "the proposal's words stay with its author and reviewers"
    );
    let mut tx = acting_as(&pool, Some(w.mallory)).await;
    for table in [
        "memories",
        "team_memories",
        "memory_versions",
        "memory_reviews",
    ] {
        assert_eq!(count(&mut tx, table).await, 0, "{table} for an outsider");
    }
}

/// What waits for review, and what was declined, is read by its proposer and
/// whoever runs the workspace alone, even by raw SQL: another member reads no
/// row of either, and of new words that wait for an accepted memory only the
/// version accepted; an outsider reads nothing. Nobody else records an
/// outcome for what waits.
#[sqlx::test(migrations = "./migrations")]
async fn a_proposal_and_its_decline_are_read_by_proposer_and_reviewers_alone(pool: PgPool) {
    let w = world(&pool).await;
    let a = auth(&pool);
    let tim = person(&pool, "tim").await;
    join(&pool, w.workspace, tim, Role::Member).await;
    let ws = w.workspace;
    let [declined, replaced] = [(); 2].map(|()| MemoryId::generate());
    let proposal = |id, base, fact: &str| {
        let mut change = remembered(id, base, fact);
        change.audience = Audience::Team;
        change.memory.state = State::Proposed;
        change
    };
    for (id, fact) in [(declined, "Use npm."), (replaced, "Use pnpm.")] {
        a.write_memory(w.linus, ws, &proposal(id, 0, fact), Stale::Keep)
            .await
            .unwrap();
    }
    let sent = || (1, RequestId::generate());
    a.review_memory(w.grace, ws, declined, sent(), Verdict::Decline)
        .await
        .unwrap();
    a.review_memory(w.ada, ws, replaced, sent(), Verdict::Accept)
        .await
        .unwrap();
    a.write_memory(
        w.linus,
        ws,
        &proposal(replaced, 2, "Use pnpm 9."),
        Stale::Keep,
    )
    .await
    .unwrap();

    // A team memory whose newest version is proposed and not reviewed.
    let waiting = "memories m
        JOIN memory_versions v ON v.workspace_id = m.workspace_id AND v.memory_id = m.id
         AND v.version = m.version
        WHERE m.audience = 'team' AND v.state = 'proposed' AND NOT EXISTS (
            SELECT 1 FROM memory_reviews r
            WHERE r.workspace_id = m.workspace_id AND r.memory_id = m.id
              AND r.version = m.version)";
    for (who, read) in [
        (w.linus, [2, 4, 2, 1, 1]),
        (w.grace, [2, 4, 2, 1, 1]),
        (w.ada, [2, 4, 2, 1, 1]),
        (tim, [0, 1, 1, 0, 0]),
        (w.mallory, [0, 0, 0, 0, 0]),
    ] {
        let mut tx = acting_as(&pool, Some(who)).await;
        let mut counted = [0; 5];
        for (n, rows) in [
            "memories",
            "memory_versions",
            "memory_reviews",
            "memory_reviews WHERE outcome = 'declined'",
            waiting,
        ]
        .into_iter()
        .enumerate()
        {
            counted[n] = count(&mut tx, rows).await;
        }
        assert_eq!(counted, read, "{who}");
    }
    let mut tx = acting_as(&pool, Some(tim)).await;
    let unapproved = count(&mut tx, "memory_versions WHERE state <> 'active'").await;
    assert_eq!(unapproved, 0, "a teammate reads the accepted version alone");
    drop(tx);
    for who in [w.linus, tim, w.mallory] {
        let mut tx = acting_as(&pool, Some(who)).await;
        let reviewed = affected(
            &mut tx,
            &format!(
                "INSERT INTO memory_reviews (workspace_id, memory_id, version, request_id,
                     outcome, reviewer_id, reviewer_label)
                 VALUES ('{ws}', '{replaced}', 3, gen_random_uuid(), 'declined', '{who}', 'x')"
            ),
        )
        .await;
        assert!(reviewed.is_err(), "{who}: {reviewed:?}");
    }
}

/// A machine that last read before a memory was retired learns of it on its
/// next read; then it is up to date.
#[sqlx::test(migrations = "./migrations")]
async fn a_retirement_reaches_a_machine_that_read_before_it(pool: PgPool) {
    let w = world(&pool).await;
    let a = auth(&pool);
    let id = MemoryId::generate();
    a.write_memory(
        w.linus,
        w.workspace,
        &remembered(id, 0, "Use pnpm."),
        Stale::Keep,
    )
    .await
    .unwrap();
    let before = a.memories_since(w.linus, w.workspace, 0).await.unwrap();
    assert_eq!(before.items[0].head.memory.state, State::Active);
    let mut retirement = remembered(id, 1, "Use pnpm.");
    retirement.memory.state = State::Retired;
    a.write_memory(w.linus, w.workspace, &retirement, Stale::Keep)
        .await
        .unwrap();
    let after = a
        .memories_since(w.linus, w.workspace, before.cursor)
        .await
        .unwrap();
    assert_eq!(after.items.len(), 1);
    assert_eq!(after.items[0].head.memory.state, State::Retired);
    assert_eq!(after.items[0].head.version, 2);
    assert!(after.cursor > before.cursor);
    let then = a
        .memories_since(w.linus, w.workspace, after.cursor)
        .await
        .unwrap();
    assert!(then.items.is_empty());
    assert_eq!((then.cursor, then.more), (after.cursor, false));
}

/// Every member reads the workspace's evaluation records, and only their
/// sender's machine adds one; nobody changes one once sent, and an
/// outsider reads none.
#[sqlx::test(migrations = "./migrations")]
async fn an_evaluation_is_every_members_to_read_and_its_senders_to_send(pool: PgPool) {
    let w = world(&pool).await;
    let a = auth(&pool);
    let record = evaluated();
    a.record_evaluation(w.linus, w.workspace, &record)
        .await
        .unwrap();
    for member in [w.ada, w.grace, w.linus] {
        let read = a.evaluations_since(member, w.workspace, 0).await.unwrap();
        assert_eq!(read.items.len(), 1, "{member}");
        assert_eq!(read.items[0].evaluation, record);
    }
    assert_eq!(
        a.evaluations_since(w.mallory, w.workspace, 0)
            .await
            .unwrap_err(),
        Error::NotFound
    );
    let mut tx = acting_as(&pool, Some(w.mallory)).await;
    for table in ["evaluations", "evaluation_runs"] {
        assert_eq!(count(&mut tx, table).await, 0, "{table}");
    }
    let mut tx = acting_as(&pool, Some(w.grace)).await;
    let (workspace, evaluation) = (w.workspace, record.id);
    for (what, sql) in [
        (
            "send one as another",
            format!(
                "INSERT INTO evaluations (workspace_id, id, sent_by, label, kind, repository,
                     new_release, blind, seq)
                 VALUES ('{workspace}', gen_random_uuid(), '{}', 'x', 'x', 'x', false, false, 1)",
                w.linus
            ),
        ),
        (
            "add a run to another's",
            format!(
                "INSERT INTO evaluation_runs (workspace_id, evaluation_id, position, client, ended,
                     kept)
                 VALUES ('{workspace}', '{evaluation}', 5, 'x', 'finished', false)"
            ),
        ),
        (
            "relabel one",
            format!("UPDATE evaluations SET label = 'x' WHERE id = '{evaluation}'"),
        ),
        (
            "unkeep a run",
            format!("UPDATE evaluation_runs SET kept = false WHERE evaluation_id = '{evaluation}'"),
        ),
        (
            "remove one",
            format!("DELETE FROM evaluations WHERE id = '{evaluation}'"),
        ),
    ] {
        assert!(affected(&mut tx, &sql).await.is_err(), "{what}");
    }
    // Its sender neither, once it is sent: a run goes in with its record.
    let mut tx = acting_as(&pool, Some(w.linus)).await;
    let late = format!(
        "INSERT INTO evaluation_runs (workspace_id, evaluation_id, position, client, ended, kept)
         VALUES ('{workspace}', '{evaluation}', 19, 'x', 'finished', false)"
    );
    let refused = affected(&mut tx, &late).await.unwrap_err();
    assert_eq!(
        refused
            .as_database_error()
            .and_then(|e| e.code())
            .as_deref(),
        Some("42501"),
        "a run added to one's own record after it was sent"
    );
}

/// A member's write holds their membership: a removal waits for it to
/// commit, so nothing is written by someone no longer there.
#[sqlx::test(migrations = "./migrations")]
async fn a_removal_waits_for_the_members_write(pool: PgPool) {
    let w = world(&pool).await;
    let mut writing = acting_as(&pool, Some(w.linus)).await;
    let held: bool = sqlx::query_scalar("SELECT app.hold_workspace_member($1)")
        .bind(w.workspace.0)
        .fetch_one(&mut *writing)
        .await
        .unwrap();
    assert!(held);
    let a = auth(&pool);
    let removing = tokio::spawn({
        let (ada, workspace, linus) = (w.ada, w.workspace, w.linus);
        async move { a.remove_member(ada, workspace, linus).await }
    });
    blocked_on_lock(&pool, &mut writing).await;
    writing.commit().await.unwrap();
    removing.await.unwrap().unwrap();
}

/// What machines share is under row security, and the app changes a memory
/// only by moving it to its next version: no version is changed, and nothing
/// is removed but with its author's membership or its workspace.
#[sqlx::test(migrations = "./migrations")]
async fn what_machines_share_is_kept_as_written(pool: PgPool) {
    let mut tx = acting_as(&pool, None).await;
    let open: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM unnest(ARRAY['memories', 'memory_versions', 'memory_reviews', 'team_memories', 'evaluations',
                                       'evaluation_runs']) AS name
         WHERE NOT row_security_active(name::regclass) ORDER BY name",
    )
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    assert!(open.is_empty(), "missing row security: {open:?}");
    let granted: Vec<String> = sqlx::query_scalar(
        "SELECT t || ' ' || p FROM (VALUES
             ('team_memories','UPDATE'), ('team_memories','DELETE'), ('team_memories','INSERT'),
             ('memory_reviews','UPDATE'), ('memory_reviews','DELETE'),
             ('memories', 'DELETE'), ('memory_versions', 'UPDATE'), ('memory_versions', 'DELETE'),
             ('evaluations', 'UPDATE'), ('evaluations', 'DELETE'), ('evaluation_runs', 'UPDATE'),
             ('evaluation_runs', 'DELETE')) v(t, p)
         WHERE CASE p WHEN 'UPDATE' THEN has_any_column_privilege('telmoni_app', t, p)
                      ELSE has_table_privilege('telmoni_app', t, p) END
         UNION ALL
         SELECT 'memories.' || a FROM unnest(ARRAY['workspace_id', 'id', 'author_id', 'audience']) a
         WHERE has_column_privilege('telmoni_app', 'memories', a, 'UPDATE')
         ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(granted.is_empty(), "unexpected grants: {granted:?}");
}
