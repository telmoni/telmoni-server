//! The audit log, accounts, invitations sent to an address, usage and
//! limits, through the service, against the database's row-level security.

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use sqlx::PgPool;
use telmoni_auth::service::{MemoryEdit, Stale};
use telmoni_auth::test_support::{
    ALL, NoAuditLog, auth, blocked_on_lock, evaluated, lab, lock_person, open_invites, person,
    remembered,
};
use telmoni_auth::{Auth, NoLimits};
use telmoni_types::{
    AuditAction, Error, MemoryId, PersonId, RequestId, Role, TokenHash, WorkspaceId,
    dto::{AuditEvent, AuditLog, SessionHolder},
};
use uuid::Uuid;

async fn actions(a: &Auth, viewer: PersonId, workspace: WorkspaceId) -> Vec<String> {
    events(a, viewer, workspace, 100)
        .await
        .into_iter()
        .rev()
        .map(|e| e.action.as_str().to_owned())
        .collect()
}

/// The audit log's events, on a build that includes reading them.
async fn events(a: &Auth, viewer: PersonId, workspace: WorkspaceId, limit: i64) -> Vec<AuditEvent> {
    let (_, log) = a.audit_log(viewer, workspace, Some(limit)).await.unwrap();
    log.events().expect("no limits: the log is readable")
}

/// Every write refused, as a deployment may restrict a workspace.
struct ReadOnly;

#[async_trait::async_trait]
impl telmoni_auth::Entitlements for ReadOnly {
    async fn write_restriction(
        &self,
        _: &mut sqlx::PgConnection,
        _: telmoni_types::WorkspaceId,
    ) -> Result<Option<String>, Error> {
        Ok(Some("Writes are restricted.".into()))
    }
}

// ── members ─────────────────────────────────────────────────────────────────

/// An invitation in flight as its maker `grace` holds it: admitted, with her
/// role held, and not yet recorded.
async fn inviting(
    a: &Auth,
    grace: PersonId,
    lab: WorkspaceId,
) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut writing = a.scoped(Some(grace)).await.unwrap();
    sqlx::query("SELECT app.admit_invitation($1, $2, 'member', NULL, $3)")
        .bind(lab.0)
        .bind(Uuid::now_v7())
        .bind(vec![7u8; 32])
        .execute(&mut *writing)
        .await
        .unwrap();
    writing
}

/// A role is not lowered under a write it authorized: the change waits for
/// the write, whose record stands, then ends the invitation it left open.
#[sqlx::test(migrations = "./migrations")]
async fn a_demotion_waits_for_its_holders_write_in_flight(pool: PgPool) {
    let (a, lab, ada, grace, _) = lab(&pool).await;
    // As inviting does: hold, write, then record it.
    let mut writing = inviting(&a, grace, lab).await;
    let demoting = tokio::spawn({
        let a = a.clone();
        async move { a.change_role(ada, lab, grace, Role::Member).await }
    });
    blocked_on_lock(&pool, &mut writing).await;
    sqlx::query("SELECT app.audit($1, 'member.invited', 'a link, as member')")
        .bind(lab.0)
        .execute(&mut *writing)
        .await
        .unwrap();
    writing.commit().await.unwrap();
    assert_eq!(demoting.await.unwrap(), Ok(()));
    let recorded = actions(&a, ada, lab).await;
    for action in ["member.invited", "member.role_changed", "invite.revoked"] {
        assert!(recorded.contains(&action.to_owned()), "{action}");
    }
    assert_eq!(a.workspace(grace, lab).await.unwrap().role, Role::Member);
    assert!(open_invites(&a, ada, lab).await.is_empty());
}

/// A write holds its maker's membership: removing them waits for it, and
/// neither is lost to the other.
#[sqlx::test(migrations = "./migrations")]
async fn a_removal_waits_for_its_members_write_in_flight(pool: PgPool) {
    let (a, lab, ada, grace, _) = lab(&pool).await;
    // As inviting does: hold, write, then record it.
    let mut writing = inviting(&a, grace, lab).await;
    let removing = tokio::spawn({
        let a = a.clone();
        async move { a.remove_member(ada, lab, grace).await }
    });
    blocked_on_lock(&pool, &mut writing).await;
    sqlx::query("SELECT app.audit($1, 'member.invited', 'a link, as member')")
        .bind(lab.0)
        .execute(&mut *writing)
        .await
        .unwrap();
    writing.commit().await.unwrap();
    assert_eq!(removing.await.unwrap(), Ok(()));
    let recorded = actions(&a, ada, lab).await;
    for action in ["member.invited", "member.removed"] {
        assert!(recorded.contains(&action.to_owned()), "{action}");
    }
    assert_eq!(a.workspace(grace, lab).await.unwrap_err(), Error::NotFound);
    assert!(open_invites(&a, ada, lab).await.is_empty());
}

// ── audit log ───────────────────────────────────────────────────────────────

#[sqlx::test(migrations = "./migrations")]
async fn the_audit_log_records_what_was_done_and_only_admins_read_it(pool: PgPool) {
    let (a, lab, ada, grace, linus) = lab(&pool).await;
    a.rename_workspace(ada, lab, "The Lab").await.unwrap();
    a.change_role(ada, lab, linus, Role::Admin).await.unwrap();
    a.create_invite(grace, lab, Role::Member, None)
        .await
        .unwrap();
    for reader in [ada, grace, linus] {
        assert_eq!(
            actions(&a, reader, lab).await,
            [
                "workspace.created",
                "member.created",
                "member.invited",
                "member.joined",
                "member.invited",
                "member.joined",
                "workspace.renamed",
                "member.role_changed",
                "member.invited",
            ],
            "the owner and each admin read every line"
        );
    }
    let newest = events(&a, ada, lab, 1).await;
    assert_eq!(
        newest[0].detail, "a link, as member",
        "newest first, with its detail"
    );
    assert_eq!(newest[0].actor, "grace");

    a.change_role(ada, lab, linus, Role::Member).await.unwrap();
    assert!(matches!(
        a.audit_log(linus, lab, Some(10)).await,
        Err(Error::Forbidden(_))
    ));
}

// ── accounts ────────────────────────────────────────────────────────────────

struct RevokingProvider {
    pool: PgPool,
    calls: std::sync::Mutex<Vec<String>>,
    first_attempts: tokio::sync::Barrier,
}

