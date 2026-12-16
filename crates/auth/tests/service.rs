//! The service against a real Postgres. `#[sqlx::test]` gives every test its
//! own empty database with the migrations applied, so they cannot disturb each
//! other or the dev data. Needs `cargo xtask db` and DATABASE_URL.

use std::{slice, sync::Arc};

use async_trait::async_trait;
use sqlx::PgPool;
use telmoni_auth::service::{LISTED, MemoryEdit, STALE_FORM, Stale, Verdict};
use telmoni_auth::test_support::{
    auth, blocked_on_lock, blocked_waiters, evaluated, join, lab, lock_person, logged,
    memory_tally, person, remembered, repeatable_pool,
};
use telmoni_auth::{Auth, Entitlements, NoLimits};
use telmoni_types::{
    Error, MemoryId, PersonId, RequestId, Role, TokenHash, WorkspaceId,
    evaluation::{AgentTally, KindTally},
    memory::{self, Audience, Outcome, Source, Standing, State},
};

struct VerifiedIdentity {
    name: Option<String>,
    email: Option<String>,
    verified: bool,
}

#[async_trait]
impl telmoni_auth_provider::SignIn for VerifiedIdentity {
    fn authorize_url(
        &self,
        attempt: &telmoni_auth_provider::Attempt,
        _: telmoni_auth_provider::Screen,
        _: Option<&str>,
    ) -> Result<String, Error> {
        Ok(format!("https://provider.test/?state={}", attempt.state))
    }

    async fn finish(
        &self,
        code: String,
        _: &telmoni_auth_provider::Attempt,
    ) -> Result<telmoni_auth_provider::Identity, Error> {
        Ok(telmoni_auth_provider::Identity {
            issuer: "provider.test".into(),
            subject: code,
            email: self
                .email
                .clone()
                .map(|address| telmoni_auth_provider::Email::new(address, self.verified)),
            name: self.name.clone(),
            provider_session: None,
        })
    }
}

fn signing_in(pool: &PgPool, email: Option<&str>, verified: bool, signups: bool) -> Auth {
    signing_in_with_name(pool, email, verified, Some("An unrelated display name"))
        .with_signups(signups)
}

fn signing_in_with_name(
    pool: &PgPool,
    email: Option<&str>,
    verified: bool,
    name: Option<&str>,
) -> Auth {
    Auth::new(
        pool.clone(),
        Some(Arc::new(VerifiedIdentity {
            name: name.map(str::to_owned),
            email: email.map(str::to_owned),
            verified,
        })),
        Arc::new(NoLimits),
    )
}

async fn login(a: &Auth, subject: &str) -> Result<PersonId, Error> {
    let start = a
        .begin_login(telmoni_auth_provider::Screen::SignUp, None)
        .await?;
    a.finish_login(&start.state, &start.state, subject.into())
        .await
        .map(|admitted| admitted.person)
}

/// Sign-in stores only visible provider names and preserves the person's chosen label across updates.
#[sqlx::test(migrations = "./migrations")]
async fn a_returning_persons_provider_name_and_chosen_label(pool: PgPool) {
    use std::time::{Duration, SystemTime};

    let email = "label@example.com";
    let sign_in = async |name: &str| {
        let a = signing_in_with_name(&pool, Some(email), true, Some(name));
        login(&a, "same-subject").await.unwrap()
    };
    let who = sign_in("\u{200d}").await;
    let a = auth(&pool);
    let session = TokenHash::from([5; 32]);
    let expires = SystemTime::now() + Duration::from_secs(3600);
    a.record_session(who, session, expires, None, None, None)
        .await
        .unwrap();
    let check = async |name: Option<&str>, chosen: Option<&str>, label: &str| {
        let stored: Option<String> = sqlx::query_scalar("SELECT name FROM persons WHERE id = $1")
            .bind(who.0)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored.as_deref(), name);
        let me = a.person(Some(session)).await.unwrap().unwrap();
        assert_eq!(me.name.as_deref(), name);
        assert_eq!(me.display_name.as_deref(), chosen);
        assert_eq!(me.label, label);
    };
    check(None, None, email).await;

    let last_visible = format!("{}界", "\u{200d}".repeat(119));
    let raw = format!("\u{202e} {last_visible}tail");
    assert_eq!(sign_in(&raw).await, who);
    check(Some(&last_visible), None, &last_visible).await;

    a.set_display_name(who, "Chosen").await.unwrap();
    let past_limit = format!("{}界", "\u{200d}".repeat(120));
    assert_eq!(sign_in(&past_limit).await, who);
    check(None, Some("Chosen"), "Chosen").await;

    assert_eq!(sign_in("می\u{200c}خواهم").await, who);
    check(Some("می\u{200c}خواهم"), Some("Chosen"), "Chosen").await;
    a.set_display_name(who, "").await.unwrap();
    check(Some("می\u{200c}خواهم"), None, "می\u{200c}خواهم").await;
}

/// A callback for a sign-in another browser began is refused before the
/// attempt is spent or the provider asked; the browser that began it still
/// finishes it.
#[sqlx::test(migrations = "./migrations")]
async fn a_sign_in_finishes_only_in_the_browser_that_began_it(pool: PgPool) {
    let a = signing_in(&pool, Some("began@example.com"), true, true);
    let start = a
        .begin_login(telmoni_auth_provider::Screen::SignIn, None)
        .await
        .unwrap();
    let elsewhere = a
        .begin_login(telmoni_auth_provider::Screen::SignIn, None)
        .await
        .unwrap();
    for refused in [
        a.finish_login(&elsewhere.state, &start.state, "subject".into())
            .await
            .map(|_| ()),
        a.cancel_login(&elsewhere.state, &start.state).await,
    ] {
        assert!(
            matches!(refused, Err(Error::Forbidden(ref why)) if why.contains("not started in this browser")),
            "{refused:?}"
        );
    }
    let admitted = a
        .finish_login(&start.state, &start.state, "subject".into())
        .await
        .unwrap();
    assert_eq!(a.workspaces(admitted.person).await.unwrap(), vec![]);
}

/// Keep attempted revocations so refusals can prove best-effort cleanup.
struct Ending {
    identity: VerifiedIdentity,
    ended: std::sync::Mutex<Vec<String>>,
    pool: PgPool,
    fails: bool,
}

#[async_trait]
impl telmoni_auth_provider::SignIn for Ending {
    fn authorize_url(
        &self,
        attempt: &telmoni_auth_provider::Attempt,
        screen: telmoni_auth_provider::Screen,
        hint: Option<&str>,
    ) -> Result<String, Error> {
        self.identity.authorize_url(attempt, screen, hint)
    }

    async fn finish(
        &self,
        code: String,
        attempt: &telmoni_auth_provider::Attempt,
    ) -> Result<telmoni_auth_provider::Identity, Error> {
        let remote = format!("remote-{code}");
        Ok(telmoni_auth_provider::Identity {
            provider_session: Some(remote),
            ..self.identity.finish(code, attempt).await?
        })
    }

    async fn revoke_session(&self, remote: &str) -> Result<(), Error> {
        // One connection: admission must release its transaction before this call.
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            sqlx::query("SELECT 1").execute(&self.pool),
        )
        .await
        .expect("admission kept its transaction during revocation")
        .unwrap();
        self.ended.lock().unwrap().push(remote.to_owned());
        if self.fails {
            Err(Error::Internal)
        } else {
            Ok(())
        }
    }
}

/// Refusing someone the provider has signed in ends that provider session, so
/// "Try again" can pick another account; admitting them keeps it.
#[sqlx::test(migrations = "./migrations")]
async fn a_refused_sign_in_ends_the_providers_session(pool: PgPool) {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await
        .unwrap();
    let holder = signing_in(&pool, Some("held@example.com"), true, true);
    login(&holder, "holder").await.unwrap();
    for (email, verified, signups, subject) in [
        (None, true, true, "unusable"),
        (Some("new@example.com"), false, true, "unverified"),
        (Some("held@example.com"), true, true, "taken"),
        (Some("new@example.com"), true, false, "closed"),
        (Some("welcome@example.com"), true, true, "admitted"),
    ] {
        for fails in [false, true] {
            let provider = Arc::new(Ending {
                identity: VerifiedIdentity {
                    name: None,
                    email: email.map(str::to_owned),
                    verified,
                },
                ended: std::sync::Mutex::default(),
                pool: pool.clone(),
                fails,
            });
            let a = Auth::new(pool.clone(), Some(provider.clone()), Arc::new(NoLimits))
                .with_signups(signups);
            let signed_in = login(&a, subject).await;
            let ended = provider.ended.lock().unwrap().clone();
            if subject == "admitted" {
                assert!(signed_in.is_ok());
                assert!(ended.is_empty(), "an admitted sign-in keeps its session");
            } else {
                assert!(matches!(signed_in, Err(Error::Forbidden(_))), "{subject}");
                assert_eq!(ended, [format!("remote-{subject}")], "{subject}");
            }
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn existing_identities_cannot_take_another_accounts_address(pool: PgPool) {
    let original = signing_in(&pool, Some("original@example.com"), true, true);
    let person = login(&original, "person").await.unwrap();
    let held = signing_in(&pool, Some("held@example.com"), true, true);
    let holder = login(&held, "holder").await.unwrap();

    assert!(matches!(
        login(&held, "person").await,
        Err(Error::Forbidden(_))
    ));
    let email: String = sqlx::query_scalar("SELECT email FROM persons WHERE id = $1")
        .bind(person.0)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(email, "original@example.com");
    assert_eq!(login(&held, "holder").await.unwrap(), holder);

    let changed = signing_in(&pool, Some("free@example.com"), true, false);
    assert_eq!(login(&changed, "person").await.unwrap(), person);
    assert_eq!(login(&changed, "person").await.unwrap(), person);
    let email: String = sqlx::query_scalar("SELECT email FROM persons WHERE id = $1")
        .bind(person.0)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(email, "free@example.com");
}

#[sqlx::test(migrations = "./migrations")]
async fn concurrent_email_changes_cannot_claim_the_same_address(pool: PgPool) {
    login(
        &signing_in(&pool, Some("first@example.com"), true, true),
        "first",
    )
    .await
    .unwrap();
    login(
        &signing_in(&pool, Some("second@example.com"), true, true),
        "second",
    )
    .await
    .unwrap();
    let changed = signing_in(&pool, Some("shared@example.com"), true, true);
    let (first, second) = tokio::join!(login(&changed, "first"), login(&changed, "second"));
    assert_eq!(usize::from(first.is_ok()) + usize::from(second.is_ok()), 1);
    assert!(matches!(
        first.err().or_else(|| second.err()),
        Some(Error::Forbidden(_))
    ));
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM persons WHERE email = 'shared@example.com'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
}

/// The database enforces address uniqueness even for writes outside sign-in.
#[sqlx::test(migrations = "./migrations")]
async fn stored_addresses_are_unique_regardless_of_case(pool: PgPool) {
    person(&pool, "first").await;
    let other = person(&pool, "other").await;
    let error = sqlx::query("UPDATE persons SET email = 'FIRST@example.com' WHERE id = $1")
        .bind(other.0)
        .execute(&pool)
        .await
        .unwrap_err();
    assert_eq!(
        error.as_database_error().and_then(|db| db.constraint()),
        Some("persons_email_idx")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn initialization_uses_the_email_and_is_repeatable(pool: PgPool) {
    let a = signing_in(&pool, Some(" Alex+test@Example.com "), true, true);
    let who = login(&a, "subject").await.unwrap();
    a.initialize_person(who).await.unwrap();
    let again = login(&a, "subject").await.unwrap();
    a.initialize_person(again).await.unwrap();
    assert_eq!(who, again);
    let workspaces = a.workspaces(who).await.unwrap();
    assert_eq!(workspaces.len(), 1);
    let workspace = &workspaces[0];
    assert_eq!((&*workspace.name, workspace.role), ("alex", Role::Owner));
    assert!(workspace.is_default, "the one made with the account");
    let (_, log) = a.audit_log(who, workspace.id, None).await.unwrap();
    let events = log.events().unwrap();
    assert_eq!(events.len(), 2);
    assert!(
        events
            .iter()
            .any(|e| e.action.as_str() == "workspace.created" && e.detail == "auto_provision")
    );
    assert!(
        events
            .iter()
            .any(|e| e.action.as_str() == "member.created" && e.detail == "owner")
    );
}

/// Both transactions reach the person's lock before either can commit.
async fn concurrent_replays<F: Future>(
    pool: &PgPool,
    who: PersonId,
    call: impl Fn(Auth) -> F,
) -> [F::Output; 2] {
    let requests = repeatable_pool(pool);
    let a = auth(&requests);
    let mut held = pool.begin().await.unwrap();
    lock_person(&mut held, who).await;
    let (first, second, ()) = tokio::join!(call(a.clone()), call(a), async {
        blocked_waiters(pool, &mut held, 2).await;
        held.commit().await.unwrap();
    });
    requests.close().await;
    [first, second]
}

/// Concurrent first visits under a repeatable-read default create one owned workspace and its audit pair.
#[sqlx::test(migrations = "./migrations")]
async fn simultaneous_first_visits_found_one_workspace(pool: PgPool) {
    let who = person(&pool, "first").await;
    for result in concurrent_replays(
        &pool,
        who,
        |a| async move { a.initialize_person(who).await },
    )
    .await
    {
        result.unwrap();
    }
    let a = auth(&pool);
    let owned = a.workspaces(who).await.unwrap();
    assert_eq!(owned.len(), 1);
    assert_eq!(owned[0].role, Role::Owner);
    let counts: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM workspaces), (SELECT count(*) FROM workspace_members),
                count(*) FILTER (WHERE action = 'workspace.created' AND detail = 'auto_provision'),
                count(*) FILTER (WHERE action = 'member.created' AND detail = 'owner')
         FROM audit_events WHERE workspace_id = $1 AND actor_id = $2",
    )
    .bind(owned[0].id.0)
    .bind(who.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 1, 1, 1));
}

/// Racing submissions under a repeatable-read default return one usable invitation and record one admission.
#[sqlx::test(migrations = "./migrations")]
async fn simultaneous_invitation_replays_issue_one_token(pool: PgPool) {
    let a = auth(&pool);
    let who = person(&pool, "owner").await;
    let workspace = a.create_workspace(who, "Lab").await.unwrap().id;
    let request = telmoni_types::RequestId::generate();
    let results = concurrent_replays(&pool, who, |a| async move {
        a.create_invite_once(who, workspace, Role::Member, None, request)
            .await
    })
    .await;
    let issued: Vec<_> = results
        .into_iter()
        .filter_map(telmoni_auth::test_support::made)
        .collect();
    assert_eq!(issued.len(), 1);
    let preview = a.invite_preview(who, &issued[0].token).await.unwrap();
    assert_eq!(preview.workspace_id, workspace);
    assert_eq!(preview.role, Role::Member);
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM invites), (SELECT count(*) FROM invitation_usage),
                count(*) FROM audit_events WHERE workspace_id = $1 AND action = 'member.invited'",
    )
    .bind(workspace.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 1, 1));
}

