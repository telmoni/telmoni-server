//! Who you are and what you belong to: the sign-in flow, sessions, workspaces
//! and their members.

pub mod seam;
pub mod service;
pub mod session;
mod store;

pub use seam::{Billing, BillingStatus, Entitlements, Limits, NoLimits, Plan, SyncingMachine};
pub use service::{Auth, audit, scoped_on};
pub use store::{database_error, gone, hold_workspace, login_is_bound, schema_is_current};

#[cfg(feature = "test-support")]
pub mod test_support {
    use std::time::Duration;

    use telmoni_types::{PersonId, Role, WorkspaceId};

    /// The service over `pool` with nothing a deployment adds: no sign-in
    /// provider and no limits.
    pub fn auth(pool: &sqlx::PgPool) -> crate::Auth {
        crate::Auth::new(pool.clone(), None, std::sync::Arc::new(crate::NoLimits))
    }

    /// A list's limit that cuts nothing.
    pub const ALL: i64 = i64::MAX;

    /// The open invitations of `workspace`, as `viewer` lists them.
    pub async fn open_invites(
        auth: &crate::Auth,
        viewer: PersonId,
        workspace: WorkspaceId,
    ) -> Vec<telmoni_types::dto::InviteSummary> {
        auth.members(viewer, workspace, "", ALL)
            .await
            .expect("the members page")
            .invites
    }