#[async_trait::async_trait]
impl telmoni_auth_provider::SignIn for RevokingProvider {
    fn authorize_url(
        &self,
        _: &telmoni_auth_provider::Attempt,
        _: telmoni_auth_provider::Screen,
        _: Option<&str>,
    ) -> Result<String, Error> {
        Err(Error::Internal)
    }
    async fn finish(
        &self,
        _: String,
        _: &telmoni_auth_provider::Attempt,
    ) -> Result<telmoni_auth_provider::Identity, Error> {
        Err(Error::Internal)
    }
    async fn revoke_session(&self, remote: &str) -> Result<(), Error> {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM sessions WHERE provider_session = $1)",
        )
        .bind(remote)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        assert!(
            !exists,
            "local invalidation commits before remote revocation"
        );
        let first = {
            let mut calls = self.calls.lock().unwrap();
            let first = !calls.iter().any(|called| called == remote);
            calls.push(remote.to_owned());
            first
        };
        if first && matches!(remote, "healthy" | "unavailable") {
            tokio::time::timeout(Duration::from_secs(5), self.first_attempts.wait())
                .await
                .expect("the two revocations should overlap");
        }
        if remote == "unavailable" || (remote == "transient" && first) {
            Err(Error::Internal)
        } else {
            Ok(())
        }
    }
    fn logout_url(&self, remote: &str, _: &str) -> Option<String> {
        Some(format!("https://provider.test/logout/{remote}"))
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn ending_remote_sessions_keeps_local_revocation_when_the_provider_fails(pool: PgPool) {
    let owner = person(&pool, "owner").await;
    let other = person(&pool, "other").await;
    let provider = Arc::new(RevokingProvider {
        pool: pool.clone(),
        calls: std::sync::Mutex::default(),
        first_attempts: tokio::sync::Barrier::new(2),
    });
    let a = Auth::new(pool.clone(), Some(provider.clone()), Arc::new(NoLimits));
    for (hash, who, remote) in [
        (1u8, owner, "current"),
        (2, owner, "transient"),
        (3, owner, "unavailable"),
        (4, owner, "healthy"),
        (5, other, "other-person"),
    ] {
        sqlx::query("INSERT INTO sessions(token_hash, person_id, expires_at, provider_session) VALUES ($1,$2,now()+interval '1 hour',$3)")
            .bind([hash;32].as_slice()).bind(who.0).bind(remote).execute(&pool).await.unwrap();
    }
    assert_eq!(
        a.account_logout_url(owner, TokenHash::from([1; 32]), "https://app.test")
            .await
            .unwrap()
            .as_deref(),
        Some("https://provider.test/logout/current")
    );
    assert_eq!(
        a.account_logout_url(other, TokenHash::from([1; 32]), "https://app.test")
            .await
            .unwrap(),
        None
    );
    a.end_session(owner, TokenHash::from([2; 32]), TokenHash::from([1; 32]))
        .await
        .unwrap();
    let ended = a
        .end_all_sessions(owner, TokenHash::from([1; 32]))
        .await
        .unwrap();
    assert_eq!(ended.ended, 3);
    assert_eq!(ended.provider_session.as_deref(), Some("current"));
    assert!(
        ended
            .unconfirmed
            .is_some_and(|message| message.contains("Telmoni sessions ended"))
    );
    let remaining: Vec<String> =
        sqlx::query_scalar("SELECT provider_session FROM sessions ORDER BY provider_session")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(remaining, ["other-person"]);
    let calls = provider.calls.lock().unwrap();
    assert_eq!(calls.iter().filter(|s| *s == "transient").count(), 2);
    assert_eq!(calls.iter().filter(|s| *s == "unavailable").count(), 2);
    assert_eq!(calls.iter().filter(|s| *s == "healthy").count(), 1);
    assert_eq!(calls.len(), 5);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_chosen_name_and_home_workspace(pool: PgPool) {
    let (a, lab, ada, grace, _) = lab(&pool).await;
    a.set_display_name(ada, "Countess").await.unwrap();
    let members = a.members(grace, lab, "", ALL).await.unwrap().members;
    assert!(members.shown.iter().any(|m| m.label == "Countess"));
    a.set_display_name(ada, "  ").await.unwrap();
    let members = a.members(grace, lab, "", ALL).await.unwrap().members;
    assert!(
        members.shown.iter().any(|m| m.label == "ada"),
        "back to the provider's"
    );

    let second = a.create_workspace(grace, "Second").await.unwrap().id;
    assert_eq!(
        a.landing_workspace(grace).await.unwrap(),
        Some(second),
        "the oldest workspace she owns"
    );
    assert_eq!(a.home_workspace(grace).await.unwrap(), None);
    a.set_home_workspace(grace, Some(lab)).await.unwrap();
    for chosen in [
        a.home_workspace(grace).await.unwrap(),
        a.landing_workspace(grace).await.unwrap(),
    ] {
        assert_eq!(chosen, Some(lab));
    }
    assert_eq!(
        a.set_home_workspace(ada, Some(second)).await.unwrap_err(),
        Error::NotFound,
        "only one of hers"
    );
}

/// A home chosen in a workspace ends with the membership or the workspace, and takes nothing else with it.
#[sqlx::test(migrations = "./migrations")]
async fn a_home_ends_with_its_membership_or_its_workspace(pool: PgPool) {
    let (a, lab, ada, grace, linus) = lab(&pool).await;
    a.initialize_person(grace).await.unwrap();
    let own = a.landing_workspace(grace).await.unwrap();
    for person in [grace, linus] {
        a.set_home_workspace(person, Some(lab)).await.unwrap();
    }
    a.remove_member(ada, lab, grace).await.unwrap();
    assert_eq!(stored_home(&pool, grace).await, None, "the removal took it");
    assert_eq!(
        a.home_workspace(linus).await.unwrap(),
        Some(lab),
        "another member's stays"
    );
    assert_eq!(a.landing_workspace(grace).await.unwrap(), own);
    let again = a.create_invite(ada, lab, Role::Member, None).await.unwrap();
    a.accept_invite(grace, &again).await.unwrap();
    assert_eq!(
        a.home_workspace(grace).await.unwrap(),
        None,
        "coming back does not bring the choice back"
    );

    let spare = a.create_workspace(ada, "Spare").await.unwrap().id;
    a.set_home_workspace(ada, Some(spare)).await.unwrap();
    a.delete_workspace(ada, spare, "delete Spare")
        .await
        .unwrap();
    assert_eq!(a.home_workspace(ada).await.unwrap(), None);
    assert_eq!(a.landing_workspace(ada).await.unwrap(), Some(lab));
    a.set_display_name(ada, "Countess").await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn sessions_are_listed_and_ended(pool: PgPool) {
    let a = auth(&pool);
    let ada = person(&pool, "ada").await;
    let until = SystemTime::now() + Duration::from_secs(3600);
    for (hash, agent) in [
        ([1u8; 32], "Firefox"),
        ([2u8; 32], "Chrome"),
        ([3u8; 32], "Safari"),
    ] {
        a.record_session(ada, TokenHash::from(hash), until, None, Some(agent), None)
            .await
            .unwrap();
    }
    let first = TokenHash::from([1u8; 32]);
    let sessions = a.sessions(ada, first).await.unwrap();
    assert_eq!(sessions.len(), 3);
    assert_eq!(
        sessions
            .iter()
            .filter(|s| s.holder == SessionHolder::ThisBrowser)
            .count(),
        1
    );
    let chrome = sessions
        .iter()
        .find(|s| s.user_agent.as_deref() == Some("Chrome"))
        .unwrap();

    assert!(
        matches!(
            a.end_session(
                ada,
                sessions
                    .iter()
                    .find(|s| s.holder == SessionHolder::ThisBrowser)
                    .unwrap()
                    .id,
                first
            )
            .await,
            Err(Error::Invalid(_))
        ),
        "this browser's own is ended by signing out"
    );
    a.end_session(ada, chrome.id, first).await.unwrap();
    assert_eq!(a.sessions(ada, first).await.unwrap().len(), 2);

    let mallory = person(&pool, "mallory").await;
    assert_eq!(
        a.end_session(
            mallory,
            a.sessions(ada, first).await.unwrap()[0].id,
            TokenHash::from([9u8; 32])
        )
        .await
        .unwrap_err(),
        Error::Conflict("That session has already ended.".into()),
        "never someone else's"
    );
    assert_eq!(a.end_all_sessions(ada, first).await.unwrap().ended, 2);
    assert!(a.sessions(ada, first).await.unwrap().is_empty());
}

/// A request's session check marks it active; the console's background recheck does not.
#[sqlx::test(migrations = "./migrations")]
async fn only_a_request_marks_a_session_active(pool: PgPool) {
    let (a, _, ada, _, _) = lab(&pool).await;
    let hash = TokenHash::from([4u8; 32]);
    let until = SystemTime::now() + Duration::from_secs(3600);
    a.record_session(ada, hash, until, None, None, None)
        .await
        .unwrap();
    sqlx::query("UPDATE sessions SET last_active_at = now() - interval '1 hour'")
        .execute(&pool)
        .await
        .unwrap();
    let idle = async || a.sessions(ada, hash).await.unwrap()[0].idle_seconds;
    assert_eq!(a.person(Some(hash)).await.unwrap().unwrap().id, ada);
    assert!(idle().await >= 3600, "the loop's check leaves it");
    assert!(a.session(Some(hash)).await.unwrap().is_some());
    assert!(idle().await < 5, "a request's moves it");
}

/// Deleting an account deletes what it owns, for everyone in it, and nothing
/// that others own.
#[sqlx::test(migrations = "./migrations")]
async fn deleting_an_account_deletes_the_workspaces_it_owns(pool: PgPool) {
    let (a, lab, ada, grace, linus) = lab(&pool).await;
    a.create_invite(ada, lab, Role::Member, None).await.unwrap();
    let grace_co = a.create_workspace(grace, "Grace Co").await.unwrap().id;
    assert!(matches!(
        a.delete_account(ada, "", "delete", &std::collections::HashMap::new())
            .await,
        Err(Error::Invalid(_))
    ));
    let owned = a.owned_workspaces(ada).await.unwrap();
    assert_eq!(owned.len(), 1);
    assert_eq!((owned[0].name.as_str(), owned[0].members), ("Lab", 3));
    assert!(a.owned_workspaces(linus).await.unwrap().is_empty());

    a.delete_account(
        ada,
        "",
        "delete",
        &telmoni_auth::test_support::deletion_phrases(&a, ada).await,
    )
    .await
    .unwrap();
    for member in [grace, linus] {
        assert_eq!(a.workspace(member, lab).await.unwrap_err(), Error::NotFound);
    }
    assert!(
        a.workspace(grace, grace_co).await.is_ok(),
        "what someone else owns stays"
    );
    let left: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM workspaces), (SELECT count(*) FROM workspace_members), (SELECT count(*) FROM invites)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, (1, 1, 0), "Lab, its members and its invitation went");
}

/// Deletion takes `delete` and each owned workspace's exact name, as owned when it runs; anything else deletes nothing.
#[sqlx::test(migrations = "./migrations")]
async fn deleting_an_account_needs_each_owned_workspaces_phrase(pool: PgPool) {
    use std::collections::HashMap;
    let (a, _, ada, _, _) = lab(&pool).await;
    let lab = a.owned_workspaces(ada).await.unwrap().remove(0);
    let other = a.create_workspace(ada, "Other Lab").await.unwrap();
    let shown = telmoni_auth::test_support::deletion_phrases(&a, ada).await;
    assert_eq!(shown[&lab.id], "delete Lab");
    let with = |phrases: &[(_, &str)]| -> HashMap<_, String> {
        phrases.iter().map(|&(id, p)| (id, p.to_owned())).collect()
    };
    for typed in [
        HashMap::new(),
        with(&[(lab.id, "delete Lab")]),
        with(&[(lab.id, "delete Lab"), (other.id, "delete Other")]),
        with(&[(lab.id, "delete lab"), (other.id, "delete Other Lab")]),
        with(&[(lab.id, "delete Lab"), (other.id, "delete OtherLab")]),
        with(&[(lab.id, "delete"), (other.id, "delete")]),
    ] {
        let refused = a
            .delete_account(ada, "", "delete", &typed)
            .await
            .unwrap_err();
        assert!(matches!(refused, Error::Invalid(_)), "{typed:?}");
    }
    assert_eq!(a.owned_workspaces(ada).await.unwrap().len(), 2);

    // A workspace made after the page was shown is named in no box.
    a.create_workspace(ada, "Later").await.unwrap();
    assert_eq!(
        a.delete_account(ada, "", "delete", &shown)
            .await
            .unwrap_err(),
        Error::Invalid(
            "Type \u{2068}delete Later\u{2069} to delete \u{2068}Later\u{2069} with your account."
                .into()
        ),
        "stale"
    );
    assert_eq!(a.owned_workspaces(ada).await.unwrap().len(), 3);

    let mut typed = telmoni_auth::test_support::deletion_phrases(&a, ada).await;
    for phrase in typed.values_mut() {
        *phrase = format!("  {phrase} ");
    }
    a.delete_account(ada, "", "", &typed).await.unwrap();
    assert!(a.owned_workspaces(ada).await.unwrap().is_empty());

    // A name's spaces, doubled or no-break, are typed as the page shows them.
    let cy = person(&pool, "cy").await;
    let wide = a.create_workspace(cy, "Two  Spaces").await.unwrap();
    let tight = a.create_workspace(cy, "No\u{a0}Break").await.unwrap();
    let typed = with(&[
        (wide.id, "delete Two Spaces"),
        (tight.id, " delete \u{a0} No   Break"),
    ]);
    a.delete_account(cy, "", "", &typed).await.unwrap();
    assert!(a.owned_workspaces(cy).await.unwrap().is_empty());

    let bob = person(&pool, "bob").await;
    assert!(matches!(
        a.delete_account(bob, "", "Delete", &HashMap::new()).await,
        Err(Error::Invalid(_))
    ));
    a.delete_account(bob, "", " delete ", &HashMap::new())
        .await
        .unwrap();
}

/// Where mail goes, deleting an account with a verified address takes the
/// code mailed for it: one at a time, a minute apart, for fifteen minutes,
/// and no more than ten wrong ones a day. An unverified address is deleted
/// with its phrase alone, unless the deployment requires the code.
#[sqlx::test(migrations = "./migrations")]
async fn deleting_an_account_takes_the_code_mailed_for_it(pool: PgPool) {
    use telmoni_auth::service::{DeletionCheck, DeletionCodes};
    let a = auth(&pool).with_deletion_codes(DeletionCodes::WhenVerified);
    let none = std::collections::HashMap::new();
    let ada = person(&pool, "ada").await;
    let to = "ada@example.com".to_owned();
    assert_eq!(
        a.deletion_check(ada).await.unwrap(),
        DeletionCheck::Code {
            email: to.clone(),
            sent: false
        }
    );
    assert_eq!(
        a.delete_account(ada, "123456", "delete", &none).await,
        Err(Error::Invalid(
            "Send yourself a code, then type it here. A code works for 15 minutes.".to_owned()
        ))
    );
    let first = a.new_deletion_code(ada).await.unwrap();
    assert_eq!(first.to, to);
    assert!(first.code.len() == 6 && first.code.bytes().all(|b| b.is_ascii_digit()));
    assert_eq!(
        a.deletion_check(ada).await.unwrap(),
        DeletionCheck::Code {
            email: to.clone(),
            sent: true
        }
    );
    assert!(matches!(
        a.new_deletion_code(ada).await,
        Err(Error::Conflict(_))
    ));
    let wrong = if first.code == "000000" {
        "111111"
    } else {
        "000000"
    };
    for typed in ["", "12345", "abcdef"] {
        assert_eq!(
            a.delete_account(ada, typed, "delete", &none).await,
            Err(Error::Invalid(
                "Type the 6-digit code we emailed you.".to_owned()
            )),
            "{typed:?}"
        );
    }
    assert_eq!(
        a.delete_account(ada, wrong, "delete", &none).await,
        Err(Error::Invalid(
            "That code is not the one we emailed. Check it, or send a new one.".to_owned()
        ))
    );
    let misses = |pool: PgPool| async move {
        sqlx::query_scalar::<_, i32>("SELECT misses FROM deletion_codes WHERE person_id = $1")
            .bind(ada.0)
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    assert_eq!(
        misses(pool.clone()).await,
        1,
        "only a wrong code is counted"
    );

    // A right code with a wrong phrase deletes nothing, and still works.
    assert!(matches!(
        a.delete_account(ada, &first.code, "remove", &none).await,
        Err(Error::Invalid(_))
    ));

    // A minute on, a new code replaces it, and the misses carry over.
    let age = |pool: PgPool, column: &'static str| async move {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE deletion_codes SET {column} = {column} - interval '1 minute 1 second' WHERE person_id = $1"
        )))
        .bind(ada.0)
        .execute(&pool)
        .await
        .unwrap();
    };
    age(pool.clone(), "sent_at").await;
    let second = a.new_deletion_code(ada).await.unwrap();
    if second.code != first.code {
        assert!(matches!(
            a.delete_account(ada, &first.code, "delete", &none).await,
            Err(Error::Invalid(_))
        ));
    }
    assert!(misses(pool.clone()).await >= 1);

    // Past its fifteen minutes it is refused, uncounted.
    sqlx::query(
        "UPDATE deletion_codes SET expires_at = now() - interval '1 second' WHERE person_id = $1",
    )
    .bind(ada.0)
    .execute(&pool)
    .await
    .unwrap();
    let before = misses(pool.clone()).await;
    assert_eq!(
        a.delete_account(ada, &second.code, "delete", &none).await,
        Err(Error::Invalid(
            "That code has expired. Send a new one.".to_owned()
        ))
    );
    assert_eq!(misses(pool.clone()).await, before);

    // Ten wrong codes in a day refuse even the right one, and new ones.
    age(pool.clone(), "sent_at").await;
    let third = a.new_deletion_code(ada).await.unwrap();
    let wrong = if third.code == "000000" {
        "111111"
    } else {
        "000000"
    };
    while misses(pool.clone()).await < 10 {
        assert!(matches!(
            a.delete_account(ada, wrong, "delete", &none).await,
            Err(Error::Invalid(_))
        ));
    }
    assert!(matches!(
        a.delete_account(ada, &third.code, "delete", &none).await,
        Err(Error::Forbidden(_))
    ));
    age(pool.clone(), "sent_at").await;
    assert!(matches!(
        a.new_deletion_code(ada).await,
        Err(Error::Forbidden(_))
    ));
    // A day after the first wrong one, the count starts again.
    sqlx::query(
        "UPDATE deletion_codes SET counting_at = now() - interval '1 day' WHERE person_id = $1",
    )
    .bind(ada.0)
    .execute(&pool)
    .await
    .unwrap();
    let fourth = a.new_deletion_code(ada).await.unwrap();
    assert_eq!(misses(pool.clone()).await, 0);
    a.delete_account(ada, &format!(" {} ", fourth.code), "delete", &none)
        .await
        .unwrap();
    assert!(a.deletion_check(ada).await.is_err(), "the account is gone");

    // An address the provider did not verify: the phrase alone, unless the
    // deployment requires a code.
    let bob = person(&pool, "bob").await;
    sqlx::query("UPDATE persons SET email_verified = false WHERE id = $1")
        .bind(bob.0)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(a.deletion_check(bob).await.unwrap(), DeletionCheck::Phrase);
    assert!(matches!(
        a.new_deletion_code(bob).await,
        Err(Error::Invalid(_))
    ));
    let strict = auth(&pool).with_deletion_codes(DeletionCodes::Required);
    assert_eq!(
        strict.deletion_check(bob).await.unwrap(),
        DeletionCheck::Unavailable
    );
    for refused in [
        strict.new_deletion_code(bob).await.map(|_| ()),
        strict.delete_account(bob, "", "delete", &none).await,
    ] {
        assert!(matches!(refused, Err(Error::Forbidden(_))), "{refused:?}");
    }
    a.delete_account(bob, "", "delete", &none).await.unwrap();

    // Without mail, nothing changes.
    let cy = person(&pool, "cy").await;
    assert_eq!(
        auth(&pool).deletion_check(cy).await.unwrap(),
        DeletionCheck::Phrase
    );
}