#[sqlx::test(migrations = "./migrations")]
async fn concurrent_initialization_needs_only_one_connection(pool: PgPool) {
    for connections in [1, 4] {
        let who = person(&pool, &format!("concurrent{connections}")).await;
        let small = sqlx::postgres::PgPoolOptions::new()
            .max_connections(connections)
            .connect_with((*pool.connect_options()).clone())
            .await
            .unwrap();
        let a = auth(&small);
        let mut tasks = Vec::new();
        for _ in 0..6 {
            let a = a.clone();
            tasks.push(tokio::spawn(async move { a.initialize_person(who).await }));
        }
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            for task in tasks {
                task.await.unwrap().unwrap();
            }
        })
        .await
        .expect("initialization must not starve the pool");
        assert_eq!(a.workspaces(who).await.unwrap().len(), 1);
        small.close().await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_name_taken_while_a_founding_waits_is_still_given(pool: PgPool) {
    let a = auth(&pool);
    let who = person(&pool, "racer").await;
    let other = person(&pool, "other").await;
    let mut held = pool.begin().await.unwrap();
    lock_person(&mut held, who).await;
    let pending = tokio::spawn({
        let a = a.clone();
        async move { a.initialize_person(who).await }
    });
    blocked_on_lock(&pool, &mut held).await;
    a.create_workspace(other, "racer").await.unwrap();
    held.commit().await.unwrap();
    pending.await.unwrap().unwrap();
    let workspaces = a.workspaces(who).await.unwrap();
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0].name, "racer", "no name is reserved");
}

#[sqlx::test(migrations = "./migrations")]
async fn initialization_needs_a_verified_email_and_does_not_resurrect_deleted_people(pool: PgPool) {
    let who = person(&pool, "leaving").await;
    let a = auth(&pool);
    a.initialize_person(who).await.unwrap();
    sqlx::query("UPDATE persons SET email_verified = false WHERE id = $1")
        .bind(who.0)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        a.initialize_person(who).await,
        Err(Error::Forbidden(_))
    ));
    a.delete_account(
        who,
        "",
        "delete",
        &telmoni_auth::test_support::deletion_phrases(&a, who).await,
    )
    .await
    .unwrap();
    assert_eq!(a.initialize_person(who).await, Err(Error::Unauthenticated));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_failed_audit_rolls_back_the_workspace_and_ownership(pool: PgPool) {
    let who = person(&pool, "rollback").await;
    sqlx::raw_sql("CREATE FUNCTION refuse_audit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'synthetic audit failure'; END $$; CREATE TRIGGER refuse_audit BEFORE INSERT ON audit_events FOR EACH ROW EXECUTE FUNCTION refuse_audit();")
        .execute(&pool).await.unwrap();
    assert_eq!(
        auth(&pool).initialize_person(who).await,
        Err(Error::Internal)
    );
    let counts: (i64, i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM workspaces), (SELECT count(*) FROM workspace_members), (SELECT count(*) FROM audit_events)").fetch_one(&pool).await.unwrap();
    assert_eq!(counts, (0, 0, 0));
}