    /// How many `action` events `workspace`'s audit log holds, read past the
    /// policies.
    pub async fn logged(pool: &sqlx::PgPool, workspace: WorkspaceId, action: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM audit_events WHERE workspace_id = $1 AND action = $2",
        )
        .bind(workspace.0)
        .bind(action)
        .fetch_one(pool)
        .await
        .expect("an audit count")
    }

    /// What a write to `workspace`'s memories leaves behind, counted past the
    /// policies: versions, what the team is given, reviews and audit events,
    /// then the last place taken in its authors' feed and in the team's. A
    /// refused write changes none of them.
    pub async fn memory_tally(pool: &sqlx::PgPool, workspace: WorkspaceId) -> [i64; 6] {
        let (versions, given, reviews, events, place, given_place) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM memory_versions WHERE workspace_id = $1),
                    (SELECT count(*) FROM team_memories WHERE workspace_id = $1),
                    (SELECT count(*) FROM memory_reviews WHERE workspace_id = $1),
                    (SELECT count(*) FROM audit_events WHERE workspace_id = $1),
                    (SELECT coalesce(max(seq), 0) FROM memories WHERE workspace_id = $1),
                    (SELECT coalesce(max(seq), 0) FROM team_memories WHERE workspace_id = $1)",
        )
        .bind(workspace.0)
        .fetch_one(pool)
        .await
        .expect("a memory tally");
        [versions, given, reviews, events, place, given_place]
    }

    /// What `create_invite_once` made: `None` for a replayed form, which it
    /// refuses as a conflict. Any other refusal fails the test.
    pub fn made(
        sent: Result<crate::service::NewInvite, telmoni_types::Error>,
    ) -> Option<crate::service::NewInvite> {
        match sent {
            Ok(invite) => Some(invite),
            Err(telmoni_types::Error::Conflict(_)) => None,
            Err(other) => panic!("an invitation refused otherwise: {other:?}"),
        }
    }

    /// Someone named `label`, signed in with the verified address
    /// `label@example.com` that founding and invitations need.
    pub async fn person(pool: &sqlx::PgPool, label: &str) -> PersonId {
        let id = PersonId::generate();
        sqlx::query("INSERT INTO persons (id, issuer, subject, name, email, email_verified) VALUES ($1, 'test', $2, $2, $2 || '@example.com', true)")
            .bind(id.0).bind(label).execute(pool).await.expect("a test person");
        id
    }

    /// A live session of `person`'s for an hour, kept by its token's `hash`.
    pub async fn session(pool: &sqlx::PgPool, hash: &[u8], person: PersonId) {
        sqlx::query("INSERT INTO sessions (token_hash, person_id, expires_at) VALUES ($1, $2, now() + interval '1 hour')")
            .bind(hash).bind(person.0).execute(pool).await.expect("a test session");
    }

    /// Ada owns "Lab"; Grace joins as admin and Linus as member, by invitation.
    pub async fn lab(
        pool: &sqlx::PgPool,
    ) -> (crate::Auth, WorkspaceId, PersonId, PersonId, PersonId) {
        let a = auth(pool);
        let (ada, grace, linus) = (
            person(pool, "ada").await,
            person(pool, "grace").await,
            person(pool, "linus").await,
        );
        let workspace = a.create_workspace(ada, "Lab").await.unwrap();
        for (who, role) in [(grace, Role::Admin), (linus, Role::Member)] {
            let invitation = a
                .create_invite(ada, workspace.id, role, None)
                .await
                .unwrap();
            a.accept_invite(who, &invitation).await.unwrap();
        }
        (a, workspace.id, ada, grace, linus)
    }

    /// `person` in `workspace` as `role`, let in past the policies.
    pub async fn join(pool: &sqlx::PgPool, workspace: WorkspaceId, person: PersonId, role: Role) {
        let mut db = pool.acquire().await.expect("a test connection");
        crate::store::add_member(&mut db, workspace, person, role)
            .await
            .expect("a test membership");
    }

    /// What deleting `person`'s account takes them typing: each workspace
    /// they own, by its phrase.
    pub async fn deletion_phrases(
        auth: &crate::Auth,
        person: PersonId,
    ) -> std::collections::HashMap<WorkspaceId, String> {
        auth.owned_workspaces(person)
            .await
            .expect("the owned workspaces")
            .into_iter()
            .map(|workspace| {
                (
                    workspace.id,
                    crate::service::deletion_phrase(&workspace.name),
                )
            })
            .collect()
    }

    /// A personal memory of `fact` in `acme/api`, as a machine sends its
    /// change from `base`, under a change id of its own.
    pub fn remembered(
        id: telmoni_types::MemoryId,
        base: i64,
        fact: &str,
    ) -> telmoni_types::memory::Change {
        use telmoni_types::memory::{Audience, Change, Kind, Memory, Scope, Source, State};
        Change {
            id,
            change: telmoni_types::RequestId::generate(),
            base,
            audience: Audience::Personal,
            memory: Memory {
                fact: fact.into(),
                reason: None,
                kind: Kind::Preference,
                scope: Scope::Project {
                    repository: "acme/api".into(),
                },
                clients: Vec::new(),
                models: Vec::new(),
                state: State::Active,
                source: Source::Developer,
            },
        }
    }

    /// A bug fix two agents ran, the first one's run kept: the second's
    /// lines added and its tokens were not measured, and it removed none.
    pub fn evaluated() -> telmoni_types::evaluation::Evaluation {
        use telmoni_types::evaluation::{Ended, Evaluation, Run, Tests};
        let run = |client: &str, model: &str, kept: bool| Run {
            client: client.into(),
            client_version: Some("2.1.0".into()),
            model: Some(model.into()),
            mode: Some("default".into()),
            effort: None,
            ended: Ended::Finished,
            tests: Some(if kept { Tests::Passed } else { Tests::Failed }),
            files: Some(2),
            added: kept.then_some(14),
            removed: Some(if kept { 3 } else { 0 }),
            seconds: Some(312),
            tokens: kept.then_some(51_234),
            requests: Some(1),
            score: None,
            kept,
        };
        Evaluation {
            id: telmoni_types::EvaluationId::generate(),
            label: "Fix the flaky sign-in test".into(),
            kind: "bug fix".into(),
            repository: "acme/api".into(),
            baseline: Some(Tests::Failed),
            set: None,
            new_release: false,
            blind: true,
            judge: None,
            runs: vec![run("claude", "opus", true), run("codex", "gpt-5", false)],
        }
    }

    /// Limits that leave the audit log out of the plan.
    pub struct NoAuditLog;

    #[async_trait::async_trait]
    impl crate::Entitlements for NoAuditLog {
        async fn audit_log_not_included(
            &self,
            _workspace: WorkspaceId,
        ) -> Result<Option<String>, telmoni_types::Error> {
            Ok(Some("Not on this plan.".into()))
        }
    }

    /// The lock on what `person` founds and sends, held until `db`'s
    /// transaction ends.
    pub async fn lock_person(db: &mut sqlx::PgConnection, person: PersonId) {
        crate::store::lock_person(db, person)
            .await
            .expect("the person's test lock");
    }

    /// `pool`'s database, each connection defaulting to REPEATABLE READ; room
    /// for the concurrent callers a race test starts.
    pub fn repeatable_pool(pool: &sqlx::PgPool) -> sqlx::PgPool {
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(8)
            .after_connect(|conn, _| {
                Box::pin(async move {
                    sqlx::query("SET default_transaction_isolation = 'repeatable read'")
                        .execute(conn)
                        .await?;
                    Ok(())
                })
            })
            .connect_lazy_with((*pool.connect_options()).clone())
    }

    /// Wait for a transaction blocked by the test's own connection.
    pub async fn blocked_on_lock(pool: &sqlx::PgPool, holder: &mut sqlx::PgConnection) {
        blocked_waiters(pool, holder, 1).await;
    }

    /// All competing calls must have reached the barrier before its holder releases them.
    pub async fn blocked_waiters(pool: &sqlx::PgPool, holder: &mut sqlx::PgConnection, count: i64) {
        let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(holder)
            .await
            .expect("the lock holder's pid");
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let waiting: bool = sqlx::query_scalar(
                    "WITH RECURSIVE blocked(pid) AS (
                        SELECT $1::int UNION
                        SELECT a.pid FROM pg_stat_activity a JOIN blocked b
                          ON b.pid = ANY(pg_blocking_pids(a.pid))
                        WHERE a.datname = current_database() AND a.wait_event_type = 'Lock'
                     )
                     SELECT count(*) - 1 >= $2 FROM blocked",
                )
                .bind(blocker)
                .bind(count)
                .fetch_one(pool)
                .await
                .expect("pg_stat_activity");
                if waiting {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the expected callers did not reach the held lock");
    }
}

/// This crate's tables (`migrations/`), embedded at compile time.
fn migrator() -> sqlx::migrate::Migrator {
    sqlx::migrate!("./migrations")
}

/// Apply this crate's tables as their owner. Safe to repeat: sqlx records
/// what ran and takes a lock, so two runs together queue.
pub async fn migrate<'a>(
    owner: impl sqlx::Acquire<'a, Database = sqlx::Postgres>,
) -> Result<(), sqlx::migrate::MigrateError> {
    migrator().run(owner).await
}