// ── invitations sent to an address ──────────────────────────────────────────

#[sqlx::test(migrations = "./migrations")]
async fn an_invitation_waits_for_its_verified_address(pool: PgPool) {
    let (a, lab, ada, _, _) = lab(&pool).await;
    let bob = person(&pool, "bob").await;
    let eve = person(&pool, "eve").await;
    sqlx::query("UPDATE persons SET email_verified = false WHERE id = $1")
        .bind(eve.0)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        a.create_invite(ada, lab, Role::Member, Some("not an address"))
            .await,
        Err(Error::Invalid(_))
    ));
    a.create_invite(ada, lab, Role::Member, Some("BOB@example.com"))
        .await
        .unwrap();
    a.create_invite(ada, lab, Role::Member, Some("eve@example.com"))
        .await
        .unwrap();

    let waiting = a.my_invites(bob).await.unwrap();
    assert_eq!(waiting.len(), 1, "matched without regard to case");
    assert_eq!(waiting[0].workspace_name, "Lab");
    assert_eq!(
        waiting[0].hours_left,
        telmoni_auth::service::INVITE_TTL_HOURS,
        "a new one has the whole lifetime the mail and panel promise"
    );
    assert!(
        a.my_invites(eve).await.unwrap().is_empty(),
        "an unverified address finds none"
    );

    assert_eq!(a.accept_my_invite(bob, waiting[0].id).await.unwrap(), lab);
    assert!(a.my_invites(bob).await.unwrap().is_empty());
    assert_eq!(
        a.accept_my_invite(eve, waiting[0].id).await.unwrap_err(),
        Error::Conflict("That invitation is no longer available.".into()),
        "not hers to accept"
    );
    let open = open_invites(&a, ada, lab).await;
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].email.as_deref(), Some("eve@example.com"));
}