/// Belonging to someone else's workspace takes nothing from a person's own:
/// theirs is made on their first visit all the same, and only once.
#[sqlx::test(migrations = "./migrations")]
async fn every_account_gets_its_default_workspace_whatever_it_belongs_to(pool: PgPool) {
    let a = auth(&pool);
    let owner = person(&pool, "owner").await;
    let member = person(&pool, "member").await;
    let shared = a.create_workspace(owner, "Shared").await.unwrap();
    join(&pool, shared.id, member, Role::Member).await;
    a.initialize_person(member).await.unwrap();
    let theirs = a.workspaces(member).await.unwrap();
    assert_eq!(
        theirs
            .iter()
            .map(|w| (w.name.as_str(), w.role, w.is_default))
            .collect::<Vec<_>>(),
        [
            ("Shared", Role::Member, false),
            ("member", Role::Owner, true)
        ]
    );
    assert_eq!(
        a.workspace(owner, theirs[1].id).await,
        Err(Error::NotFound),
        "their own, and nobody else's"
    );
    a.remove_member(owner, shared.id, member).await.unwrap();
    a.initialize_person(member).await.unwrap();
    assert_eq!(a.workspaces(member).await.unwrap(), theirs[1..]);
    // One made by hand is no default, and takes no default's place.
    assert!(!shared.is_default);
    a.initialize_person(owner).await.unwrap();
    let defaults: i64 = sqlx::query_scalar("SELECT count(*) FROM workspaces WHERE is_default")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(defaults, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn provisioning_preserves_names_and_falls_back_to_untitled(pool: PgPool) {
    let a = auth(&pool);
    for (i, email, name) in [
        (0, "a@example.com".to_owned(), "a".to_owned()),
        (1, "李明+tag@example.com".into(), "李明".into()),
        (2, "alice+one@example.com".into(), "alice".into()),
        (3, "alice+two@example.com".into(), "alice".into()),
        (4, format!("{}@example.com", "é".repeat(90)), "é".repeat(80)),
        (5, "+tag@example.com".into(), "Untitled workspace".into()),
        // A listed word, disguised or not, is no name either.
        (6, "sh1t@example.com".into(), "Untitled workspace".into()),
        (
            7,
            "\u{ad}+tag@example.com".into(),
            "Untitled workspace".into(),
        ),
        (
            8,
            format!("{}x@example.com", "\u{3164}".repeat(80)),
            "Untitled workspace".into(),
        ),
    ] {
        let provider = signing_in(&pool, Some(&email), true, true);
        let id = login(&provider, &format!("name{i}")).await.unwrap();
        a.initialize_person(id).await.unwrap();
        let workspaces = a.workspaces(id).await.unwrap();
        assert_eq!(workspaces[0].name, name, "{i}");
    }
}

/// The database refuses a workspace with no name.
#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_cannot_be_nameless(pool: PgPool) {
    let who = person(&pool, "nameless").await;
    for name in ["", "   "] {
        let refused = sqlx::query(
            "INSERT INTO workspaces (id, name, created_by) VALUES (gen_random_uuid(), $1, $2)",
        )
        .bind(name)
        .bind(who.0)
        .execute(&pool)
        .await
        .unwrap_err();
        assert_eq!(
            refused.as_database_error().and_then(|db| db.constraint()),
            Some("workspaces_name_check"),
            "{name:?}"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn closed_workspace_signups_keep_accounts_and_invitations_available(pool: PgPool) {
    let a = auth(&pool);
    let owner = person(&pool, "owner").await;
    let guest = person(&pool, "guest").await;
    let workspace = a.create_workspace(owner, "Shared").await.unwrap();
    let token = a
        .create_invite(owner, workspace.id, Role::Member, Some("guest@example.com"))
        .await
        .unwrap();
    sqlx::query("INSERT INTO feature_flags (key, enabled) VALUES ('signup', false)")
        .execute(&pool)
        .await
        .unwrap();
    a.initialize_person(guest).await.unwrap();
    assert!(a.workspaces(guest).await.unwrap().is_empty());
    assert!(matches!(
        a.create_workspace(guest, "Denied").await,
        Err(Error::Forbidden(_))
    ));
    a.accept_invite(guest, &token).await.unwrap();
    assert_eq!(a.workspaces(guest).await.unwrap()[0].id, workspace.id);
}

#[sqlx::test(migrations = "./migrations")]
async fn signups_require_verified_email_and_never_link_by_address(pool: PgPool) {
    let unusable = "Your identity provider must share a valid email address.";
    let unverified = "Verify your email address to continue.";
    for (email, verified, reason) in [
        (None, true, unusable),
        (Some("bad@@example.com"), true, unusable),
        (Some("unverified@example.com"), false, unverified),
        (Some("bad@@example.com"), false, unverified),
    ] {
        assert_eq!(
            login(&signing_in(&pool, email, verified, true), "refused").await,
            Err(Error::Forbidden(reason.into()))
        );
    }
    let a = signing_in(&pool, Some("held@example.com"), true, true);
    let first = login(&a, "first").await.unwrap();
    assert!(matches!(
        login(&a, "second").await,
        Err(Error::Forbidden(_))
    ));
    assert_eq!(login(&a, "first").await.unwrap(), first);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM persons")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn closed_account_signups_admit_existing_people_and_invited_addresses(pool: PgPool) {
    let a = signing_in(&pool, Some("existing@example.com"), true, true);
    let existing = login(&a, "existing").await.unwrap();
    assert_eq!(
        login(
            &signing_in(&pool, Some("existing@example.com"), true, false),
            "existing"
        )
        .await
        .unwrap(),
        existing
    );
    let closed = signing_in(&pool, Some("invited@example.com"), true, false);
    assert!(matches!(
        login(&closed, "invited").await,
        Err(Error::Forbidden(_))
    ));
    let workspace = a.create_workspace(existing, "Inviter").await.unwrap();
    a.create_invite(
        existing,
        workspace.id,
        Role::Member,
        Some("invited@example.com"),
    )
    .await
    .unwrap();
    let invited = login(&closed, "invited").await.unwrap();
    closed.initialize_person(invited).await.unwrap();
    assert_eq!(closed.workspaces(invited).await.unwrap()[0].name, "invited");
}

#[sqlx::test(migrations = "./migrations")]
async fn landing_prefers_the_chosen_workspace_then_their_own(pool: PgPool) {
    let a = auth(&pool);
    let owner = person(&pool, "owner").await;
    let member = person(&pool, "member").await;
    assert_eq!(a.landing_workspace(member).await.unwrap(), None);
    let shared = a.create_workspace(owner, "Shared").await.unwrap();
    join(&pool, shared.id, member, Role::Member).await;
    let later = a.create_workspace(owner, "Another").await.unwrap();
    join(&pool, later.id, member, Role::Admin).await;
    assert_eq!(
        a.landing_workspace(member).await.unwrap(),
        Some(shared.id),
        "the oldest membership wins regardless of name and admin role"
    );
    let owned = a.create_workspace(member, "Owned").await.unwrap();
    assert_eq!(a.landing_workspace(member).await.unwrap(), Some(owned.id));
    // The one made with their account comes before any they made later.
    a.initialize_person(member).await.unwrap();
    let default = a
        .workspaces(member)
        .await
        .unwrap()
        .into_iter()
        .find(|w| w.is_default)
        .unwrap();
    assert_eq!(a.landing_workspace(member).await.unwrap(), Some(default.id));
    assert_eq!(a.home_workspace(member).await.unwrap(), None);
    a.set_home_workspace(member, Some(shared.id)).await.unwrap();
    assert_eq!(a.home_workspace(member).await.unwrap(), Some(shared.id));
    assert_eq!(a.landing_workspace(member).await.unwrap(), Some(shared.id));
}

#[sqlx::test(migrations = "./migrations")]
async fn founding_a_workspace_makes_you_its_owner(pool: PgPool) {
    let ada = person(&pool, "ada").await;
    let workspace = auth(&pool)
        .create_workspace(ada, "  Acme Corp  ")
        .await
        .unwrap();
    assert_eq!(workspace.id.0.get_version_num(), 7);
    assert_eq!(workspace.name, "Acme Corp");
    assert_eq!(workspace.role, Role::Owner);
    assert_eq!(auth(&pool).workspaces(ada).await.unwrap(), vec![workspace]);
}

/// No name is reserved, so nothing tells one person another's workspace exists.
#[sqlx::test(migrations = "./migrations")]
async fn a_used_name_can_be_used_again(pool: PgPool) {
    let (ada, grace) = (person(&pool, "ada").await, person(&pool, "grace").await);
    let a = auth(&pool);
    for (who, name) in [(ada, "Acme"), (grace, "Acme"), (grace, "ACME")] {
        assert_eq!(a.create_workspace(who, name).await.unwrap().name, name);
    }
    let graces: Vec<_> = a
        .workspaces(grace)
        .await
        .unwrap()
        .into_iter()
        .map(|w| w.name)
        .collect();
    assert_eq!(graces, ["Acme", "ACME"]);
    // A route's word is a name like any other: no path is made from a name.
    a.create_workspace(ada, "Auth").await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn bad_names_are_refused(pool: PgPool) {
    let ada = person(&pool, "ada").await;
    let a = auth(&pool);
    for bad in ["", "   ", &"x".repeat(81), "a\nb"] {
        assert!(
            matches!(a.create_workspace(ada, bad).await, Err(Error::Invalid(_))),
            "{bad:?}"
        );
    }
    assert!(a.workspaces(ada).await.unwrap().is_empty());
}

/// A listed word is refused in a name given to what others see, and nothing
/// is changed; a person's own name keeps it.
#[sqlx::test(migrations = "./migrations")]
async fn listed_words_are_refused_in_given_names(pool: PgPool) {
    fn refused<T>(result: Result<T, Error>) -> bool {
        matches!(result, Err(Error::Invalid(m)) if m == "That name contains a word that is not allowed.")
    }
    let ada = person(&pool, "ada").await;
    let a = auth(&pool);
    assert!(refused(a.create_workspace(ada, "Wh0re House").await));
    let workspace = a.create_workspace(ada, "Lab").await.unwrap();
    assert!(refused(
        a.rename_workspace(ada, workspace.id, "Lab of shit").await
    ));

    let workspaces = a.workspaces(ada).await.unwrap();
    assert_eq!(
        workspaces
            .iter()
            .map(|o| o.name.as_str())
            .collect::<Vec<_>>(),
        ["Lab"]
    );

    a.set_display_name(ada, "Ji-hoon Gook").await.unwrap();
    let shown: Option<String> =
        sqlx::query_scalar("SELECT display_name FROM persons WHERE id = $1")
            .bind(ada.0)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(shown.as_deref(), Some("Ji-hoon Gook"));
}

#[sqlx::test(migrations = "./migrations")]
async fn simultaneous_foundings_of_one_name_all_succeed(pool: PgPool) {
    let a = auth(&pool);
    let mut people = Vec::new();
    for i in 0..8 {
        people.push(person(&pool, &format!("p{i}")).await);
    }
    let tasks: Vec<_> = people
        .into_iter()
        .map(|p| {
            let a = a.clone();
            tokio::spawn(async move { a.create_workspace(p, "Racers").await })
        })
        .collect();
    // No name is reserved, so nothing tells one person another's workspace exists.
    let mut ids = Vec::new();
    for t in tasks {
        let workspace = t.await.unwrap().unwrap();
        assert_eq!(workspace.name, "Racers");
        ids.push(workspace.id);
    }
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 8, "{ids:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_stranger_cannot_tell_a_workspace_exists(pool: PgPool) {
    let (ada, grace) = (person(&pool, "ada").await, person(&pool, "grace").await);
    let a = auth(&pool);
    let secret = a.create_workspace(ada, "Secret Lab").await.unwrap().id;
    // The same answer as for an id nobody holds.
    assert_eq!(
        a.workspace(grace, secret).await.unwrap_err(),
        Error::NotFound
    );
    assert_eq!(
        a.workspace(grace, WorkspaceId::generate())
            .await
            .unwrap_err(),
        Error::NotFound
    );
    assert_eq!(
        a.members(grace, secret, "", 100).await.err(),
        Some(Error::NotFound)
    );
    assert_eq!(
        a.delete_workspace(grace, secret, "delete Secret Lab")
            .await
            .unwrap_err(),
        Error::NotFound
    );
    for id in [secret, WorkspaceId::generate()] {
        assert_eq!(
            a.rename_workspace(grace, id, "").await.unwrap_err(),
            Error::NotFound
        );
        assert_eq!(
            a.create_invite(grace, id, Role::Member, Some("invalid"))
                .await,
            Err(Error::NotFound)
        );
        assert_eq!(
            a.change_role(grace, id, ada, Role::Owner).await,
            Err(Error::NotFound)
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_has_exactly_one_owner(pool: PgPool) {
    let (ada, grace) = (person(&pool, "ada").await, person(&pool, "grace").await);
    let workspace = auth(&pool).create_workspace(ada, "Lab").await.unwrap();
    let second_owner = sqlx::query(
        "INSERT INTO workspace_members (workspace_id, person_id, role) VALUES ($1, $2, 'owner')",
    )
    .bind(workspace.id.0)
    .bind(grace.0)
    .execute(&pool)
    .await;
    assert!(
        second_owner.is_err(),
        "the database must refuse a second owner"
    );
}

struct AtMostTwoWorkspaces;

#[async_trait]
impl Entitlements for AtMostTwoWorkspaces {
    fn limits(&self) -> telmoni_auth::Limits {
        telmoni_auth::Limits {
            workspaces_per_person: Some(2),
        }
    }
}

/// A cap counts what a person owns, never what they belong to, and the
/// workspace made with their account among it, made yet or not: founding
/// first leaves it room, and it never takes a person past the cap.
#[sqlx::test(migrations = "./migrations")]
async fn a_build_s_limits_can_cap_workspaces_through_the_seam(pool: PgPool) {
    let (ada, grace) = (person(&pool, "ada").await, person(&pool, "grace").await);
    let capped = Auth::new(pool.clone(), None, Arc::new(AtMostTwoWorkspaces));
    let refused = Err(Error::Forbidden("An account can own 2 workspaces.".into()));
    let one = capped.create_workspace(ada, "One").await.unwrap();
    assert_eq!(
        capped.create_workspace(ada, "Two").await.map(|_| ()),
        refused
    );
    capped.initialize_person(ada).await.unwrap();
    assert_eq!(capped.workspaces(ada).await.unwrap().len(), 2);
    let usage = capped.usage(ada, one.id).await.unwrap().1;
    assert_eq!((usage.owned_workspaces, usage.workspaces_cap), (2, Some(2)));
    assert_eq!(
        capped.create_workspace(ada, "Three").await.map(|_| ()),
        refused
    );
    // Belonging to Ada's uses none of Grace's.
    join(&pool, one.id, grace, Role::Admin).await;
    capped.initialize_person(grace).await.unwrap();
    capped.create_workspace(grace, "Hers").await.unwrap();
    assert_eq!(
        capped.create_workspace(grace, "Hers too").await.map(|_| ()),
        refused
    );
    let usage = capped.usage(grace, one.id).await.unwrap().1;
    assert_eq!(
        (usage.members, usage.owned_workspaces, usage.workspaces_cap),
        (2, 2, Some(2))
    );
}

/// A name in any script is kept as given, neither refused nor spelled in
/// another.
#[sqlx::test(migrations = "./migrations")]
async fn a_name_in_any_script_is_kept_as_given(pool: PgPool) {
    let ada = person(&pool, "ada").await;
    let a = auth(&pool);
    for name in ["网站", "Сайт"] {
        let workspace = a.create_workspace(ada, name).await.unwrap();
        assert_eq!(workspace.name, name);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn sessions_resolve_to_their_person_until_they_end(pool: PgPool) {
    use std::time::{Duration, SystemTime};
    let ada = person(&pool, "ada").await;
    let a = auth(&pool);
    let live = TokenHash::from([7u8; 32]);
    let kept = "é".repeat(400);
    a.record_session(
        ada,
        live,
        SystemTime::now() + Duration::from_secs(3600),
        None,
        Some(&format!("{kept}x")),
        None,
    )
    .await
    .unwrap();

    assert_eq!(
        a.sessions(ada, live).await.unwrap()[0].user_agent,
        Some(kept)
    );
    assert_eq!(a.person(Some(live)).await.unwrap().unwrap().id, ada);
    assert!(
        a.person(Some(TokenHash::from([0u8; 32])))
            .await
            .unwrap()
            .is_none()
    );
    assert!(a.person(None).await.unwrap().is_none());
    // The same look says how long it has left, for the console's warning.
    let session = a.session(Some(live)).await.unwrap().unwrap();
    assert_eq!(session.me.id, ada);
    assert!(
        (3590..=3600).contains(&session.seconds_left),
        "{}",
        session.seconds_left
    );

    a.logout(live).await.unwrap();
    assert!(
        a.person(Some(live)).await.unwrap().is_none(),
        "a signed-out session must stop working"
    );

    // An expired session is as good as none.
    let old = TokenHash::from([9u8; 32]);
    a.record_session(
        ada,
        old,
        SystemTime::now() - Duration::from_secs(1),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    assert!(a.person(Some(old)).await.unwrap().is_none());
}

// ── what machines share: memories and evaluations ───────────────────────────

/// How many versions of the memory `id` are kept, read past the policies.
async fn versions(pool: &PgPool, id: MemoryId) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM memory_versions WHERE memory_id = $1")
        .bind(id.0)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// A change sent again after its reply was lost answers what it came to the
/// first time: no second version and no second event, even after a newer
/// change. Its id sent with other words is no retry.
#[sqlx::test(migrations = "./migrations")]
async fn a_change_sent_again_is_applied_once(pool: PgPool) {
    let (a, lab, _, _, linus) = lab(&pool).await;
    let id = MemoryId::generate();
    let first = remembered(id, 0, "Use pnpm.");
    let made = a
        .write_memory(linus, lab, &first, Stale::Keep)
        .await
        .unwrap();
    assert_eq!((made.version, made.replayed), (1, false));
    let again = a
        .write_memory(linus, lab, &first, Stale::Keep)
        .await
        .unwrap();
    assert_eq!((again.version, again.replayed), (1, true));
    assert_eq!(again.memory, made.memory);
    let edit = remembered(id, 1, "Use pnpm 9.");
    let edited = a
        .write_memory(linus, lab, &edit, Stale::Keep)
        .await
        .unwrap();
    let resent = a
        .write_memory(linus, lab, &edit, Stale::Keep)
        .await
        .unwrap();
    assert_eq!(
        (edited.version, resent.version, resent.replayed),
        (2, 2, true)
    );
    let late = a
        .write_memory(linus, lab, &first, Stale::Keep)
        .await
        .unwrap();
    assert_eq!((late.version, late.replayed), (1, true));
    assert_eq!(late.memory.head.memory.fact, "Use pnpm 9.");
    let mut forged = edit.clone();
    forged.memory.fact = "Use npm.".into();
    assert!(matches!(
        a.write_memory(linus, lab, &forged, Stale::Keep).await,
        Err(Error::Conflict(_))
    ));
    assert_eq!(versions(&pool, id).await, 2);
    assert_eq!(logged(&pool, lab, "memory.created").await, 1);
    assert_eq!(logged(&pool, lab, "memory.changed").await, 1);
}

/// Two machines edit from the same version: both edits stand, each machine
/// reads the same, and a change from the newest settles them for both. A
/// version that was never sent is a conflict, not lost access.
#[sqlx::test(migrations = "./migrations")]
async fn a_stale_edit_keeps_both_versions_until_one_from_the_newest(pool: PgPool) {
    let (a, lab, _, _, linus) = lab(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(linus, lab, &remembered(id, 0, "Tabs."), Stale::Keep)
        .await
        .unwrap();
    let from_one = a.memories_since(linus, lab, 0).await.unwrap();
    let first_machine = remembered(id, 1, "Spaces.");
    a.write_memory(linus, lab, &first_machine, Stale::Keep)
        .await
        .unwrap();
    let resent = a
        .write_memory(linus, lab, &first_machine, Stale::Keep)
        .await
        .unwrap();
    assert!(resent.replayed);
    let both = a
        .write_memory(linus, lab, &remembered(id, 1, "Two spaces."), Stale::Keep)
        .await
        .unwrap();
    assert_eq!(both.version, 3);
    assert_eq!(both.memory.head.memory.fact, "Two spaces.");
    let rivals: Vec<_> = both
        .memory
        .rivals
        .iter()
        .map(|v| (v.version, v.memory.fact.as_str()))
        .collect();
    assert_eq!(rivals, [(2, "Spaces.")]);
    for since in [0, from_one.cursor] {
        let read = a.memories_since(linus, lab, since).await.unwrap();
        assert_eq!(read.items, slice::from_ref(&both.memory), "since {since}");
    }
    let conflict = a.memories_since(linus, lab, from_one.cursor).await.unwrap();
    let settled = a
        .write_memory(linus, lab, &remembered(id, 3, "Two spaces."), Stale::Keep)
        .await
        .unwrap();
    assert!(settled.memory.rivals.is_empty());
    for since in [0, conflict.cursor] {
        let read = a.memories_since(linus, lab, since).await.unwrap();
        assert_eq!(
            read.items,
            slice::from_ref(&settled.memory),
            "since {since}"
        );
    }
    let unsent = a
        .write_memory(linus, lab, &remembered(id, 9, "Tabs."), Stale::Keep)
        .await
        .unwrap_err();
    assert!(matches!(unsent, Error::Conflict(_)), "{unsent:?}");
    let unknown = a
        .write_memory(
            linus,
            lab,
            &remembered(MemoryId::generate(), 2, "x"),
            Stale::Keep,
        )
        .await
        .unwrap_err();
    assert!(matches!(unknown, Error::Conflict(_)), "{unknown:?}");
    assert_eq!(versions(&pool, id).await, 4);
    assert_eq!(logged(&pool, lab, "memory.changed").await, 3);
}

/// A retirement is a change like any other: sent again it retires once, an
/// edit another machine made from before it stands beside it, and a change
/// from the newest settles the two for both machines.
#[sqlx::test(migrations = "./migrations")]
async fn a_retirement_and_an_edit_from_before_it_both_stand(pool: PgPool) {
    let (a, lab, _, _, linus) = lab(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(linus, lab, &remembered(id, 0, "Tabs."), Stale::Keep)
        .await
        .unwrap();
    let from_one = a.memories_since(linus, lab, 0).await.unwrap();
    let mut retirement = remembered(id, 1, "Tabs.");
    retirement.memory.state = State::Retired;
    for again in [false, true] {
        let retired = a
            .write_memory(linus, lab, &retirement, Stale::Keep)
            .await
            .unwrap();
        assert_eq!((retired.version, retired.replayed), (2, again));
    }
    let both = a
        .write_memory(linus, lab, &remembered(id, 1, "Spaces."), Stale::Keep)
        .await
        .unwrap();
    assert_eq!(both.memory.head.memory.state, State::Active);
    let rivals: Vec<_> = both
        .memory
        .rivals
        .iter()
        .map(|v| (v.version, v.memory.state))
        .collect();
    assert_eq!(rivals, [(2, State::Retired)]);
    for since in [0, from_one.cursor] {
        let read = a.memories_since(linus, lab, since).await.unwrap();
        assert_eq!(read.items, slice::from_ref(&both.memory), "since {since}");
    }
    let mut settled = remembered(id, 3, "Spaces.");
    settled.memory.state = State::Retired;
    let settled = a
        .write_memory(linus, lab, &settled, Stale::Keep)
        .await
        .unwrap();
    assert!(settled.memory.rivals.is_empty());
    for since in [0, from_one.cursor] {
        let read = a.memories_since(linus, lab, since).await.unwrap();
        assert_eq!(
            read.items,
            slice::from_ref(&settled.memory),
            "since {since}"
        );
    }
    assert_eq!(versions(&pool, id).await, 4);
    let mut events = Vec::new();
    for action in ["memory.created", "memory.retired", "memory.changed"] {
        events.push(logged(&pool, lab, action).await);
    }
    assert_eq!(events, [1, 2, 1]);
}

/// A write holds its workspace before anything in it, the order a deletion
/// takes them in: one that comes during a deletion waits it out and finds
/// nothing, never holding a memory the deletion needs while it waits.
#[sqlx::test(migrations = "./migrations")]
async fn a_write_waits_out_its_workspaces_deletion(pool: PgPool) {
    let (a, lab, _, _, linus) = lab(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(linus, lab, &remembered(id, 0, "Tabs."), Stale::Keep)
        .await
        .unwrap();
    // As a deletion does: the workspace first, then what it holds.
    let mut deleting = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM workspaces WHERE id = $1 FOR UPDATE")
        .bind(lab.0)
        .execute(&mut *deleting)
        .await
        .unwrap();
    let (change, record) = (remembered(id, 1, "Spaces."), evaluated());
    let (written, recorded, ()) = tokio::join!(
        a.write_memory(linus, lab, &change, Stale::Keep),
        a.record_evaluation(linus, lab, &record),
        async {
            blocked_waiters(&pool, &mut deleting, 2).await;
            sqlx::query("DELETE FROM workspaces WHERE id = $1")
                .bind(lab.0)
                .execute(&mut *deleting)
                .await
                .unwrap();
            deleting.commit().await.unwrap();
        }
    );
    assert_eq!(written.unwrap_err(), Error::NotFound);
    assert_eq!(recorded.unwrap_err(), Error::NotFound);
}

/// A form made from an older version is refused, so the person sees the
/// newest first; saved again from it, it replaces it as the developer's
/// words. A retirement is a version too, and a form sent twice acts once.
#[sqlx::test(migrations = "./migrations")]
async fn a_form_from_an_older_version_shows_the_newest_first(pool: PgPool) {
    let (a, lab, _, grace, linus) = lab(&pool).await;
    let id = MemoryId::generate();
    let mut learned = remembered(id, 0, "Tabs.");
    learned.memory.source = Source::Agent {
        client: "claude".into(),
        model: Some("opus".into()),
    };
    a.write_memory(linus, lab, &learned, Stale::Keep)
        .await
        .unwrap();
    // The page shows version 1 while a machine makes version 2.
    a.write_memory(linus, lab, &remembered(id, 1, "Spaces."), Stale::Keep)
        .await
        .unwrap();
    let words = |fact: &str| MemoryEdit::Words {
        fact: fact.into(),
        reason: Some("The formatter says so.".into()),
    };
    assert_eq!(
        a.edit_memory(
            linus,
            lab,
            id,
            (1, RequestId::generate()),
            words("Tabs, always.")
        )
        .await
        .unwrap_err(),
        Error::Conflict(STALE_FORM.into())
    );
    assert_eq!(versions(&pool, id).await, 2);
    let saved = a
        .edit_memory(
            linus,
            lab,
            id,
            (2, RequestId::generate()),
            words("Tabs, always."),
        )
        .await
        .unwrap();
    assert_eq!(saved.version, 3);
    let said = &saved.memory.head.memory;
    assert_eq!(
        (said.fact.as_str(), said.reason.as_deref(), &said.source),
        (
            "Tabs, always.",
            Some("The formatter says so."),
            &Source::Developer
        )
    );
    let read = a.memories_since(linus, lab, 0).await.unwrap();
    assert_eq!(read.items, slice::from_ref(&saved.memory));
    let request = RequestId::generate();
    let retired = a
        .edit_memory(linus, lab, id, (3, request), MemoryEdit::Retire)
        .await
        .unwrap();
    let twice = a
        .edit_memory(linus, lab, id, (3, request), MemoryEdit::Retire)
        .await
        .unwrap();
    assert_eq!(
        (retired.version, twice.version, twice.replayed),
        (4, 4, true)
    );
    assert_eq!(twice.memory.head.memory.state, State::Retired);
    assert_eq!(logged(&pool, lab, "memory.retired").await, 1);
    assert_eq!(
        a.edit_memory(
            grace,
            lab,
            id,
            (4, RequestId::generate()),
            MemoryEdit::Retire
        )
        .await
        .unwrap_err(),
        Error::NotFound
    );
    assert_eq!(versions(&pool, id).await, 4);
}

/// The two public label limits agree with what the database can round-trip.
#[sqlx::test(migrations = "./migrations")]
async fn both_sync_feeds_keep_a_full_length_label(pool: PgPool) {
    use telmoni_types::{evaluation, memory};

    let (a, lab, ada, ..) = lab(&pool).await;
    assert_eq!(memory::LABEL_LEN, evaluation::LABEL_LEN);
    let mut change = remembered(MemoryId::generate(), 0, "Use pnpm.");
    let mut record = evaluated();
    let label = "é".repeat(memory::LABEL_LEN);
    change.memory.scope = memory::Scope::Project {
        repository: format!("{label}x"),
    };
    record.repository = format!("{label}x");
    assert!(matches!(
        a.write_memory(ada, lab, &change, Stale::Keep).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        a.record_evaluation(ada, lab, &record).await,
        Err(Error::Invalid(_))
    ));
    change.memory.scope = memory::Scope::Project {
        repository: label.clone(),
    };
    record.repository = label;
    a.write_memory(ada, lab, &change, Stale::Keep)
        .await
        .unwrap();
    a.record_evaluation(ada, lab, &record).await.unwrap();
    assert_eq!(
        a.memories_since(ada, lab, 0).await.unwrap().items[0]
            .head
            .memory,
        change.memory
    );
    assert_eq!(
        a.evaluations_since(ada, lab, 0).await.unwrap().items[0].evaluation,
        record
    );
    assert_eq!(logged(&pool, lab, "memory.created").await, 1);
    assert_eq!(logged(&pool, lab, "evaluation.recorded").await, 1);
}

/// A proposal for the team: Linus's agent suggests it, from version `base`.
fn proposed(id: MemoryId, base: i64, fact: &str) -> memory::Change {
    let mut change = remembered(id, base, fact);
    change.audience = Audience::Team;
    change.memory.state = State::Proposed;
    change
}

/// Lab with Tim, a member besides Linus, whose agents are the team's.
async fn team(pool: &PgPool) -> (Auth, WorkspaceId, [PersonId; 4]) {
    let (a, lab, ada, grace, linus) = lab(pool).await;
    let tim = person(pool, "tim").await;
    join(pool, lab, tim, Role::Member).await;
    (a, lab, [ada, grace, linus, tim])
}

/// A proposal reaches no agent but its author's until it is accepted; then
/// every member's agents are given the accepted words alone, with who
/// proposed and who reviewed them. An edit at review keeps the proposal
/// beside the words accepted.
#[sqlx::test(migrations = "./migrations")]
async fn a_proposal_reaches_the_team_only_as_accepted(pool: PgPool) {
    let (a, lab, [ada, grace, linus, tim]) = team(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(
        linus,
        lab,
        &proposed(id, 0, "Edit the creating migration."),
        Stale::Keep,
    )
    .await
    .unwrap();
    for peer in [ada, grace, tim] {
        let feed = a.memories_since(peer, lab, 0).await.unwrap();
        assert!(feed.items.is_empty(), "{peer}: a pending proposal");
    }
    let reviewed = a
        .review_memory(
            grace,
            lab,
            id,
            (1, RequestId::generate()),
            Verdict::Edit {
                fact: "Edit the migration that created the table.".into(),
                reason: Some("Until 0.1.0.".into()),
            },
        )
        .await
        .unwrap();
    assert!(!reviewed.replayed);
    assert_eq!(
        (
            reviewed.review.proposal,
            reviewed.review.outcome,
            reviewed.review.accepted,
            reviewed.review.reviewer.as_str()
        ),
        (1, Outcome::Accepted, Some(2), "grace")
    );
    for peer in [ada, grace, tim] {
        let feed = a.memories_since(peer, lab, 0).await.unwrap();
        let [given] = feed.items.as_slice() else {
            panic!("{peer}: {:?}", feed.items)
        };
        assert_eq!(given.id, id);
        assert_eq!(given.head.version, 2);
        assert_eq!(
            given.head.memory.fact,
            "Edit the migration that created the table."
        );
        assert_eq!(given.head.memory.reason.as_deref(), Some("Until 0.1.0."));
        assert_eq!(given.head.memory.state, State::Active);
        assert!(
            given.rivals.is_empty(),
            "the proposal stays with its author"
        );
        assert_eq!(given.proposer.as_deref(), Some("linus"));
        assert_eq!(given.review.as_ref(), Some(&reviewed.review));
        assert!(feed.cursor > 0);
        let read_on = a.memories_since(peer, lab, feed.cursor).await.unwrap();
        assert!(read_on.items.is_empty(), "{peer}: given once");
    }
    // His own machines learn the outcome; the proposal is kept beside it.
    let own = a.memories_since(linus, lab, 0).await.unwrap();
    assert_eq!(own.items.len(), 1);
    assert_eq!(own.items[0].head.version, 2);
    assert_eq!(own.items[0].review.as_ref(), Some(&reviewed.review));
    assert_eq!(versions(&pool, id).await, 2);
    assert_eq!(logged(&pool, lab, "memory.accepted").await, 1);
    // New words wait for their own review; the team keeps the accepted ones.
    let given = a.memories_since(tim, lab, 0).await.unwrap();
    a.write_memory(
        linus,
        lab,
        &proposed(id, 2, "Squash the migrations."),
        Stale::Keep,
    )
    .await
    .unwrap();
    let after = a.memories_since(tim, lab, given.cursor).await.unwrap();
    assert!(after.items.is_empty(), "{:?}", after.items);
    let again = a.memories_since(tim, lab, 0).await.unwrap();
    assert_eq!(again.items[0].head.version, 2);
}

/// A declined proposal reaches no agent but its author's, whose machines
/// learn it was declined.
#[sqlx::test(migrations = "./migrations")]
async fn a_declined_proposal_reaches_no_other_agent(pool: PgPool) {
    let (a, lab, [ada, grace, linus, tim]) = team(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(linus, lab, &proposed(id, 0, "Use npm."), Stale::Keep)
        .await
        .unwrap();
    let before = a.memories_since(linus, lab, 0).await.unwrap();
    let reviewed = a
        .review_memory(ada, lab, id, (1, RequestId::generate()), Verdict::Decline)
        .await
        .unwrap();
    assert_eq!(
        (reviewed.review.outcome, reviewed.review.accepted),
        (Outcome::Declined, None)
    );
    for peer in [ada, grace, tim] {
        let feed = a.memories_since(peer, lab, 0).await.unwrap();
        assert!(feed.items.is_empty(), "{peer}");
    }
    let told = a.memories_since(linus, lab, before.cursor).await.unwrap();
    let [declined] = told.items.as_slice() else {
        panic!("{:?}", told.items)
    };
    assert_eq!(declined.head.memory.state, State::Proposed);
    assert_eq!(declined.review.as_ref(), Some(&reviewed.review));
    assert_eq!(versions(&pool, id).await, 1);
    assert_eq!(logged(&pool, lab, "memory.declined").await, 1);
}

/// Only whoever runs the workspace reviews, a proposal once and as it stands:
/// a review sent again answers its outcome, and a second review, one of an
/// older version or of a personal memory is refused, recording nothing.
#[sqlx::test(migrations = "./migrations")]
async fn a_proposal_is_reviewed_once_by_whoever_runs_the_workspace(pool: PgPool) {
    let (a, lab, [ada, grace, linus, tim]) = team(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(linus, lab, &proposed(id, 0, "Use pnpm."), Stale::Keep)
        .await
        .unwrap();
    for member in [linus, tim] {
        let refused = a
            .review_memory(member, lab, id, (1, RequestId::generate()), Verdict::Accept)
            .await;
        assert!(
            matches!(refused, Err(Error::Forbidden(_))),
            "{member}: {refused:?}"
        );
    }
    let request = RequestId::generate();
    let first = a
        .review_memory(grace, lab, id, (1, request), Verdict::Accept)
        .await
        .unwrap();
    let again = a
        .review_memory(grace, lab, id, (1, request), Verdict::Accept)
        .await
        .unwrap();
    assert_eq!((again.replayed, &again.review), (true, &first.review));
    let otherwise = a
        .review_memory(grace, lab, id, (1, request), Verdict::Decline)
        .await;
    assert!(
        matches!(otherwise, Err(Error::Conflict(_))),
        "{otherwise:?}"
    );
    let second = a
        .review_memory(ada, lab, id, (1, RequestId::generate()), Verdict::Decline)
        .await;
    assert!(matches!(second, Err(Error::Conflict(_))), "{second:?}");
    assert_eq!(versions(&pool, id).await, 2);
    assert_eq!(logged(&pool, lab, "memory.accepted").await, 1);
    assert_eq!(logged(&pool, lab, "memory.declined").await, 0);

    // Changed since the reviewer read it: the newest is what is reviewed.
    let moved = MemoryId::generate();
    a.write_memory(linus, lab, &proposed(moved, 0, "Use yarn."), Stale::Keep)
        .await
        .unwrap();
    a.write_memory(linus, lab, &proposed(moved, 1, "Use yarn 4."), Stale::Keep)
        .await
        .unwrap();
    let stale = a
        .review_memory(ada, lab, moved, (1, RequestId::generate()), Verdict::Accept)
        .await;
    assert!(matches!(stale, Err(Error::Conflict(_))), "{stale:?}");
    let newest = a
        .review_memory(ada, lab, moved, (2, RequestId::generate()), Verdict::Accept)
        .await
        .unwrap();
    assert_eq!(newest.review.accepted, Some(3));

    // A personal memory waits for no review, and is not said to be there.
    let own = MemoryId::generate();
    a.write_memory(linus, lab, &remembered(own, 0, "Mine."), Stale::Keep)
        .await
        .unwrap();
    let personal = a
        .review_memory(ada, lab, own, (1, RequestId::generate()), Verdict::Accept)
        .await;
    assert_eq!(personal.unwrap_err(), Error::NotFound);
}

/// Its author's retirement of an accepted team memory reaches the team; a
/// proposal withdrawn before review reaches nobody.
#[sqlx::test(migrations = "./migrations")]
async fn an_accepted_memorys_retirement_reaches_the_team(pool: PgPool) {
    let (a, lab, [_, grace, linus, tim]) = team(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(linus, lab, &proposed(id, 0, "Use pnpm."), Stale::Keep)
        .await
        .unwrap();
    a.review_memory(grace, lab, id, (1, RequestId::generate()), Verdict::Accept)
        .await
        .unwrap();
    let read = a.memories_since(tim, lab, 0).await.unwrap();
    assert_eq!(read.items[0].head.memory.state, State::Active);
    let mut retirement = proposed(id, 2, "Use pnpm.");
    retirement.memory.state = State::Retired;
    a.write_memory(linus, lab, &retirement, Stale::Keep)
        .await
        .unwrap();
    let told = a.memories_since(tim, lab, read.cursor).await.unwrap();
    let [retired] = told.items.as_slice() else {
        panic!("{:?}", told.items)
    };
    assert_eq!(
        (retired.head.version, retired.head.memory.state),
        (3, State::Retired)
    );

    let withdrawn = MemoryId::generate();
    a.write_memory(linus, lab, &proposed(withdrawn, 0, "Use npm."), Stale::Keep)
        .await
        .unwrap();
    let mut retirement = proposed(withdrawn, 1, "Use npm.");
    retirement.memory.state = State::Retired;
    a.write_memory(linus, lab, &retirement, Stale::Keep)
        .await
        .unwrap();
    let after = a.memories_since(tim, lab, told.cursor).await.unwrap();
    assert!(after.items.is_empty(), "{:?}", after.items);
}

/// Removed from the workspace, a person's memories there go with their
/// membership, and their machines' writes are told the workspace is gone,
/// not that they conflict.
#[sqlx::test(migrations = "./migrations")]
async fn a_removed_member_keeps_no_memory_and_writes_none(pool: PgPool) {
    let (a, lab, ada, _, linus) = lab(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(linus, lab, &remembered(id, 0, "Use pnpm."), Stale::Keep)
        .await
        .unwrap();
    a.remove_member(ada, lab, linus).await.unwrap();
    assert_eq!(
        a.write_memory(linus, lab, &remembered(id, 1, "Use npm."), Stale::Keep)
            .await
            .unwrap_err(),
        Error::NotFound
    );
    assert_eq!(
        a.memories_since(linus, lab, 0).await.unwrap_err(),
        Error::NotFound
    );
    assert_eq!(versions(&pool, id).await, 0);
    assert_eq!(logged(&pool, lab, "memory.changed").await, 0);
}

/// A record sent again, from its machine or another, counts once in the
/// workspace's comparison; every member reads it as it was sent. Its id sent
/// with other contents is refused, and an outsider learns nothing.
#[sqlx::test(migrations = "./migrations")]
async fn an_evaluation_sent_again_counts_once(pool: PgPool) {
    let (a, lab, ada, grace, linus) = lab(&pool).await;
    let record = evaluated();
    let sent = a.record_evaluation(linus, lab, &record).await.unwrap();
    assert!(!sent.replayed);
    let again = a.record_evaluation(linus, lab, &record).await.unwrap();
    assert!(again.replayed);
    assert_eq!(again.evaluation, sent.evaluation);
    let mut none_kept = evaluated();
    for run in &mut none_kept.runs {
        run.kept = false;
    }
    a.record_evaluation(grace, lab, &none_kept).await.unwrap();
    let read = a.evaluations_since(ada, lab, 0).await.unwrap();
    assert_eq!(read.items.len(), 2);
    assert_eq!(read.items[0], sent.evaluation);
    assert_eq!(read.items[0].evaluation, record);
    let (records, tallies) = a.evaluations(ada, lab).await.unwrap();
    assert_eq!(records.len(), 2);
    let agent = |client: &str, model: &str, runs, kept| AgentTally {
        client: client.into(),
        model: Some(model.into()),
        runs,
        kept,
    };
    assert_eq!(
        tallies,
        [KindTally {
            kind: "bug fix".into(),
            evaluations: 2,
            none_kept: 1,
            agents: vec![agent("claude", "opus", 2, 1), agent("codex", "gpt-5", 2, 0)],
        }]
    );
    assert_eq!(logged(&pool, lab, "evaluation.recorded").await, 2);
    let mut other = record.clone();
    other.label = "Fix the sign-in test".into();
    assert!(matches!(
        a.record_evaluation(linus, lab, &other).await,
        Err(Error::Conflict(_))
    ));
    let mallory = person(&pool, "mallory").await;
    assert_eq!(
        a.evaluations_since(mallory, lab, 0).await.unwrap_err(),
        Error::NotFound
    );
    assert_eq!(
        a.record_evaluation(mallory, lab, &evaluated())
            .await
            .unwrap_err(),
        Error::NotFound
    );
    assert_eq!(logged(&pool, lab, "evaluation.recorded").await, 2);
}

/// A feed is read in pages: each says whether more waits, and the next is
/// read from its cursor. A place before the start is refused.
#[sqlx::test(migrations = "./migrations")]
async fn a_feed_is_read_on_from_its_cursor(pool: PgPool) {
    let (a, lab, _, _, linus) = lab(&pool).await;
    for n in 0..3 {
        let mut record = evaluated();
        record.label = format!("Task {n}");
        a.record_evaluation(linus, lab, &record).await.unwrap();
    }
    let all = a.evaluations_since(linus, lab, 0).await.unwrap();
    let labels: Vec<_> = all
        .items
        .iter()
        .map(|r| r.evaluation.label.as_str())
        .collect();
    assert_eq!(labels, ["Task 0", "Task 1", "Task 2"]);
    assert!(!all.more);
    let rest = a.evaluations_since(linus, lab, all.cursor).await.unwrap();
    assert!(rest.items.is_empty());
    assert_eq!(rest.cursor, all.cursor);
    assert!(matches!(
        a.evaluations_since(linus, lab, -1).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        a.memories_since(linus, lab, -1).await,
        Err(Error::Invalid(_))
    ));
}

/// An invitation accepted while its person's account is being deleted
/// never joins unrecorded: a join that committed first refuses the
/// deletion, which then goes again and records the departure.
#[sqlx::test(migrations = "./migrations")]
async fn a_join_during_account_deletion_is_never_left_unrecorded(pool: PgPool) {
    let a = auth(&pool);
    let (owner, joining) = (person(&pool, "owner").await, person(&pool, "joining").await);
    let lab = a.create_workspace(owner, "Lab").await.unwrap().id;
    let token = a
        .create_invite(owner, lab, Role::Member, None)
        .await
        .unwrap();
    let mut accepting = a.scoped(Some(joining)).await.unwrap();
    sqlx::query("SELECT app.accept_invite($1)")
        .bind(telmoni_auth::session::hash(&token).as_slice())
        .execute(&mut *accepting)
        .await
        .unwrap();
    let deleting = tokio::spawn({
        let a = a.clone();
        async move {
            a.delete_account(joining, "", "delete", &Default::default())
                .await
        }
    });
    blocked_on_lock(&pool, &mut accepting).await;
    accepting.commit().await.unwrap();
    assert!(matches!(deleting.await.unwrap(), Err(Error::Conflict(_))));
    assert_eq!(logged(&pool, lab, "member.joined").await, 1);
    a.delete_account(joining, "", "delete", &Default::default())
        .await
        .unwrap();
    assert_eq!(logged(&pool, lab, "member.account_deleted").await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn review_withdrawal_keeps_pending_words_private(pool: PgPool) {
    let (a, workspace, [_, admin, author, peer]) = team(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(author, workspace, &proposed(id, 0, "Initial"), Stale::Keep)
        .await
        .unwrap();
    a.review_memory(
        admin,
        workspace,
        id,
        (1, RequestId::generate()),
        Verdict::Edit {
            fact: "Accepted".into(),
            reason: None,
        },
    )
    .await
    .unwrap();
    let read = a.memories_since(peer, workspace, 0).await.unwrap();
    a.write_memory(author, workspace, &proposed(id, 2, "Pending"), Stale::Keep)
        .await
        .unwrap();
    a.edit_memory(
        author,
        workspace,
        id,
        (3, RequestId::generate()),
        MemoryEdit::Retire,
    )
    .await
    .unwrap();
    let feed = a
        .memories_since(peer, workspace, read.cursor)
        .await
        .unwrap();
    assert_eq!(feed.items[0].head.memory.state, State::Retired);
    assert_eq!(feed.items[0].head.memory.fact, "Accepted");
}

#[sqlx::test(migrations = "./migrations")]
async fn review_retries_match_the_reviewer_and_exact_edit(pool: PgPool) {
    let (a, workspace, [owner, admin, author, _]) = team(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(author, workspace, &proposed(id, 0, "Initial"), Stale::Keep)
        .await
        .unwrap();
    let sent = (1, RequestId::generate());
    a.review_memory(
        admin,
        workspace,
        id,
        sent,
        Verdict::Edit {
            fact: "A".into(),
            reason: None,
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        a.review_memory(
            owner,
            workspace,
            id,
            sent,
            Verdict::Edit {
                fact: "A".into(),
                reason: None
            }
        )
        .await,
        Err(Error::Conflict(_))
    ));
    let same = Verdict::Edit {
        fact: "A".into(),
        reason: None,
    };
    assert!(
        a.review_memory(admin, workspace, id, sent, same)
            .await
            .unwrap()
            .replayed
    );
    for verdict in [
        Verdict::Accept,
        Verdict::Edit {
            fact: "A".into(),
            reason: Some("different".into()),
        },
    ] {
        assert!(matches!(
            a.review_memory(admin, workspace, id, sent, verdict).await,
            Err(Error::Conflict(_))
        ));
    }
    let retry = a
        .review_memory(
            admin,
            workspace,
            id,
            sent,
            Verdict::Edit {
                fact: "B".into(),
                reason: None,
            },
        )
        .await;
    assert!(matches!(retry, Err(Error::Conflict(_))), "{retry:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn review_request_collisions_are_conflicts(pool: PgPool) {
    let (a, workspace, [_, admin, author, _]) = team(&pool).await;
    let id = MemoryId::generate();
    let v = proposed(id, 0, "Initial");
    a.write_memory(author, workspace, &v, Stale::Keep)
        .await
        .unwrap();
    let result = a
        .review_memory(admin, workspace, id, (1, v.change), Verdict::Accept)
        .await;
    assert_eq!(versions(&pool, id).await, 1);
    assert_eq!(logged(&pool, workspace, "memory.accepted").await, 0);
    assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn review_departure_invalidates_cached_pages(pool: PgPool) {
    let (a, workspace, [owner, admin, author, peer]) = team(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(author, workspace, &proposed(id, 0, "Initial"), Stale::Keep)
        .await
        .unwrap();
    a.review_memory(
        admin,
        workspace,
        id,
        (1, RequestId::generate()),
        Verdict::Accept,
    )
    .await
    .unwrap();
    let first = a.memories_since(peer, workspace, 0).await.unwrap();
    a.remove_member(owner, workspace, author).await.unwrap();
    let next = a
        .memories_since(peer, workspace, first.cursor)
        .await
        .unwrap();
    let fresh = a.memories_since(peer, workspace, 0).await.unwrap();
    assert_ne!(next.generation, first.generation);
    assert_eq!(fresh.generation, next.generation);
    assert!(next.items.is_empty() && fresh.items.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn review_hides_subsequent_drafts_and_declines(pool: PgPool) {
    let (a, workspace, [owner, admin, author, peer]) = team(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(author, workspace, &proposed(id, 0, "Initial"), Stale::Keep)
        .await
        .unwrap();
    a.review_memory(
        admin,
        workspace,
        id,
        (1, RequestId::generate()),
        Verdict::Accept,
    )
    .await
    .unwrap();
    let read = a.memories_since(peer, workspace, 0).await.unwrap();
    a.set_display_name(author, "Changed after approval")
        .await
        .unwrap();
    a.set_display_name(admin, "Another name").await.unwrap();
    a.edit_memory(
        author,
        workspace,
        id,
        (2, RequestId::generate()),
        MemoryEdit::Words {
            fact: "Pending".into(),
            reason: None,
        },
    )
    .await
    .unwrap();
    let mut tx = a.scoped(Some(peer)).await.unwrap();
    let heads: i64 = sqlx::query_scalar("SELECT count(*) FROM memories WHERE id = $1")
        .bind(id.0)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(heads, 0);
    tx.rollback().await.unwrap();
    let draft = a.memories_since(author, workspace, 0).await.unwrap();
    assert_eq!(draft.items[0].published.as_ref(), Some(&read.items[0].head));
    a.review_memory(
        owner,
        workspace,
        id,
        (3, RequestId::generate()),
        Verdict::Decline,
    )
    .await
    .unwrap();
    let own = a.memories_since(author, workspace, 0).await.unwrap();
    assert_eq!(
        own.items[0].published.as_ref().unwrap().memory.fact,
        "Initial"
    );
    assert_eq!(own.items[0].head.memory.fact, "Pending");
    for who in [admin, owner, peer] {
        assert!(
            a.memories_since(who, workspace, read.cursor)
                .await
                .unwrap()
                .items
                .is_empty()
        );
        let full = a.memories_since(who, workspace, 0).await.unwrap();
        assert_eq!(full.items, read.items);
        assert_eq!(full.items.len(), 1);
        assert!(!full.more);
        assert!(
            a.memories(who, workspace, Some(id))
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            a.edit_memory(
                who,
                workspace,
                id,
                (3, RequestId::generate()),
                MemoryEdit::Retire
            )
            .await
            .unwrap_err(),
            Error::NotFound
        );
        for base in [0, 3] {
            assert!(matches!(
                a.write_memory(who, workspace, &proposed(id, base, "New"), Stale::Keep)
                    .await,
                Err(Error::Conflict(_))
            ));
        }
    }
    let mut tx = a.scoped(Some(peer)).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM memory_reviews WHERE outcome='declined'")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

struct Restricted;
#[async_trait]
impl Entitlements for Restricted {
    async fn write_restriction(
        &self,
        _: &mut sqlx::PgConnection,
        _: WorkspaceId,
    ) -> Result<Option<String>, Error> {
        Ok(Some("restricted".into()))
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn review_restriction_applies_to_decisions_and_replays(pool: PgPool) {
    let (a, workspace, [owner, admin, author, peer]) = team(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(author, workspace, &proposed(id, 0, "Initial"), Stale::Keep)
        .await
        .unwrap();
    let restricted = Auth::new(pool.clone(), None, Arc::new(Restricted));
    let sent = (1, RequestId::generate());
    for verdict in [
        Verdict::Accept,
        Verdict::Decline,
        Verdict::Edit {
            fact: "New".into(),
            reason: None,
        },
    ] {
        assert_eq!(
            restricted
                .review_memory(admin, workspace, id, sent, verdict)
                .await
                .unwrap_err(),
            Error::Forbidden("restricted".into())
        );
    }
    assert_eq!(
        a.review_memory(
            person(&pool, "outside").await,
            workspace,
            id,
            sent,
            Verdict::Accept
        )
        .await
        .unwrap_err(),
        Error::NotFound
    );
    assert!(matches!(
        a.review_memory(
            owner,
            workspace,
            id,
            sent,
            Verdict::Edit {
                fact: "".into(),
                reason: None
            }
        )
        .await,
        Err(Error::Invalid(_))
    ));
    assert_eq!(versions(&pool, id).await, 1);
    assert_eq!(logged(&pool, workspace, "memory.accepted").await, 0);
    assert_eq!(logged(&pool, workspace, "memory.declined").await, 0);
    a.review_memory(admin, workspace, id, sent, Verdict::Decline)
        .await
        .unwrap();
    assert_eq!(
        restricted
            .review_memory(admin, workspace, id, sent, Verdict::Decline)
            .await
            .unwrap_err(),
        Error::Forbidden("restricted".into())
    );
    assert!(
        a.memories_since(peer, workspace, 0)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(logged(&pool, workspace, "memory.declined").await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn review_paginates_self_and_team_once_across_competing_acceptances(pool: PgPool) {
    let (a, workspace, [owner, admin, author, peer]) = team(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(owner, workspace, &proposed(id, 0, "Initial"), Stale::Keep)
        .await
        .unwrap();
    a.review_memory(
        owner,
        workspace,
        id,
        (1, RequestId::generate()),
        Verdict::Accept,
    )
    .await
    .unwrap();
    assert_eq!(
        a.memories_since(owner, workspace, 0)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    for _ in 0..199 {
        a.write_memory(
            peer,
            workspace,
            &remembered(MemoryId::generate(), 0, "Own"),
            Stale::Keep,
        )
        .await
        .unwrap();
    }
    let id2 = MemoryId::generate();
    a.write_memory(author, workspace, &proposed(id2, 0, "Next"), Stale::Keep)
        .await
        .unwrap();
    let (x, y) = tokio::join!(
        a.review_memory(
            owner,
            workspace,
            id2,
            (1, RequestId::generate()),
            Verdict::Accept
        ),
        a.review_memory(
            admin,
            workspace,
            id2,
            (1, RequestId::generate()),
            Verdict::Accept
        )
    );
    assert!(matches!(
        (x, y),
        (Ok(_), Err(Error::Conflict(_))) | (Err(Error::Conflict(_)), Ok(_))
    ));
    let first = a.memories_since(peer, workspace, 0).await.unwrap();
    assert!(first.more);
    assert_eq!(first.items.len(), 200);
    assert_eq!(first.items[0].id, id);
    let second = a
        .memories_since(peer, workspace, first.cursor)
        .await
        .unwrap();
    assert!(!second.more);
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].id, id2);
    assert!(
        a.memories_since(peer, workspace, second.cursor)
            .await
            .unwrap()
            .items
            .is_empty()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn review_cannot_publish_a_second_proposal(pool: PgPool) {
    let (a, workspace, [_, admin, author, _]) = team(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(author, workspace, &proposed(id, 0, "First"), Stale::Keep)
        .await
        .unwrap();
    a.write_memory(author, workspace, &proposed(id, 1, "Second"), Stale::Keep)
        .await
        .unwrap();
    let mut tx = a.scoped(Some(admin)).await.unwrap();
    let create: bool =
        sqlx::query_scalar("SELECT has_schema_privilege(current_user,'public','CREATE')")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert!(!create);
    let written = sqlx::query(
        "INSERT INTO memory_reviews (workspace_id, memory_id, version, request_id,
             outcome, accepted, reviewer_id, reviewer_label)
         VALUES ($1, $2, 1, gen_random_uuid(), 'accepted', 2, app.person_id(), 'reviewer')",
    )
    .bind(workspace.0)
    .bind(id.0)
    .execute(&mut *tx)
    .await;
    tx.rollback().await.unwrap();
    assert_eq!(
        written
            .unwrap_err()
            .as_database_error()
            .unwrap()
            .code()
            .as_deref(),
        Some("42501")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn review_cannot_republish_an_old_approval(pool: PgPool) {
    let (a, workspace, [_, admin, author, _]) = team(&pool).await;
    let id = MemoryId::generate();
    for base in [0, 2] {
        a.write_memory(author, workspace, &proposed(id, base, "Fact"), Stale::Keep)
            .await
            .unwrap();
        a.review_memory(
            admin,
            workspace,
            id,
            (base + 1, RequestId::generate()),
            Verdict::Accept,
        )
        .await
        .unwrap();
    }
    let mut tx = a.scoped(Some(admin)).await.unwrap();
    let ok: bool = sqlx::query_scalar("SELECT app.publish_memory($1,$2,2)")
        .bind(workspace.0)
        .bind(id.0)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert!(!ok, "cannot replace newer approval with older one");
}

#[sqlx::test(migrations = "./migrations")]
async fn review_holds_the_role_until_commit(pool: PgPool) {
    let (a, workspace, [owner, admin, author, _]) = team(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(author, workspace, &proposed(id, 0, "First"), Stale::Keep)
        .await
        .unwrap();
    let mut held = a.scoped(Some(owner)).await.unwrap();
    sqlx::query("SELECT id FROM memories WHERE id=$1 FOR UPDATE")
        .bind(id.0)
        .fetch_one(&mut *held)
        .await
        .unwrap();
    let (res, ()) = tokio::join!(
        a.review_memory(
            admin,
            workspace,
            id,
            (1, RequestId::generate()),
            Verdict::Accept
        ),
        async {
            blocked_on_lock(&pool, &mut held).await;
            let (demoted, ()) = tokio::join!(
                a.change_role(owner, workspace, admin, Role::Member),
                async {
                    blocked_waiters(&pool, &mut held, 2).await;
                    held.rollback().await.unwrap();
                }
            );
            demoted.unwrap();
        }
    );
    res.unwrap();
    assert_eq!(versions(&pool, id).await, 2);
    assert_eq!(logged(&pool, workspace, "memory.accepted").await, 1);
    assert!(matches!(
        a.review_memory(
            admin,
            workspace,
            id,
            (1, RequestId::generate()),
            Verdict::Accept
        )
        .await,
        Err(Error::Forbidden(_))
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn review_refuses_a_proposal_changed_while_waiting(pool: PgPool) {
    let (a, workspace, [owner, admin, author, peer]) = team(&pool).await;
    let id = MemoryId::generate();
    a.write_memory(author, workspace, &proposed(id, 0, "First"), Stale::Keep)
        .await
        .unwrap();
    let mut held = a.scoped(Some(owner)).await.unwrap();
    sqlx::query("SELECT id FROM memories WHERE id=$1 FOR UPDATE")
        .bind(id.0)
        .fetch_one(&mut *held)
        .await
        .unwrap();
    let v = proposed(id, 1, "Second");
    let (changed, review) =
        tokio::join!(a.write_memory(author, workspace, &v, Stale::Keep), async {
            blocked_on_lock(&pool, &mut held).await;
            let (review, ()) = tokio::join!(
                a.review_memory(
                    admin,
                    workspace,
                    id,
                    (1, RequestId::generate()),
                    Verdict::Accept
                ),
                async {
                    blocked_waiters(&pool, &mut held, 2).await;
                    held.rollback().await.unwrap();
                }
            );
            review
        });
    assert!(changed.is_ok());
    assert!(matches!(review, Err(Error::Conflict(_))), "{review:?}");
    assert!(
        a.memories_since(peer, workspace, 0)
            .await
            .unwrap()
            .items
            .is_empty()
    );
}

// The review queue: what waits, for whom, and what an old address keeps.

/// The memories that wait for review in `workspace`, as `reviewer` lists them.
async fn waiting(a: &Auth, reviewer: PersonId, workspace: WorkspaceId) -> Vec<MemoryId> {
    let queue = a.proposals(reviewer, workspace).await.unwrap();
    assert_eq!(queue.total, queue.shown.len());
    queue.shown.iter().map(|proposal| proposal.id).collect()
}

/// Whoever runs the workspace reads what waits for review there, the longest
/// wait first: the team's proposals alone, their own among them, never a
/// personal memory or another workspace's. No other member has a queue or
/// opens a proposal through it, their own included; an outsider learns
/// nothing.
#[sqlx::test(migrations = "./migrations")]
async fn review_queue_is_read_by_whoever_runs_the_workspace(pool: PgPool) {
    let (a, lab, [ada, grace, linus, tim]) = team(&pool).await;
    let mallory = person(&pool, "mallory").await;
    let [first, second, own] = [(); 3].map(|()| MemoryId::generate());
    let [linus_alone, ada_alone] = [(); 2].map(|()| MemoryId::generate());
    // A personal memory may be in the state a proposal for the team waits
    // in: a member's, and a reviewer's own, which no policy hides from her.
    let unsure = |id, fact| {
        let mut change = remembered(id, 0, fact);
        change.memory.state = State::Proposed;
        change
    };
    for (who, change) in [
        (linus, proposed(first, 0, "Edit the creating migration.")),
        (linus, unsure(linus_alone, "Mine alone.")),
        (tim, proposed(second, 0, "Run the gate before reporting.")),
        (ada, unsure(ada_alone, "Hers alone.")),
        (ada, proposed(own, 0, "Name the finding in the commit.")),
    ] {
        a.write_memory(who, lab, &change, Stale::Keep)
            .await
            .unwrap();
    }
    // Another workspace of Ada's, where Linus proposes too and Grace is not.
    let other = a.create_workspace(ada, "Elsewhere").await.unwrap().id;
    join(&pool, other, linus, Role::Member).await;
    let elsewhere = MemoryId::generate();
    a.write_memory(
        linus,
        other,
        &proposed(elsewhere, 0, "Kept elsewhere."),
        Stale::Keep,
    )
    .await
    .unwrap();

    for reviewer in [ada, grace] {
        let queue = a.proposals(reviewer, lab).await.unwrap();
        assert_eq!(queue.total, 3, "{reviewer}");
        let listed: Vec<_> = queue
            .shown
            .iter()
            .map(|p| (p.id, p.proposer.as_str(), p.proposed.memory.fact.as_str()))
            .collect();
        assert_eq!(
            listed,
            [
                (first, "linus", "Edit the creating migration."),
                (second, "tim", "Run the gate before reporting."),
                (own, "ada", "Name the finding in the commit."),
            ],
            "{reviewer}"
        );
        for proposal in &queue.shown {
            assert_eq!(proposal.standing, Standing::Waiting { approved: None });
            assert_eq!(
                (proposal.proposed.version, proposal.proposed.memory.state),
                (1, State::Proposed)
            );
            assert_eq!(proposal.waiting, None);
        }
        let opened = a.proposal(reviewer, lab, first, 1).await.unwrap();
        assert_eq!(Some(&opened), queue.shown.first());
    }
    assert_eq!(waiting(&a, ada, other).await, [elsewhere]);

    for member in [linus, tim] {
        let queue = a.proposals(member, lab).await;
        assert!(matches!(queue, Err(Error::Forbidden(_))), "{queue:?}");
        for id in [first, second, MemoryId::generate()] {
            let opened = a.proposal(member, lab, id, 1).await;
            assert!(matches!(opened, Err(Error::Forbidden(_))), "{opened:?}");
        }
    }
    let queue = a.proposals(linus, other).await;
    assert!(matches!(queue, Err(Error::Forbidden(_))), "{queue:?}");
    for stranger in [mallory, grace] {
        let place = if stranger == grace { other } else { lab };
        assert_eq!(
            a.proposals(stranger, place).await.unwrap_err(),
            Error::NotFound
        );
        for id in [first, elsewhere] {
            assert_eq!(
                a.proposal(stranger, place, id, 1).await.unwrap_err(),
                Error::NotFound
            );
        }
    }
    // Nothing but a proposal of this workspace's team is opened here.
    for (id, version) in [
        (elsewhere, 1),
        (linus_alone, 1),
        (ada_alone, 1),
        (first, 2),
        (first, 0),
        (first, -1),
        (MemoryId::generate(), 1),
    ] {
        assert_eq!(
            a.proposal(ada, lab, id, version).await.unwrap_err(),
            Error::NotFound,
            "{id}, version {version}"
        );
    }
    assert_eq!(
        a.proposal(ada, other, first, 1).await.unwrap_err(),
        Error::NotFound
    );
    // Nor is her own personal memory reviewed, whatever its state.
    let before = versions(&pool, ada_alone).await;
    for verdict in [Verdict::Accept, Verdict::Decline] {
        assert_eq!(
            a.review_memory(ada, lab, ada_alone, (1, RequestId::generate()), verdict)
                .await
                .unwrap_err(),
            Error::NotFound
        );
    }
    assert_eq!(versions(&pool, ada_alone).await, before);
    assert_eq!(logged(&pool, lab, "memory.accepted").await, 0);
    assert_eq!(logged(&pool, lab, "memory.declined").await, 0);
}

/// Each decision takes its proposal off the queue, and the proposal's own
/// address keeps what was decided: who reviewed it and how, with the words
/// accepted beside the words proposed. What an acceptance made is no
/// proposal.
#[sqlx::test(migrations = "./migrations")]
async fn review_queue_drops_what_is_decided_and_keeps_its_outcome(pool: PgPool) {
    let (a, lab, [ada, grace, linus, tim]) = team(&pool).await;
    let [plain, edited, declined] = [(); 3].map(|()| MemoryId::generate());
    for (id, fact) in [
        (plain, "Use pnpm."),
        (edited, "Squash the migrations."),
        (declined, "Use npm."),
    ] {
        a.write_memory(linus, lab, &proposed(id, 0, fact), Stale::Keep)
            .await
            .unwrap();
    }
    assert_eq!(waiting(&a, ada, lab).await, [plain, edited, declined]);
    let sent = || (1, RequestId::generate());

    let accepted = a
        .review_memory(grace, lab, plain, sent(), Verdict::Accept)
        .await
        .unwrap()
        .review;
    assert_eq!(waiting(&a, ada, lab).await, [edited, declined]);
    let reworded = a
        .review_memory(
            ada,
            lab,
            edited,
            sent(),
            Verdict::Edit {
                fact: "Edit the creating migration.".into(),
                reason: Some("Until 0.1.0.".into()),
            },
        )
        .await
        .unwrap()
        .review;
    assert_eq!(waiting(&a, grace, lab).await, [declined]);
    let refused = a
        .review_memory(grace, lab, declined, sent(), Verdict::Decline)
        .await
        .unwrap()
        .review;
    assert!(waiting(&a, ada, lab).await.is_empty());

    let old = a.proposal(ada, lab, plain, 1).await.unwrap();
    assert_eq!(
        (old.proposer.as_str(), old.proposed.memory.fact.as_str()),
        ("linus", "Use pnpm.")
    );
    assert_eq!(old.proposed.memory.state, State::Proposed);
    let Standing::Reviewed {
        review,
        accepted: Some(words),
    } = &old.standing
    else {
        panic!("{:?}", old.standing)
    };
    assert_eq!(review, &accepted);
    assert_eq!(
        (words.version, words.base, words.memory.state),
        (2, 1, State::Active)
    );
    assert_eq!(words.memory.fact, old.proposed.memory.fact);
    assert_eq!(old.waiting, None);

    let old = a.proposal(grace, lab, edited, 1).await.unwrap();
    assert_eq!(old.proposed.memory.fact, "Squash the migrations.");
    let Standing::Reviewed {
        review,
        accepted: Some(words),
    } = &old.standing
    else {
        panic!("{:?}", old.standing)
    };
    assert_eq!(review, &reworded);
    assert_eq!(
        (
            words.memory.fact.as_str(),
            words.memory.reason.as_deref(),
            &words.memory.source
        ),
        (
            "Edit the creating migration.",
            Some("Until 0.1.0."),
            &Source::Developer
        )
    );

    let old = a.proposal(ada, lab, declined, 1).await.unwrap();
    assert_eq!(
        old.standing,
        Standing::Reviewed {
            review: refused,
            accepted: None
        }
    );
    assert_eq!(old.proposed.memory.fact, "Use npm.");

    assert_eq!(
        a.proposal(ada, lab, plain, 2).await.unwrap_err(),
        Error::NotFound
    );
    let given = a.memories_since(tim, lab, 0).await.unwrap();
    let facts: Vec<_> = given
        .items
        .iter()
        .map(|m| m.head.memory.fact.as_str())
        .collect();
    assert_eq!(facts, ["Use pnpm.", "Edit the creating migration."]);
}

/// New words for an accepted memory wait beside what the team is given,
/// which a decline leaves in force. A proposal its proposer changed or
/// withdrew first is never reviewed, from its own address either: that says
/// what became of it, whatever its memory comes to later, and the queue holds
/// the newest proposal alone.
#[sqlx::test(migrations = "./migrations")]
async fn review_queue_sets_a_replacement_beside_what_the_team_is_given(pool: PgPool) {
    let (a, lab, [ada, grace, linus, tim]) = team(&pool).await;
    let id = MemoryId::generate();
    let propose = |base: i64, fact: &'static str| {
        let (a, change) = (a.clone(), proposed(id, base, fact));
        async move { a.write_memory(linus, lab, &change, Stale::Keep).await }
    };
    let sent = |version: i64| (version, RequestId::generate());
    propose(0, "Use pnpm.").await.unwrap();
    a.review_memory(grace, lab, id, sent(1), Verdict::Accept)
        .await
        .unwrap();
    propose(2, "Use pnpm 9.").await.unwrap();

    let queue = a.proposals(ada, lab).await.unwrap();
    let [replacement] = queue.shown.as_slice() else {
        panic!("{:?}", queue.shown)
    };
    assert_eq!(
        (
            replacement.proposed.version,
            replacement.proposed.memory.fact.as_str()
        ),
        (3, "Use pnpm 9.")
    );
    let Standing::Waiting {
        approved: Some(approved),
    } = &replacement.standing
    else {
        panic!("{:?}", replacement.standing)
    };
    assert_eq!(
        (approved.version, approved.memory.fact.as_str()),
        (2, "Use pnpm.")
    );
    assert_eq!(a.proposal(grace, lab, id, 3).await.unwrap(), *replacement);
    // The first proposal's address keeps its outcome, and says what waits now.
    let first = a.proposal(ada, lab, id, 1).await.unwrap();
    assert!(
        matches!(first.standing, Standing::Reviewed { .. }),
        "{:?}",
        first.standing
    );
    assert_eq!(first.waiting, Some(3));

    a.review_memory(ada, lab, id, sent(3), Verdict::Decline)
        .await
        .unwrap();
    assert!(waiting(&a, grace, lab).await.is_empty());
    let given = a.memories_since(tim, lab, 0).await.unwrap();
    let [still] = given.items.as_slice() else {
        panic!("{:?}", given.items)
    };
    assert_eq!(
        (still.head.version, still.head.memory.fact.as_str()),
        (2, "Use pnpm.")
    );
    let declined = a.proposal(grace, lab, id, 3).await.unwrap();
    assert!(
        matches!(
            &declined.standing,
            Standing::Reviewed { review, accepted: None } if review.outcome == Outcome::Declined
        ),
        "{:?}",
        declined.standing
    );
    assert_eq!(a.proposal(ada, lab, id, 1).await.unwrap().waiting, None);

    // Changed before its review: the queue holds the newest alone.
    propose(3, "Use pnpm 10.").await.unwrap();
    propose(4, "Use pnpm 10, always.").await.unwrap();
    let moved = a.proposal(ada, lab, id, 4).await.unwrap();
    assert_eq!(
        (&moved.standing, moved.waiting),
        (&Standing::Superseded, Some(5))
    );
    assert_eq!(moved.proposed.memory.fact, "Use pnpm 10.");
    let queue = a.proposals(grace, lab).await.unwrap();
    assert_eq!(
        queue
            .shown
            .iter()
            .map(|p| p.proposed.version)
            .collect::<Vec<_>>(),
        [5]
    );
    let before = memory_tally(&pool, lab).await;
    let stale = a
        .review_memory(grace, lab, id, sent(4), Verdict::Accept)
        .await;
    assert!(matches!(stale, Err(Error::Conflict(_))), "{stale:?}");
    assert_eq!(memory_tally(&pool, lab).await, before);

    // Withdrawn before its review.
    a.edit_memory(
        linus,
        lab,
        id,
        (5, RequestId::generate()),
        MemoryEdit::Retire,
    )
    .await
    .unwrap();
    // Each version keeps what its proposer did to it: 4 was changed, 5
    // withdrawn.
    let unreviewed = [(4, Standing::Superseded), (5, Standing::Withdrawn)];
    for (version, standing) in &unreviewed {
        let old = a.proposal(ada, lab, id, *version).await.unwrap();
        assert_eq!(
            (&old.standing, old.waiting),
            (standing, None),
            "version {version}"
        );
    }
    assert_eq!(
        a.proposal(ada, lab, id, 6).await.unwrap_err(),
        Error::NotFound,
        "a retirement is no proposal"
    );
    assert!(waiting(&a, ada, lab).await.is_empty());
    let before = memory_tally(&pool, lab).await;
    for version in [5, 6] {
        let late = a
            .review_memory(ada, lab, id, sent(version), Verdict::Accept)
            .await;
        assert!(matches!(late, Err(Error::Conflict(_))), "{late:?}");
    }
    assert_eq!(memory_tally(&pool, lab).await, before);

    // Proposed again after the withdrawal: nothing is in force beside it.
    propose(6, "Use pnpm 10.").await.unwrap();
    let queue = a.proposals(ada, lab).await.unwrap();
    let [again] = queue.shown.as_slice() else {
        panic!("{:?}", queue.shown)
    };
    assert_eq!(
        (again.proposed.version, &again.standing),
        (7, &Standing::Waiting { approved: None })
    );
    for (version, standing) in &unreviewed {
        let old = a.proposal(ada, lab, id, *version).await.unwrap();
        assert_eq!(
            (&old.standing, old.waiting),
            (standing, Some(7)),
            "version {version}"
        );
    }
    // Nor does a later acceptance or withdrawal of the memory change it.
    a.review_memory(grace, lab, id, sent(7), Verdict::Accept)
        .await
        .unwrap();
    a.edit_memory(
        linus,
        lab,
        id,
        (8, RequestId::generate()),
        MemoryEdit::Retire,
    )
    .await
    .unwrap();
    for (version, standing) in &unreviewed {
        let old = a.proposal(ada, lab, id, *version).await.unwrap();
        assert_eq!(
            (&old.standing, old.waiting),
            (standing, None),
            "version {version}"
        );
    }
    let accepted = a.proposal(ada, lab, id, 7).await.unwrap();
    assert!(
        matches!(
            &accepted.standing,
            Standing::Reviewed { review, accepted: Some(made) }
                if review.outcome == Outcome::Accepted && made.version == 8
        ),
        "{:?}",
        accepted.standing
    );
}

/// Two reviewers deciding one version at once record one outcome. The
/// second waits for the first and is then refused, whichever way each
/// decided: nothing is written, given to the team or recorded twice.
#[sqlx::test(migrations = "./migrations")]
async fn review_by_two_at_once_records_one_outcome(pool: PgPool) {
    let (a, lab, [ada, grace, linus, tim]) = team(&pool).await;
    for (first, second) in [
        (Verdict::Accept, Verdict::Decline),
        (Verdict::Decline, Verdict::Accept),
    ] {
        let id = MemoryId::generate();
        a.write_memory(linus, lab, &proposed(id, 0, "Use pnpm."), Stale::Keep)
            .await
            .unwrap();
        let before = memory_tally(&pool, lab).await;
        let given = a.memories_since(tim, lab, 0).await.unwrap().items.len();
        let accepts = first == Verdict::Accept;
        // Ada holds the feed and waits on the memory; Grace waits behind her.
        let mut held = a.scoped(Some(linus)).await.unwrap();
        sqlx::query("SELECT id FROM memories WHERE id = $1 FOR UPDATE")
            .bind(id.0)
            .fetch_one(&mut *held)
            .await
            .unwrap();
        let (won, lost) = tokio::join!(
            a.review_memory(ada, lab, id, (1, RequestId::generate()), first),
            async {
                blocked_on_lock(&pool, &mut held).await;
                let (lost, ()) = tokio::join!(
                    a.review_memory(grace, lab, id, (1, RequestId::generate()), second),
                    async {
                        blocked_waiters(&pool, &mut held, 2).await;
                        held.rollback().await.unwrap();
                    }
                );
                lost
            }
        );
        let won = won.unwrap().review;
        assert_eq!(won.reviewer, "ada");
        assert_eq!(won.accepted, accepts.then_some(2));
        assert_eq!(
            lost.unwrap_err(),
            Error::Conflict("That proposal was reviewed already: its outcome stands.".into())
        );
        let after = memory_tally(&pool, lab).await;
        let made = i64::from(accepts);
        assert_eq!(
            [
                after[0] - before[0],
                after[1] - before[1],
                after[2] - before[2],
                after[3] - before[3]
            ],
            [made, made, 1, 1],
            "one version and one publication if accepted, one review, one event"
        );
        assert_eq!(versions(&pool, id).await, 1 + made);
        let now = a.memories_since(tim, lab, 0).await.unwrap().items.len();
        assert_eq!(now, given + usize::from(accepts));
        let kept = a.proposal(grace, lab, id, 1).await.unwrap();
        assert!(
            matches!(&kept.standing, Standing::Reviewed { review, .. } if *review == won),
            "{:?}",
            kept.standing
        );
    }
    assert_eq!(logged(&pool, lab, "memory.accepted").await, 1);
    assert_eq!(logged(&pool, lab, "memory.declined").await, 1);
}

/// A restricted workspace still shows what waits and what was decided, to
/// whoever runs it and to nobody else; it takes no decision.
#[sqlx::test(migrations = "./migrations")]
async fn review_queue_is_read_while_the_workspace_takes_no_write(pool: PgPool) {
    let (a, lab, [ada, grace, linus, _]) = team(&pool).await;
    let [waits, decided] = [(); 2].map(|()| MemoryId::generate());
    for id in [waits, decided] {
        a.write_memory(linus, lab, &proposed(id, 0, "Use pnpm."), Stale::Keep)
            .await
            .unwrap();
    }
    a.review_memory(
        ada,
        lab,
        decided,
        (1, RequestId::generate()),
        Verdict::Decline,
    )
    .await
    .unwrap();
    let restricted = Auth::new(pool.clone(), None, Arc::new(Restricted));
    assert_eq!(waiting(&restricted, grace, lab).await, [waits]);
    for (id, standing) in [(waits, true), (decided, false)] {
        let opened = restricted.proposal(ada, lab, id, 1).await.unwrap();
        assert_eq!(
            matches!(opened.standing, Standing::Waiting { .. }),
            standing
        );
    }
    let queue = restricted.proposals(linus, lab).await;
    assert!(matches!(queue, Err(Error::Forbidden(_))), "{queue:?}");
    let before = memory_tally(&pool, lab).await;
    for verdict in [Verdict::Accept, Verdict::Decline] {
        assert_eq!(
            restricted
                .review_memory(grace, lab, waits, (1, RequestId::generate()), verdict)
                .await
                .unwrap_err(),
            Error::Forbidden("restricted".into())
        );
    }
    assert_eq!(memory_tally(&pool, lab).await, before);
    assert_eq!(waiting(&restricted, ada, lab).await, [waits]);
}

/// The queue lists the longest waits, at most as many as a page lists, and
/// counts every one: deciding the first lets the next one in.
#[sqlx::test(migrations = "./migrations")]
async fn review_queue_lists_the_longest_waits_and_counts_them_all(pool: PgPool) {
    let (a, lab, [ada, _, linus, _]) = team(&pool).await;
    let mut sent = Vec::with_capacity(LISTED + 1);
    for _ in 0..=LISTED {
        let id = MemoryId::generate();
        a.write_memory(linus, lab, &proposed(id, 0, "Use pnpm."), Stale::Keep)
            .await
            .unwrap();
        sent.push(id);
    }
    let queue = a.proposals(ada, lab).await.unwrap();
    assert_eq!((queue.shown.len(), queue.total), (LISTED, LISTED + 1));
    let listed: Vec<_> = queue.shown.iter().map(|p| p.id).collect();
    assert_eq!(listed, sent[..LISTED]);
    a.review_memory(
        ada,
        lab,
        sent[0],
        (1, RequestId::generate()),
        Verdict::Decline,
    )
    .await
    .unwrap();
    let queue = a.proposals(ada, lab).await.unwrap();
    assert_eq!((queue.shown.len(), queue.total), (LISTED, LISTED));
    let listed: Vec<_> = queue.shown.iter().map(|p| p.id).collect();
    assert_eq!(listed, sent[1..]);
}