#[sqlx::test(migrations = "./migrations")]
async fn an_invitation_can_be_declined(pool: PgPool) {
    let (a, lab, ada, _, _) = lab(&pool).await;
    let bob = person(&pool, "bob").await;
    a.create_invite(ada, lab, Role::Admin, Some("bob@example.com"))
        .await
        .unwrap();
    let id = a.my_invites(bob).await.unwrap()[0].id;
    a.decline_my_invite(bob, id).await.unwrap();
    assert!(a.my_invites(bob).await.unwrap().is_empty());
    let open = open_invites(&a, ada, lab).await;
    assert!(open.is_empty(), "the invitation is gone");
}

/// The bell's count is the Notifications page's lists, one of each kind,
/// and falls with them.
#[sqlx::test(migrations = "./migrations")]
async fn the_bell_counts_what_the_inbox_lists(pool: PgPool) {
    let (a, lab, ada, grace, _) = lab(&pool).await;
    let bob = person(&pool, "bob").await;
    let other = a.create_workspace(bob, "Other").await.unwrap().id;
    a.create_invite(bob, other, Role::Member, Some("grace@example.com"))
        .await
        .unwrap();
    a.change_role(ada, lab, grace, Role::Member).await.unwrap();
    let inbox = a.inbox(grace).await.unwrap();
    assert_eq!((inbox.invites.len(), inbox.changes.len()), (1, 1));
    assert_eq!(a.waiting(grace).await.unwrap(), inbox.waiting());
    assert_eq!(inbox.waiting(), 2);

    a.decline_my_invite(grace, inbox.invites[0].id)
        .await
        .unwrap();
    a.dismiss_role_change(grace, inbox.changes[0].id)
        .await
        .unwrap();
    assert!(a.inbox(grace).await.unwrap().is_empty());
    assert_eq!(a.waiting(grace).await.unwrap(), 0);
}

/// The database and the typed audit log accept exactly the same action names.
#[sqlx::test(migrations = "./migrations")]
async fn the_audit_log_takes_every_named_action_and_no_other(pool: PgPool) {
    use std::collections::BTreeSet;

    let check: String = sqlx::query_scalar(
        "SELECT pg_get_constraintdef(oid) FROM pg_constraint
         WHERE conrelid = 'audit_events'::regclass AND conname = 'audit_events_action_check'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let stored: BTreeSet<_> = check.split('\'').skip(1).step_by(2).collect();
    let typed: BTreeSet<_> = AuditAction::ALL
        .iter()
        .map(|action| action.as_str())
        .collect();
    assert_eq!(stored, typed);
    let (a, lab, ada, _, _) = lab(&pool).await;
    let insert = |action: &'static str| {
        sqlx::query(
            "INSERT INTO audit_events (workspace_id, actor_label, action) VALUES ($1, 'test', $2)",
        )
        .bind(lab.0)
        .bind(action)
        .execute(&pool)
    };
    for action in AuditAction::ALL {
        insert(action.as_str()).await.unwrap();
    }
    assert!(insert("member.promoted").await.is_err());
    let read: Vec<AuditAction> = events(&a, ada, lab, 1000)
        .await
        .into_iter()
        .map(|e| e.action)
        .collect();
    for action in AuditAction::ALL {
        assert!(read.contains(action), "{action}");
    }
}

// ── usage and limits ────────────────────────────────────────────────────────

/// Usage counts the workspace's members and what its viewer owns; without
/// limits there is no cap to show.
#[sqlx::test(migrations = "./migrations")]
async fn usage_without_limits_shows_no_cap(pool: PgPool) {
    let (a, lab, ada, _, _) = lab(&pool).await;
    let (_, usage) = a.usage(ada, lab).await.unwrap();
    assert_eq!((usage.members, usage.owned_workspaces), (3, 1));
    assert_eq!(usage.workspaces_cap, None);
}

/// A plan of two workspaces a person, the one made with their account among them.
struct TwoWorkspaces;

#[async_trait::async_trait]
impl telmoni_auth::Entitlements for TwoWorkspaces {
    fn limits(&self) -> telmoni_auth::Limits {
        telmoni_auth::Limits {
            workspaces_per_person: Some(2),
        }
    }
}

/// A waiting creation sees the workspace that just filled its person's allowance.
#[sqlx::test(migrations = "./migrations")]
async fn workspace_admission_recounts_after_waiting(pool: PgPool) {
    let a = auth(&pool);
    let grace = person(&pool, "grace").await;
    // Her default made, so only the workspace founded meanwhile fills the cap.
    a.initialize_person(grace).await.unwrap();
    let requests = telmoni_auth::test_support::repeatable_pool(&pool);
    let capped = Auth::new(requests, None, Arc::new(TwoWorkspaces));
    // As founding does: her lock, the workspace, then herself as its owner.
    let mut filling = a.scoped(Some(grace)).await.unwrap();
    lock_person(&mut filling, grace).await;
    let mine = Uuid::now_v7();
    for sql in [
        "INSERT INTO workspaces (id, name, created_by) VALUES ($1, 'Mine', $2)",
        "INSERT INTO workspace_members (workspace_id, person_id, role) VALUES ($1, $2, 'owner')",
    ] {
        sqlx::query(sql)
            .bind(mine)
            .bind(grace.0)
            .execute(&mut *filling)
            .await
            .unwrap();
    }
    let pending = tokio::spawn({
        let capped = capped.clone();
        async move { capped.create_workspace(grace, "Another").await.map(|_| ()) }
    });
    blocked_on_lock(&pool, &mut filling).await;
    filling.commit().await.unwrap();
    assert_eq!(
        pending.await.unwrap(),
        Err(Error::Forbidden("An account can own 2 workspaces.".into()))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_plan_without_the_audit_log_still_records_it(pool: PgPool) {
    let (unlimited, lab, ada, _, linus) = lab(&pool).await;
    let a = Auth::new(pool.clone(), None, Arc::new(NoAuditLog));
    a.rename_workspace(ada, lab, "The Lab").await.unwrap();
    let (_, log) = a.audit_log(ada, lab, Some(10)).await.unwrap();
    assert_eq!(log, AuditLog::NotIncluded("Not on this plan.".into()));
    assert!(
        matches!(
            a.audit_log(linus, lab, Some(10)).await,
            Err(Error::Forbidden(_))
        ),
        "a member is refused by role before the plan is asked"
    );
    assert_eq!(
        events(&unlimited, ada, lab, 1).await[0].detail,
        "\u{2068}Lab\u{2069} → \u{2068}The Lab\u{2069}",
        "recorded all the same"
    );
}

/// Deleting an account records the departure in each workspace it leaves.
#[sqlx::test(migrations = "./migrations")]
async fn deleting_an_account_is_recorded_where_it_belonged(pool: PgPool) {
    let (a, lab, ada, _, linus) = lab(&pool).await;
    a.delete_account(
        linus,
        "",
        "delete",
        &telmoni_auth::test_support::deletion_phrases(&a, linus).await,
    )
    .await
    .unwrap();
    let log = events(&a, ada, lab, 1).await;
    assert_eq!(log[0].action.as_str(), "member.account_deleted");
    assert_eq!(log[0].actor, "linus");
}

/// An admin's open invitations end with their account, and the workspace's log says so.
#[sqlx::test(migrations = "./migrations")]
async fn deleting_an_account_records_the_invitations_it_ends(pool: PgPool) {
    let (a, lab, ada, grace, _) = lab(&pool).await;
    a.create_invite(grace, lab, Role::Member, Some("bob@example.com"))
        .await
        .unwrap();
    a.delete_account(
        grace,
        "",
        "delete",
        &telmoni_auth::test_support::deletion_phrases(&a, grace).await,
    )
    .await
    .unwrap();
    let open: i64 = sqlx::query_scalar("SELECT count(*) FROM invites WHERE accepted_at IS NULL")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(open, 0);
    let log = events(&a, ada, lab, 2).await;
    assert_eq!(
        log.iter()
            .map(|e| (e.action.as_str(), e.actor.as_str()))
            .collect::<Vec<_>>(),
        [
            ("invite.revoked", "grace"),
            ("member.account_deleted", "grace")
        ]
    );
}

/// Declining an invitation is recorded in the workspace's log under its
/// address; declining again finds nothing.
#[sqlx::test(migrations = "./migrations")]
async fn declines_are_recorded(pool: PgPool) {
    let (a, lab, ada, _, _) = lab(&pool).await;
    let bob = person(&pool, "bob").await;
    a.create_invite(ada, lab, Role::Member, Some("bob@example.com"))
        .await
        .unwrap();
    let invite = a.my_invites(bob).await.unwrap()[0].id;
    a.set_display_name(bob, "Robert").await.unwrap();
    a.decline_my_invite(bob, invite).await.unwrap();
    let newest = events(&a, ada, lab, 1).await;
    // Under the address it was sent to: someone who never joined keeps their names.
    assert_eq!(
        (
            newest[0].action.as_str(),
            newest[0].actor.as_str(),
            newest[0].actor_id,
            newest[0].detail.as_str()
        ),
        ("invite.declined", "bob@example.com", None, "as member")
    );
    assert_eq!(
        a.decline_my_invite(bob, invite).await.unwrap_err(),
        Error::Conflict("That invitation is no longer available.".into())
    );
}

/// A rename whose workspace is deleted under it reports no success and
/// records nothing.
#[sqlx::test(migrations = "./migrations")]
async fn a_rename_of_a_workspace_deleted_under_it_changes_nothing(pool: PgPool) {
    let (a, lab, _, grace, _) = lab(&pool).await;
    let mut deleting = pool.begin().await.unwrap();
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
        .bind(lab.0)
        .execute(&mut *deleting)
        .await
        .unwrap();
    let rename = tokio::spawn({
        let a = a.clone();
        async move { a.rename_workspace(grace, lab, "The Lab").await }
    });
    blocked_on_lock(&pool, &mut deleting).await;
    deleting.commit().await.unwrap();
    assert_eq!(rename.await.unwrap(), Err(Error::NotFound));
    let recorded: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_events")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(recorded, 0, "its log went with it, and no rename was added");
}

/// An audit entry needs the name this rename actually replaces after a concurrent change.
#[sqlx::test(migrations = "./migrations")]
async fn a_waiting_rename_records_the_committed_name(pool: PgPool) {
    let (a, lab, ada, _, _) = lab(&pool).await;
    let mut first = pool.begin().await.unwrap();
    sqlx::query("UPDATE workspaces SET name = 'New Lab' WHERE id = $1")
        .bind(lab.0)
        .execute(&mut *first)
        .await
        .unwrap();
    let (renamed, ()) = tokio::join!(a.rename_workspace(ada, lab, "Final Lab"), async {
        blocked_on_lock(&pool, &mut first).await;
        first.commit().await.unwrap();
    });
    assert_eq!(renamed.unwrap().name, "Final Lab");
    let (_, log) = a.audit_log(ada, lab, None).await.unwrap();
    let details: Vec<_> = log
        .events()
        .unwrap()
        .into_iter()
        .filter(|event| event.action == AuditAction::WorkspaceRenamed)
        .map(|event| event.detail)
        .collect();
    assert_eq!(
        details,
        ["\u{2068}New Lab\u{2069} → \u{2068}Final Lab\u{2069}"]
    );
}

/// A deletion waiting on a rename requires the name that commits.
#[sqlx::test(migrations = "./migrations")]
async fn a_rename_changes_the_phrase_for_a_waiting_deletion(pool: PgPool) {
    let (a, lab, ada, _, _) = lab(&pool).await;
    let mut renaming = pool.begin().await.unwrap();
    sqlx::query("UPDATE workspaces SET name = 'New Lab' WHERE id = $1")
        .bind(lab.0)
        .execute(&mut *renaming)
        .await
        .unwrap();
    let deleting = tokio::spawn({
        let a = a.clone();
        async move { a.delete_workspace(ada, lab, "delete Lab").await }
    });
    blocked_on_lock(&pool, &mut renaming).await;
    renaming.commit().await.unwrap();
    assert_eq!(
        deleting.await.unwrap(),
        Err(Error::Invalid(
            "Type \u{2068}delete New Lab\u{2069} to confirm.".into()
        ))
    );
    assert_eq!(a.workspace(ada, lab).await.unwrap().name, "New Lab");
    a.delete_workspace(ada, lab, "delete New Lab")
        .await
        .unwrap();
}

/// The page shows the newest lines; the export, asked for every line, gets
/// every line.
#[sqlx::test(migrations = "./migrations")]
async fn every_line_means_every_line(pool: PgPool) {
    let (a, lab, ada, _, _) = lab(&pool).await;
    sqlx::query(
        "INSERT INTO audit_events (workspace_id, actor_label, action)
         SELECT w.id, 'someone', 'workspace.renamed' FROM workspaces w, generate_series(1, 700)
         WHERE w.id = $1",
    )
    .bind(lab.0)
    .execute(&pool)
    .await
    .unwrap();
    let recorded: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_events")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (_, all) = a.audit_log(ada, lab, None).await.unwrap();
    assert_eq!(all.events().unwrap().len() as i64, recorded);
    let (_, page) = a.audit_log(ada, lab, Some(500)).await.unwrap();
    assert_eq!(page.events().unwrap().len(), 500);
}

/// Billing whose teardown is slow, as a payment provider's calls are, or
/// refused outright.
#[derive(Default)]
struct SlowBilling {
    deleting: std::sync::Mutex<Vec<PersonId>>,
    teardown_started: Option<tokio::sync::Notify>,
    refuses_teardown: bool,
    managing: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

#[async_trait::async_trait]
impl telmoni_auth::Billing for SlowBilling {
    async fn status(&self, _person: PersonId) -> Result<telmoni_auth::BillingStatus, Error> {
        Err(Error::NotFound)
    }

    async fn change_plan(
        &self,
        payer: &telmoni_types::dto::Me,
        _plan: &str,
        back: &str,
    ) -> Result<String, Error> {
        self.manage(payer.id, back).await
    }

    async fn manage(&self, _person: PersonId, _back: &str) -> Result<String, Error> {
        self.managing.notify_one();
        self.release.notified().await;
        Ok("https://billing.example.test/portal".into())
    }

    async fn person_deleting(&self, person: PersonId) -> Result<(), Error> {
        if let Some(started) = &self.teardown_started {
            started.notify_one();
            self.release.notified().await;
        }
        if self.refuses_teardown {
            return Err(Error::Internal);
        }
        self.deleting.lock().unwrap().push(person);
        Ok(())
    }

    async fn notify(&self, _headers: &[(String, String)], _body: &str) -> Result<(), Error> {
        Ok(())
    }
}

/// Slow providers leave room for normal queries and reject an account's second action across instances.
#[sqlx::test(migrations = "./migrations")]
async fn slow_billing_is_bounded_before_it_exhausts_the_pool(pool: PgPool) {
    let (first, second, third) = (
        person(&pool, "first").await,
        person(&pool, "second").await,
        person(&pool, "third").await,
    );
    let billing = Arc::new(SlowBilling::default());
    let a = auth(&pool).with_billing(billing.clone());
    let replica = auth(&pool).with_billing(billing.clone());
    let back = "https://app.example.test";
    let changing = tokio::spawn({
        let a = a.clone();
        async move {
            let payer = telmoni_types::dto::Me {
                id: first,
                email: None,
                name: None,
                display_name: None,
                label: "Someone".into(),
            };
            a.change_plan(&payer, "test", back).await
        }
    });
    tokio::time::timeout(Duration::from_secs(3), billing.managing.notified())
        .await
        .unwrap();
    let duplicate =
        tokio::time::timeout(Duration::from_secs(1), replica.manage_billing(first, back))
            .await
            .unwrap();
    assert!(matches!(duplicate, Err(Error::Conflict(_))));
    let managing = tokio::spawn({
        let a = a.clone();
        async move { a.manage_billing(second, back).await }
    });
    tokio::time::timeout(Duration::from_secs(3), billing.managing.notified())
        .await
        .unwrap();
    let busy = tokio::time::timeout(Duration::from_secs(1), a.manage_billing(third, back))
        .await
        .unwrap();
    assert!(matches!(busy, Err(Error::Conflict(_))));
    let reads = tokio::time::timeout(Duration::from_secs(1), a.workspaces(first))
        .await
        .unwrap();
    assert!(reads.is_ok(), "reads go on");
    billing.release.notify_waiters();
    changing.await.unwrap().unwrap();
    managing.await.unwrap().unwrap();
}

/// A write's audit row, put in while its owner's account is deleted with it, does not deadlock.
#[sqlx::test(migrations = "./migrations")]
async fn a_deletion_waits_out_a_write_without_a_deadlock(pool: PgPool) {
    let (_, lab, ada, grace, _) = lab(&pool).await;
    let billing = Arc::new(SlowBilling {
        teardown_started: Some(tokio::sync::Notify::new()),
        ..Default::default()
    });
    let a = auth(&pool).with_billing(billing.clone());
    // A role change under way: the member's row changed, its audit row not yet in.
    let mut writing = pool.begin().await.unwrap();
    sqlx::query(
        "UPDATE workspace_members SET role = 'member' WHERE workspace_id = $1 AND person_id = $2",
    )
    .bind(lab.0)
    .bind(grace.0)
    .execute(&mut *writing)
    .await
    .unwrap();
    let deletion = tokio::spawn({
        let a = a.clone();
        async move {
            a.delete_account(
                ada,
                "",
                "delete",
                &telmoni_auth::test_support::deletion_phrases(&a, ada).await,
            )
            .await
        }
    });
    // Billing's teardown is under way; the write's audit row goes in now.
    tokio::time::timeout(
        Duration::from_secs(5),
        billing.teardown_started.as_ref().unwrap().notified(),
    )
    .await
    .expect("deletion should reach billing while the member is held");
    sqlx::query("SET LOCAL lock_timeout = '3s'")
        .execute(&mut *writing)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO audit_events (workspace_id, actor_label, action) VALUES ($1, 'grace', 'member.role_changed')",
    )
    .bind(lab.0)
    .execute(&mut *writing)
    .await
    .unwrap();
    writing.commit().await.unwrap();
    billing.release.notify_one();
    deletion.await.unwrap().unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM workspaces WHERE id = $1")
        .bind(lab.0)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// A deletion that cannot record leaving a workspace they are still in fails, and keeps them in it.
#[sqlx::test(migrations = "./migrations")]
async fn a_deletion_that_cannot_record_its_leaving_keeps_the_membership(pool: PgPool) {
    let (_, lab, _, grace, _) = lab(&pool).await;
    let billing = Arc::new(SlowBilling::default());
    let a = auth(&pool).with_billing(billing.clone());
    sqlx::query(
        "ALTER TABLE audit_events ADD CONSTRAINT test_sentinel
         CHECK (action <> 'member.account_deleted') NOT VALID",
    )
    .execute(&pool)
    .await
    .unwrap();
    let phrases = telmoni_auth::test_support::deletion_phrases(&a, grace).await;
    assert!(
        a.delete_account(grace, "", "delete", &phrases)
            .await
            .is_err()
    );
    assert_eq!(*billing.deleting.lock().unwrap(), [grace], "billing first");
    assert!(a.workspace(grace, lab).await.is_ok(), "nothing went");
}

/// A deletion that waited for a workspace's own deletion passes it over, and goes on.
#[sqlx::test(migrations = "./migrations")]
async fn a_deletion_racing_its_workspaces_deletion_passes_it_over(pool: PgPool) {
    let (a, lab, _, grace, _) = lab(&pool).await;
    let mut deleting = pool.begin().await.unwrap();
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
        .bind(lab.0)
        .execute(&mut *deleting)
        .await
        .unwrap();
    let leaving = tokio::spawn({
        let a = a.clone();
        async move {
            let phrases = telmoni_auth::test_support::deletion_phrases(&a, grace).await;
            a.delete_account(grace, "", "delete", &phrases).await
        }
    });
    blocked_on_lock(&pool, &mut deleting).await;
    deleting.commit().await.unwrap();
    leaving.await.unwrap().unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM persons WHERE id = $1")
        .bind(grace.0)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// Billing refusing to let an account go keeps its memberships elsewhere, their invitations, and records nothing.
#[sqlx::test(migrations = "./migrations")]
async fn a_billing_refusal_keeps_the_memberships_it_would_end(pool: PgPool) {
    let (_, lab, ada, grace, _) = lab(&pool).await;
    let billing = Arc::new(SlowBilling {
        refuses_teardown: true,
        ..SlowBilling::default()
    });
    let a = auth(&pool).with_billing(billing);
    a.create_invite(grace, lab, Role::Member, None)
        .await
        .unwrap();
    let phrases = telmoni_auth::test_support::deletion_phrases(&a, grace).await;
    assert_eq!(
        a.delete_account(grace, "", "delete", &phrases).await,
        Err(Error::Internal)
    );
    assert!(a.workspace(grace, lab).await.is_ok());
    let members = a.members(ada, lab, "", 100).await.unwrap();
    assert_eq!(members.invites.len(), 1);
    assert!(
        !actions(&a, ada, lab)
            .await
            .contains(&"member.account_deleted".to_owned())
    );
}

/// While billing lets an account go, the workspaces its person only belongs to wait for nothing.
#[sqlx::test(migrations = "./migrations")]
async fn a_deletion_waiting_on_billing_holds_nothing_in_others_workspaces(pool: PgPool) {
    let (_, lab, ada, grace, _) = lab(&pool).await;
    let billing = Arc::new(SlowBilling {
        teardown_started: Some(tokio::sync::Notify::new()),
        ..SlowBilling::default()
    });
    let a = auth(&pool).with_billing(billing.clone());
    let phrases = telmoni_auth::test_support::deletion_phrases(&a, grace).await;
    let leaving = tokio::spawn({
        let a = a.clone();
        async move { a.delete_account(grace, "", "delete", &phrases).await }
    });
    billing.teardown_started.as_ref().unwrap().notified().await;
    tokio::time::timeout(
        Duration::from_secs(5),
        a.rename_workspace(ada, lab, "Lab Moved"),
    )
    .await
    .expect("it is renamed without waiting")
    .unwrap();
    tokio::time::timeout(
        Duration::from_secs(5),
        a.delete_workspace(ada, lab, "delete Lab Moved"),
    )
    .await
    .expect("it is deleted without waiting")
    .unwrap();
    billing.release.notify_one();
    leaving.await.unwrap().unwrap();
    assert_eq!(*billing.deleting.lock().unwrap(), [grace]);
}

/// A home chosen as its workspace is deleted finds it gone, and says so plainly.
#[sqlx::test(migrations = "./migrations")]
async fn a_home_chosen_as_its_workspace_goes_is_not_found(pool: PgPool) {
    let (a, lab, _, grace, _) = lab(&pool).await;
    let mut deleting = pool.begin().await.unwrap();
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
        .bind(lab.0)
        .execute(&mut *deleting)
        .await
        .unwrap();
    let choosing = tokio::spawn({
        let a = a.clone();
        async move { a.set_home_workspace(grace, Some(lab)).await }
    });
    blocked_on_lock(&pool, &mut deleting).await;
    deleting.commit().await.unwrap();
    assert_eq!(choosing.await.unwrap(), Err(Error::NotFound));
}

/// A deletion that fails once billing has closed says so in the log, by the person's id.
#[sqlx::test(migrations = "./migrations")]
async fn a_deletion_failing_after_billing_is_logged(pool: PgPool) {
    let capture = telmoni_log::test_support::Capture::start();
    let (_, lab, _, grace, _) = lab(&pool).await;
    let billing = Arc::new(SlowBilling::default());
    let a = auth(&pool).with_billing(billing.clone());
    sqlx::raw_sql(
        "CREATE FUNCTION public.test_refuse() RETURNS trigger LANGUAGE plpgsql AS
           $$ BEGIN RAISE EXCEPTION 'refused'; END $$;
         CREATE TRIGGER test_refuse BEFORE DELETE ON persons
           FOR EACH ROW EXECUTE FUNCTION public.test_refuse();",
    )
    .execute(&pool)
    .await
    .unwrap();
    let phrases = telmoni_auth::test_support::deletion_phrases(&a, grace).await;
    assert_eq!(
        a.delete_account(grace, "", "delete", &phrases).await,
        Err(Error::Internal)
    );
    assert_eq!(*billing.deleting.lock().unwrap(), [grace]);
    let logs = capture.text();
    let line = logs
        .lines()
        .find(|line| line.contains("account.deletion_failed_after_billing"))
        .unwrap_or_else(|| panic!("{logs}"));
    assert!(
        line.contains("WARN") && line.contains(&grace.to_string()),
        "{line}"
    );
    assert!(a.workspace(grace, lab).await.is_ok(), "the account stays");
}

/// A change that waited for its workspace's deletion finds it gone, and says so plainly.
#[sqlx::test(migrations = "./migrations")]
async fn a_change_that_loses_to_its_workspaces_deletion_is_not_found(pool: PgPool) {
    let (a, lab, _, grace, linus) = lab(&pool).await;
    let mut deleting = pool.begin().await.unwrap();
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
        .bind(lab.0)
        .execute(&mut *deleting)
        .await
        .unwrap();
    let removing = tokio::spawn({
        let a = a.clone();
        async move { a.remove_member(grace, lab, linus).await }
    });
    blocked_on_lock(&pool, &mut deleting).await;
    deleting.commit().await.unwrap();
    assert_eq!(removing.await.unwrap(), Err(Error::NotFound));
}

/// Billing is told of each account as it goes, whatever it owned.
#[sqlx::test(migrations = "./migrations")]
async fn deleting_an_account_tells_billing_whose_it_was(pool: PgPool) {
    let (_, _, ada, grace, _) = lab(&pool).await;
    let billing = Arc::new(SlowBilling::default());
    let a = auth(&pool).with_billing(billing.clone());
    for (leaving, told) in [(grace, vec![grace]), (ada, vec![grace, ada])] {
        a.delete_account(
            leaving,
            "",
            "delete",
            &telmoni_auth::test_support::deletion_phrases(&a, leaving).await,
        )
        .await
        .unwrap();
        assert_eq!(*billing.deleting.lock().unwrap(), told);
    }
}

/// Billing refusing to let an account go keeps it, and what it owns.
#[sqlx::test(migrations = "./migrations")]
async fn a_billing_refusal_keeps_the_account_and_what_it_owns(pool: PgPool) {
    let (_, lab, ada, _, _) = lab(&pool).await;
    let billing = Arc::new(SlowBilling {
        refuses_teardown: true,
        ..SlowBilling::default()
    });
    let a = auth(&pool).with_billing(billing);
    assert!(matches!(
        a.delete_account(
            ada,
            "",
            "delete",
            &telmoni_auth::test_support::deletion_phrases(&a, ada).await
        )
        .await,
        Err(Error::Internal)
    ));
    assert!(a.workspace(ada, lab).await.is_ok());
}

/// A workspace whose every write is restricted is still read, and takes none: no rename, invitation, promotion or joining.
#[sqlx::test(migrations = "./migrations")]
async fn a_restricted_workspace_is_read_and_takes_no_write(pool: PgPool) {
    let (a, lab, ada, _, linus) = lab(&pool).await;
    let invitation = a.create_invite(ada, lab, Role::Member, None).await.unwrap();
    let newcomer = person(&pool, "newcomer").await;
    let restricted = Auth::new(pool, None, Arc::new(ReadOnly));
    assert_eq!(
        restricted
            .members(ada, lab, "", ALL)
            .await
            .unwrap()
            .members
            .total,
        3
    );
    assert!(restricted.audit_log(ada, lab, Some(10)).await.is_ok());
    let refused = Error::Forbidden("Writes are restricted.".into());
    assert_eq!(
        restricted
            .rename_workspace(ada, lab, "The Lab")
            .await
            .unwrap_err(),
        refused
    );
    assert_eq!(
        restricted
            .create_invite(ada, lab, Role::Member, None)
            .await
            .unwrap_err(),
        refused
    );
    assert_eq!(
        restricted
            .change_role(ada, lab, linus, Role::Admin)
            .await
            .unwrap_err(),
        refused
    );
    assert_eq!(
        restricted
            .accept_invite(newcomer, &invitation)
            .await
            .unwrap_err(),
        refused
    );
    assert_eq!(a.workspace(ada, lab).await.unwrap().name, "Lab");
    assert_eq!(a.workspace(linus, lab).await.unwrap().role, Role::Member);
    assert_eq!(
        a.workspace(newcomer, lab).await.unwrap_err(),
        Error::NotFound
    );
}

/// A restricted workspace takes no memory change or evaluation record, a
/// change sent before included, and records nothing of the attempt; what
/// is there is still read.
#[sqlx::test(migrations = "./migrations")]
async fn a_restricted_workspace_takes_no_memory_or_record_and_reads_them(pool: PgPool) {
    let (a, lab, _, _, linus) = lab(&pool).await;
    let id = MemoryId::generate();
    let first = remembered(id, 0, "Use pnpm.");
    a.write_memory(linus, lab, &first, Stale::Keep)
        .await
        .unwrap();
    let restricted = Auth::new(pool.clone(), None, Arc::new(ReadOnly));
    let refused = Error::Forbidden("Writes are restricted.".into());
    for change in [&remembered(id, 1, "Use npm."), &first] {
        assert_eq!(
            restricted
                .write_memory(linus, lab, change, Stale::Keep)
                .await
                .unwrap_err(),
            refused
        );
    }
    assert_eq!(
        restricted
            .edit_memory(
                linus,
                lab,
                id,
                (1, RequestId::generate()),
                MemoryEdit::Retire
            )
            .await
            .unwrap_err(),
        refused
    );
    assert_eq!(
        restricted
            .record_evaluation(linus, lab, &evaluated())
            .await
            .unwrap_err(),
        refused
    );
    let read = restricted.memories_since(linus, lab, 0).await.unwrap();
    assert_eq!(read.items.len(), 1);
    assert_eq!(read.items[0].head.version, 1);
    assert!(
        restricted
            .evaluations(linus, lab)
            .await
            .unwrap()
            .0
            .is_empty()
    );
    let (versions, records, events): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM memory_versions), (SELECT count(*) FROM evaluations),
                (SELECT count(*) FROM audit_events WHERE action IN ('memory.changed',
                    'memory.retired', 'evaluation.recorded'))",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((versions, records, events), (1, 0, 0));
}

/// A workspace whose every write is restricted still lets its owner demote an admin.
#[sqlx::test(migrations = "./migrations")]
async fn a_restricted_workspace_can_demote_an_admin(pool: PgPool) {
    let (_, lab, ada, grace, _) = lab(&pool).await;
    let restricted = Auth::new(pool, None, Arc::new(ReadOnly));
    restricted
        .change_role(ada, lab, grace, Role::Member)
        .await
        .unwrap();
    assert_eq!(
        restricted.workspace(grace, lab).await.unwrap().role,
        Role::Member
    );
}

/// A workspace whose every write is restricted is still deleted by its owner.
#[sqlx::test(migrations = "./migrations")]
async fn a_restricted_workspace_is_deleted_by_its_owner(pool: PgPool) {
    let (_, lab, ada, _, _) = lab(&pool).await;
    let restricted = Auth::new(pool, None, Arc::new(ReadOnly));
    restricted
        .delete_workspace(ada, lab, "delete Lab")
        .await
        .unwrap();
    assert_eq!(
        restricted.workspace(ada, lab).await.unwrap_err(),
        Error::NotFound
    );
}

/// A workspace whose every write is restricted still revokes an invitation,
/// lets a member leave, lets its addressee decline one, and lets a member
/// delete their account.
#[sqlx::test(migrations = "./migrations")]
async fn a_restricted_workspace_still_ends_access(pool: PgPool) {
    let (a, lab, ada, grace, linus) = lab(&pool).await;
    a.create_invite(ada, lab, Role::Member, None).await.unwrap();
    let invited = person(&pool, "invited").await;
    a.create_invite(ada, lab, Role::Member, Some("invited@example.com"))
        .await
        .unwrap();
    let restricted = Auth::new(pool.clone(), None, Arc::new(ReadOnly));
    let incoming = restricted.my_invites(invited).await.unwrap();
    restricted
        .decline_my_invite(invited, incoming[0].id)
        .await
        .unwrap();
    assert!(restricted.my_invites(invited).await.unwrap().is_empty());
    restricted
        .delete_account(grace, "", "delete", &Default::default())
        .await
        .unwrap();
    assert_eq!(
        restricted.workspace(grace, lab).await.unwrap_err(),
        Error::NotFound
    );
    let members = restricted.members(ada, lab, "", 100).await.unwrap();
    restricted
        .revoke_invite(ada, lab, members.invites[0].id)
        .await
        .unwrap();
    restricted.remove_member(linus, lab, linus).await.unwrap();
    let members = restricted.members(ada, lab, "", 100).await.unwrap();
    assert!(members.invites.is_empty());
    assert_eq!(
        restricted.workspace(linus, lab).await.unwrap_err(),
        Error::NotFound
    );
}

/// A deleted workspace's id stays in the security log, whether it went alone or with its owner's account.
#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_workspace_leaves_its_id_in_the_security_log(pool: PgPool) {
    let capture = telmoni_log::test_support::Capture::start();
    let (a, lab, ada, _, _) = lab(&pool).await;
    let ops = a.create_workspace(ada, "Ops").await.unwrap().id;
    a.delete_workspace(ada, lab, "delete Lab").await.unwrap();
    a.delete_account(
        ada,
        "",
        "delete",
        &telmoni_auth::test_support::deletion_phrases(&a, ada).await,
    )
    .await
    .unwrap();
    let logs = capture.text();
    for id in [lab, ops] {
        assert!(
            logs.lines().any(
                |line| line.starts_with("level=INFO target=telmoni_security ")
                    && line.contains("event=\"workspace.deleted\"")
                    && line.contains(&format!("workspace_id={id} "))
            ),
            "{id}: {logs}"
        );
    }
}

/// A home chosen while its membership is being removed does not outlive it: their next change drops it.
#[sqlx::test(migrations = "./migrations")]
async fn a_home_chosen_during_its_removal_is_dropped_by_the_next_change(pool: PgPool) {
    let (a, lab, ada, grace, _) = lab(&pool).await;
    let mut removing = a.scoped(Some(ada)).await.unwrap();
    sqlx::query("DELETE FROM workspace_members WHERE person_id = $1")
        .bind(grace.0)
        .execute(&mut *removing)
        .await
        .unwrap();
    a.set_home_workspace(grace, Some(lab)).await.unwrap();
    removing.commit().await.unwrap();
    assert_eq!(a.home_workspace(grace).await.unwrap(), None);
    a.set_display_name(grace, "Rear Admiral").await.unwrap();
    assert_eq!(stored_home(&pool, grace).await, None);
}

/// The home as stored, past what the reads leave out.
async fn stored_home(pool: &PgPool, person: PersonId) -> Option<Uuid> {
    sqlx::query_scalar("SELECT home_workspace_id FROM persons WHERE id = $1")
        .bind(person.0)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// A key check holding the person's row, as any row naming them takes, does not keep their home.
#[sqlx::test(migrations = "./migrations")]
async fn a_key_check_on_the_persons_row_does_not_keep_their_home(pool: PgPool) {
    let (a, lab, ada, grace, _) = lab(&pool).await;
    a.set_home_workspace(grace, Some(lab)).await.unwrap();
    let mut checking = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM persons WHERE id = $1 FOR KEY SHARE")
        .bind(grace.0)
        .execute(&mut *checking)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), a.remove_member(ada, lab, grace))
        .await
        .expect("the removal does not wait for a key check")
        .unwrap();
    checking.rollback().await.unwrap();
    assert_eq!(stored_home(&pool, grace).await, None);
}

/// Ending a membership never waits on its person's row, which another request may hold.
#[sqlx::test(migrations = "./migrations")]
async fn ending_a_membership_never_waits_on_its_persons_row(pool: PgPool) {
    let (a, lab, ada, grace, _) = lab(&pool).await;
    a.set_home_workspace(grace, Some(lab)).await.unwrap();
    let mut held = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM persons WHERE id = $1 FOR SHARE")
        .bind(grace.0)
        .execute(&mut *held)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), a.remove_member(ada, lab, grace))
        .await
        .expect("the removal does not wait for the held row")
        .unwrap();
    held.rollback().await.unwrap();
    assert_eq!(a.home_workspace(grace).await.unwrap(), None);
    a.set_display_name(grace, "Rear Admiral").await.unwrap();
}

/// Accepting an addressed invitation holds the verified address through commit.
#[sqlx::test(migrations = "./migrations")]
async fn addressed_acceptance_holds_the_verified_person(pool: PgPool) {
    let (a, lab, ada, _, _) = lab(&pool).await;
    let recipient = person(&pool, "recipient").await;
    a.create_invite(ada, lab, Role::Member, Some("recipient@example.com"))
        .await
        .unwrap();
    let invite = a.my_invites(recipient).await.unwrap().remove(0);
    let mut tx = a.scoped(Some(recipient)).await.unwrap();
    sqlx::query("SELECT app.accept_my_invite($1)")
        .bind(invite.id.0)
        .execute(&mut *tx)
        .await
        .unwrap();
    let update = sqlx::query("SELECT id FROM persons WHERE id = $1 FOR NO KEY UPDATE NOWAIT")
        .bind(recipient.0)
        .execute(&pool)
        .await;
    assert_eq!(
        update
            .err()
            .and_then(|e| e.as_database_error()?.code().map(|c| c.into_owned())),
        Some("55P03".into())
    );
}

/// A founding form sent again founds nothing more and answers what it founded.
#[sqlx::test(migrations = "./migrations")]
async fn a_form_sent_again_makes_nothing_twice(pool: PgPool) {
    use telmoni_types::RequestId;
    let (a, _, ada, _, _) = lab(&pool).await;
    let request = RequestId::generate();
    let (first, second) = tokio::join!(
        a.create_workspace_once(ada, "Twice", request),
        a.create_workspace_once(ada, "Twice", request),
    );
    assert_eq!(first.unwrap().id, second.unwrap().id);
}

/// Lets account deletions through billing only two at once.
struct Together(tokio::sync::Barrier);

#[async_trait::async_trait]
impl telmoni_auth::Billing for Together {
    async fn status(&self, _: PersonId) -> Result<telmoni_auth::BillingStatus, Error> {
        Err(Error::NotFound)
    }
    async fn change_plan(
        &self,
        _: &telmoni_types::dto::Me,
        _: &str,
        _: &str,
    ) -> Result<String, Error> {
        Err(Error::NotFound)
    }
    async fn manage(&self, _: PersonId, _: &str) -> Result<String, Error> {
        Err(Error::NotFound)
    }
    async fn person_deleting(&self, _: PersonId) -> Result<(), Error> {
        self.0.wait().await;
        Ok(())
    }
    async fn notify(&self, _: &[(String, String)], _: &str) -> Result<(), Error> {
        Ok(())
    }
}

/// Two accounts, each in the other's workspace, ending at the same moment end one after the other: no deadlock.
#[sqlx::test(migrations = "./migrations")]
async fn accounts_in_each_others_workspaces_end_together(pool: PgPool) {
    let (_, _, ada, grace, _) = lab(&pool).await;
    let a = auth(&pool).with_billing(Arc::new(Together(tokio::sync::Barrier::new(2))));
    let graces = a.create_workspace(grace, "Grace Co").await.unwrap();
    telmoni_auth::test_support::join(&pool, graces.id, ada, Role::Member).await;
    let end = |who| {
        let a = a.clone();
        async move {
            let phrases = telmoni_auth::test_support::deletion_phrases(&a, who).await;
            a.delete_account(who, "", "delete", &phrases).await
        }
    };
    let (first, second) = tokio::join!(end(ada), end(grace));
    assert!(first.is_ok() && second.is_ok(), "{first:?} {second:?}");
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM workspaces")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}
