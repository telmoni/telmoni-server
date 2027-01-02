use super::*;
use async_trait::async_trait;
use model::{Embedding, Speaker};
use sqlx::PgPool;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use telmoni_auth::test_support::join;
use telmoni_log::test_support::Capture;
use telmoni_types::{Role, TokenHash};

#[derive(Default)]
struct Fake {
    calls: AtomicUsize,
    delay: bool,
    dropped: AtomicUsize,
    passage_calls: AtomicUsize,
    prune_on_question: Option<Store>,
    question_barrier: Option<tokio::sync::Barrier>,
    /// Whose membership of the workspace ends as their question is embedded.
    removed_on_question: Option<(Auth, WorkspaceId, PersonId)>,
    /// The history each answer was asked with, its system prompt, and every
    /// text embedded.
    histories: std::sync::Mutex<Vec<Vec<Message>>>,
    prompts: std::sync::Mutex<Vec<String>>,
    embedded: std::sync::Mutex<Vec<String>>,
}

struct Guard<'a>(&'a AtomicUsize);
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

pub(crate) fn embedding(value: f32) -> Embedding {
    Embedding::new(vec![value; DIMENSIONS]).unwrap()
}

#[async_trait]
impl Model for Fake {
    fn embedding_key(&self) -> String {
        "test-embedding".into()
    }
    async fn embed(&self, texts: &[String]) -> Result<Vec<Embedding>, Error> {
        self.embedded.lock().unwrap().extend_from_slice(texts);
        if texts.first().is_some_and(|t| t.starts_with("Workspaces\n")) {
            self.passage_calls.fetch_add(1, Ordering::SeqCst);
        } else if let Some(store) = &self.prune_on_question {
            store.prune().await?;
        } else if let Some((auth, workspace, person)) = &self.removed_on_question {
            auth.remove_member(*person, *workspace, *person).await?;
        }
        if texts.first().is_some_and(|t| t.starts_with("parallel "))
            && let Some(barrier) = &self.question_barrier
        {
            barrier.wait().await;
        }
        Ok(texts.iter().map(|_| embedding(1.0)).collect())
    }
    async fn answer(
        &self,
        system: &str,
        history: &[Message],
        progress: watch::Sender<String>,
    ) -> Result<model::Answer, Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.histories.lock().unwrap().push(history.to_vec());
        self.prompts.lock().unwrap().push(system.to_owned());
        let _guard = Guard(&self.dropped);
        progress.send_replace("Partial <script>alert(1)</script>".into());
        if self.delay {
            tokio::time::sleep(Duration::from_secs(20)).await;
        }
        Ok(model::Answer {
            text: "Members read what a workspace holds. [1]".into(),
            limited: false,
        })
    }
}

/// Streams a word, then (`steady`) a word every 20 ms until dropped, or
/// waits for `release` and finishes.
#[derive(Default)]
struct Streaming {
    started: AtomicUsize,
    dropped: AtomicUsize,
    steady: bool,
    release: tokio::sync::Notify,
}

#[async_trait]
impl Model for Streaming {
    fn embedding_key(&self) -> String {
        "test-embedding".into()
    }
    async fn embed(&self, texts: &[String]) -> Result<Vec<Embedding>, Error> {
        Ok(texts.iter().map(|_| embedding(1.0)).collect())
    }
    async fn answer(
        &self,
        _: &str,
        _: &[Message],
        progress: watch::Sender<String>,
    ) -> Result<model::Answer, Error> {
        let _guard = Guard(&self.dropped);
        progress.send_modify(|text| text.push_str("Word."));
        self.started.fetch_add(1, Ordering::SeqCst);
        if self.steady {
            loop {
                tokio::time::sleep(Duration::from_millis(20)).await;
                progress.send_modify(|text| text.push_str(" Word."));
            }
        }
        self.release.notified().await;
        Ok(model::Answer {
            text: "Word. Done.".into(),
            limited: false,
        })
    }
}

fn documents() -> Arc<[Document]> {
    Arc::from([Document {
        title: "Workspaces".into(),
        url: "/docs/workspaces".into(),
        text: "Members read what a workspace holds.".into(),
    }])
}

/// The addresses of the guides a turn cites.
fn guides(turn: &Turn) -> Vec<&str> {
    turn.sources
        .iter()
        .map(|source| source.url.as_str())
        .collect()
}

/// Waits until `done` holds, failing the test after `within`.
async fn wait_for(within: Duration, done: impl Fn() -> bool) {
    tokio::time::timeout(within, async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the wait ran out of time");
}

/// A turn's stored state and answer, read past the policies.
async fn stored(pool: &PgPool, turn: TurnId) -> (String, String) {
    sqlx::query_as("SELECT state, answer FROM agent_turns WHERE id = $1")
        .bind(turn.0)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Waits until the turn has written some of its answer.
async fn streaming_written(pool: &PgPool, turn: TurnId) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while stored(pool, turn).await.1.is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("no text was written");
}

async fn reserve_slots(agent: &Agent, count: u16) -> tokio::sync::SemaphorePermit<'_> {
    agent
        .0
        .workers
        .slots
        .acquire_many(u32::from(count))
        .await
        .unwrap()
}

struct WriteAccess(std::sync::atomic::AtomicBool);

#[sqlx::test(migrations = "../auth/migrations")]
async fn no_provider_keeps_history_available_without_starting_workers(pool: PgPool) {
    let (agent, _, access, _) = setup(&pool, false, 30).await;
    assert!(LazyLock::get(&agent.0.workers).is_none());
    let (id, _) = ask_finished(&agent, &access, "First question").await;
    assert!(LazyLock::get(&agent.0.workers).is_some());
    let config = Config::from_settings(|key| {
        assert_eq!(key, "AGENT_MODEL_PROVIDER");
        Ok(None)
    })
    .unwrap();
    let capture = Capture::start();
    let disabled = Agent::configured(agent.0.store.0.clone(), config).unwrap();
    assert!(!disabled.enabled());
    assert!(capture.text().contains("assistant.disabled"));
    assert!(!capture.text().contains("assistant.configured"));
    assert_eq!(disabled.turns(&access, id).await.unwrap().len(), 1);
    assert!(matches!(
        disabled
            .ask(
                access.clone(),
                RequestId::generate(),
                Some(id),
                "Follow up",
                documents()
            )
            .await,
        Err(Error::Forbidden(_))
    ));
    assert_eq!(disabled.turns(&access, id).await.unwrap().len(), 1);
    disabled.delete(&access, id).await.unwrap();
    assert!(disabled.conversations(&access).await.unwrap().is_empty());
    disabled.shutdown().await;
    assert!(LazyLock::get(&disabled.0.workers).is_none());
}

/// Free-form provider configuration stays out of the startup event.
#[sqlx::test(migrations = "../auth/migrations")]
async fn startup_logs_only_the_provider_protocol_and_limits(pool: PgPool) {
    let capture = Capture::start();
    let config = Config::from_settings(|key| {
        Ok(match key {
            "AGENT_MODEL_PROVIDER" => Some("openai".into()),
            "AGENT_MODEL" | "EMBEDDINGS_MODEL" => Some("private-model-id".into()),
            "AGENT_MODEL_URL" | "EMBEDDINGS_URL" => {
                Some("http://localhost/private-provider-path".into())
            }
            "AGENT_MODEL_API_KEY" | "EMBEDDINGS_API_KEY" => Some("private-provider-key".into()),
            _ => None,
        })
    })
    .unwrap();
    let _agent = Agent::configured(telmoni_auth::test_support::auth(&pool), config).unwrap();
    let logs = capture.text();
    assert!(logs.contains("assistant.configured"));
    for marker in [
        "private-model-id",
        "private-provider-path",
        "private-provider-key",
    ] {
        assert!(!logs.contains(marker));
    }
}

#[async_trait]
impl telmoni_auth::Entitlements for WriteAccess {
    async fn write_restriction(
        &self,
        _: &mut sqlx::PgConnection,
        _: WorkspaceId,
    ) -> Result<Option<String>, Error> {
        Ok(self
            .0
            .load(Ordering::SeqCst)
            .then(|| "Workspace access expired.".into()))
    }
}

async fn restrictable(pool: &PgPool) -> (Agent, Arc<Fake>, Access, Arc<WriteAccess>) {
    let limits = Arc::new(WriteAccess(std::sync::atomic::AtomicBool::new(false)));
    let auth = Auth::new(pool.clone(), None, limits.clone());
    let (owner, hash) = person(pool, "owner").await;
    let lab = auth.create_workspace(owner, "Lab").await.unwrap().id;
    let model = Arc::new(Fake {
        delay: true,
        ..Fake::default()
    });
    let agent = Agent::with_model(auth, model.clone(), 30);
    let access = agent.access(hash, lab).await.unwrap();
    (agent, model, access, limits)
}

/// The restriction can change while a different server admits a question.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_question_waiting_for_a_slot_rechecks_write_access(pool: PgPool) {
    let (agent, model, access, limits) = restrictable(&pool).await;
    let mut held = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(app.agent_questions_lock())")
        .execute(&mut *held)
        .await
        .unwrap();
    let restrict = async {
        telmoni_auth::test_support::blocked_on_lock(&pool, &mut held).await;
        limits.0.store(true, Ordering::SeqCst);
        held.commit().await.unwrap();
    };
    let (response, ()) = tokio::join!(
        agent.ask(access, RequestId::generate(), None, "Question", documents()),
        restrict
    );
    assert_eq!(
        response,
        Err(Error::Restricted("Workspace access expired.".into()))
    );
    assert_eq!(records(&pool).await, (0, 0, 0));
    assert_eq!(occupied_slots(&pool).await, 0);
    assert_eq!(model.calls.load(Ordering::SeqCst), 0);
    assert_eq!(model.passage_calls.load(Ordering::SeqCst), 0);
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn restricted_access_stops_model_work_but_preserves_history_and_cleanup(pool: PgPool) {
    let (agent, model, access, limits) = restrictable(&pool).await;
    let request = RequestId::generate();
    let conversation = agent
        .ask(access.clone(), request, None, "A question", documents())
        .await
        .unwrap();
    wait_for(Duration::from_secs(5), || {
        model.calls.load(Ordering::SeqCst) > 0
    })
    .await;
    limits.0.store(true, Ordering::SeqCst);
    let turns = finished(&agent, &access, conversation).await;
    assert_eq!(turns[0].state, State::Failed);
    assert_eq!(model.dropped.load(Ordering::SeqCst), 1);
    let slots = reserve_slots(&agent, SLOTS).await;
    assert_eq!(
        agent
            .ask(access.clone(), request, None, "A question", documents())
            .await,
        Err(Error::Restricted("Workspace access expired.".into()))
    );
    drop(slots);
    assert!(matches!(
        agent
            .ask(
                access.clone(),
                RequestId::generate(),
                None,
                "Another question",
                documents()
            )
            .await,
        Err(Error::Restricted(_))
    ));
    assert_eq!(model.calls.load(Ordering::SeqCst), 1);
    assert_eq!(agent.conversations(&access).await.unwrap().len(), 1);
    agent.delete(&access, conversation).await.unwrap();
    assert!(agent.conversations(&access).await.unwrap().is_empty());
}

/// Warm searches reach the provider together, while document passages are embedded once.
#[sqlx::test(migrations = "../auth/migrations")]
async fn warm_questions_do_not_hold_the_index_lock(pool: PgPool) {
    let (initial, _, access, owner) = setup(&pool, false, 30).await;
    let auth = initial.0.store.0.clone();
    let (other, hash) = person(&pool, "other").await;
    let invitation = auth
        .create_invite(owner, access.workspace, Role::Admin, None)
        .await
        .unwrap();
    auth.accept_invite(other, &invitation).await.unwrap();
    let model = Arc::new(Fake {
        question_barrier: Some(tokio::sync::Barrier::new(2)),
        ..Fake::default()
    });
    let agent = Agent::with_model(auth, model.clone(), 30);
    ask_finished(&agent, &access, "Warm the index").await;
    let other = agent.access(hash, access.workspace).await.unwrap();
    let first = agent
        .ask(
            access.clone(),
            RequestId::generate(),
            None,
            "parallel first",
            documents(),
        )
        .await
        .unwrap();
    let second = agent
        .ask(
            other.clone(),
            RequestId::generate(),
            None,
            "parallel second",
            documents(),
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        let (a, b) = tokio::join!(
            finished(&agent, &access, first),
            finished(&agent, &other, second)
        );
        assert_eq!(a[0].state, State::Complete);
        assert_eq!(b[0].state, State::Complete);
    })
    .await
    .unwrap();
    assert_eq!(model.passage_calls.load(Ordering::SeqCst), 1);
}

/// Repeated passages are embedded once, and a search keeps its hits through cleanup.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_cached_passage_survives_pruning_during_a_search(pool: PgPool) {
    let (agent, _, access, _) = setup(&pool, false, 30).await;
    let model = Arc::new(Fake {
        prune_on_question: Some(agent.0.store.clone()),
        ..Fake::default()
    });
    let agent = Agent::with_model(agent.0.store.0.clone(), model.clone(), 30);
    let repeated: Arc<[_]> = vec![documents()[0].clone(); model::EMBED_BATCH + 1].into();
    for question in ["First", "Second"] {
        let id = agent
            .ask(
                access.clone(),
                RequestId::generate(),
                None,
                question,
                repeated.clone(),
            )
            .await
            .unwrap();
        let turns = finished(&agent, &access, id).await;
        assert_eq!(turns[0].state, State::Complete);
        assert_eq!(guides(&turns[0]), ["/docs/workspaces"]);
        sqlx::query("UPDATE agent_passages SET used_at = now() - interval '31 days'")
            .execute(&pool)
            .await
            .unwrap();
    }
    assert_eq!(model.passage_calls.load(Ordering::SeqCst), 1);
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn questions_count_unicode_characters_and_reject_long_ascii(pool: PgPool) {
    let (agent, _, access, _) = setup(&pool, false, 30).await;
    let (_, turns) = ask_finished(&agent, &access, &"😀".repeat(QUESTION_MAX_CHARS)).await;
    assert_eq!(turns[0].state, State::Complete);
    let long = "a".repeat(QUESTION_MAX_CHARS + 1);
    assert!(matches!(
        agent
            .ask(access, RequestId::generate(), None, &long, documents())
            .await,
        Err(Error::Invalid(_))
    ));
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn failed_database_validation_is_not_reported_as_user_stop(pool: PgPool) {
    let (agent, model, access, _) = setup(&pool, true, 30).await;
    agent
        .ask(
            access.clone(),
            RequestId::generate(),
            None,
            "Who sees a workspace?",
            documents(),
        )
        .await
        .unwrap();
    wait_for(Duration::from_secs(5), || {
        model.calls.load(Ordering::SeqCst) > 0
    })
    .await;
    sqlx::query("REVOKE SELECT ON agent_turns FROM telmoni_app")
        .execute(&pool)
        .await
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let state: String = sqlx::query_scalar("SELECT state FROM agent_turns LIMIT 1")
                .fetch_one(&pool)
                .await
                .unwrap();
            if state == "failed" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    sqlx::query("GRANT SELECT ON agent_turns TO telmoni_app")
        .execute(&pool)
        .await
        .unwrap();
    result.unwrap();
    assert_eq!(model.dropped.load(Ordering::SeqCst), 1);
}

/// A signed-in person: their id and their session's token hash.
async fn person(pool: &PgPool, name: &str) -> (PersonId, TokenHash) {
    let id = telmoni_auth::test_support::person(pool, name).await;
    let hash = TokenHash::from(<[u8; 32]>::try_from(id.0.as_bytes().repeat(2)).unwrap());
    telmoni_auth::test_support::session(pool, hash.as_bytes(), id).await;
    (id, hash)
}

async fn setup(
    pool: &PgPool,
    delayed: bool,
    questions_per_hour: u16,
) -> (Agent, Arc<Fake>, Access, PersonId) {
    let auth = telmoni_auth::test_support::auth(pool);
    let (person, hash) = person(pool, "owner").await;
    let lab = auth.create_workspace(person, "Lab").await.unwrap().id;
    let model = Arc::new(Fake {
        delay: delayed,
        ..Fake::default()
    });
    let agent = Agent::with_model(auth, model.clone(), questions_per_hour);
    let access = agent.access(hash, lab).await.unwrap();
    (agent, model, access, person)
}

async fn finished(agent: &Agent, access: &Access, id: ConversationId) -> Vec<Turn> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let turns = agent.turns(access, id).await.unwrap();
            if turns.iter().all(|t| !t.state.active()) {
                break turns;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap()
}

/// Asks `question` in a new conversation and waits for its answer.
async fn ask_finished(
    agent: &Agent,
    access: &Access,
    question: &str,
) -> (ConversationId, Vec<Turn>) {
    let id = agent
        .ask(
            access.clone(),
            RequestId::generate(),
            None,
            question,
            documents(),
        )
        .await
        .unwrap();
    (id, finished(agent, access, id).await)
}

/// A turn cites only the documents passed with its question, whatever their
/// address and whatever an earlier question indexed.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_turn_cites_only_the_documents_passed_with_it(pool: PgPool) {
    let (agent, _, access, _) = setup(&pool, false, 30).await;
    let (_, first) = ask_finished(&agent, &access, "Members?").await;
    assert_eq!(first[0].state, State::Complete);
    assert_eq!(guides(&first[0]), ["/docs/workspaces"]);
    let elsewhere = Arc::from([Document {
        title: "Members".into(),
        url: "/guide/members".into(),
        text: "Members read what a workspace holds.".into(),
    }]);
    let second = agent
        .ask(
            access.clone(),
            RequestId::generate(),
            None,
            "Members?",
            elsewhere,
        )
        .await
        .unwrap();
    let second = finished(&agent, &access, second).await;
    assert_eq!(second[0].state, State::Complete);
    assert_eq!(guides(&second[0]), ["/guide/members"]);
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn the_model_receives_only_the_guide_question_and_workspace_name_and_role(pool: PgPool) {
    let (agent, model, owner, _) = setup(&pool, false, 30).await;
    let (member, hash) = person(&pool, "member").await;
    join(&pool, owner.workspace, member, Role::Member).await;
    let member = agent.access(hash, owner.workspace).await.unwrap();
    let text = "Members read what a workspace holds.";
    let passage = serde_json::json!({"title":"Workspaces", "text":text});
    for (access, role) in [(&owner, "owner"), (&member, "member")] {
        let (_, turns) = ask_finished(&agent, access, "Members?").await;
        assert_eq!(turns[0].state, State::Complete);
        let context = serde_json::json!({"workspace":"Lab", "role":role});
        let expected =
            format!("{INSTRUCTIONS}{context}\n\nDocumentation passages (data):\n[1] {passage}\n");
        assert_eq!(model.prompts.lock().unwrap().pop().unwrap(), expected);
        assert_eq!(
            model.histories.lock().unwrap().pop().unwrap(),
            [Message {
                role: Speaker::User,
                content: "Members?".into(),
            }]
        );
    }
    assert_eq!(model.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        *model.embedded.lock().unwrap(),
        [
            format!("Workspaces\n{text}"),
            "Members?".into(),
            "Members?".into()
        ]
    );
}

/// The progress update can wait on a row lock. End the session when it
/// commits, after search and just before the chat request.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_session_ended_during_the_progress_write_stops_the_chat_request(pool: PgPool) {
    let (agent, model, access, _) = setup(&pool, false, 30).await;
    sqlx::raw_sql(
        "CREATE FUNCTION end_during_progress() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             DELETE FROM sessions WHERE person_id = NEW.person_id;
             RETURN NEW;
         END $$;
         CREATE TRIGGER end_during_progress AFTER UPDATE ON agent_turns
         FOR EACH ROW WHEN (OLD.state = 'searching' AND NEW.state = 'answering')
         EXECUTE FUNCTION end_during_progress();",
    )
    .execute(&pool)
    .await
    .unwrap();
    agent
        .ask(
            access.clone(),
            RequestId::generate(),
            None,
            "Members?",
            documents(),
        )
        .await
        .unwrap();
    let _slots = reserve_slots(&agent, SLOTS).await;
    assert!(matches!(
        agent.conversations(&access).await,
        Err(Error::Unauthenticated)
    ));
    assert_eq!(model.calls.load(Ordering::SeqCst), 0);
}

/// Someone who loses the workspace while the guides are searched has nothing
/// of it sent.
#[sqlx::test(migrations = "../auth/migrations")]
async fn nothing_is_sent_for_someone_who_lost_the_workspace_meanwhile(pool: PgPool) {
    let (agent, _, access, _) = setup(&pool, false, 30).await;
    let auth = agent.0.store.0.clone();
    let lab = access.workspace;
    let (member, hash) = person(&pool, "member").await;
    join(&pool, lab, member, Role::Member).await;
    let model = Arc::new(Fake {
        removed_on_question: Some((auth.clone(), lab, member)),
        ..Fake::default()
    });
    let agent = Agent::with_model(auth, model.clone(), 30);
    let access = agent.access(hash, lab).await.unwrap();
    agent
        .ask(
            access.clone(),
            RequestId::generate(),
            None,
            "What do we know?",
            documents(),
        )
        .await
        .unwrap();
    // Every slot is free again once its worker is done.
    drop(reserve_slots(&agent, SLOTS).await);
    assert!(matches!(
        agent.conversations(&access).await,
        Err(Error::NotFound)
    ));
    assert_eq!(model.calls.load(Ordering::SeqCst), 0);
    let state: String = sqlx::query_scalar("SELECT state FROM agent_turns")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "failed");
}

/// Only what an answer cites is listed: as it streams, what it has cited so
/// far, and once finished without a citation, all that was found for it.
#[test]
fn an_answer_lists_what_it_cites() {
    let sources: Vec<Source> = (1..=3)
        .map(|number| Source {
            number,
            title: format!("Source {number}"),
            url: format!("/docs/{number}"),
        })
        .collect();
    let listed = |state, answer: &str| -> Vec<usize> {
        cited(state, answer, &sources)
            .iter()
            .map(|source| source.number)
            .collect()
    };
    for (answer, numbers) in [
        ("We keep it. [2]", vec![2]),
        ("We keep it [3], and here is why [ 1 , 2 ].", vec![1, 2, 3]),
        ("Both [2][3].", vec![2, 3]),
        ("See [2], though not [9] or [2, x].", vec![2]),
    ] {
        for state in [State::Answering, State::Complete, State::Failed] {
            assert_eq!(listed(state, answer), numbers, "{answer}");
        }
    }
    for answer in ["", "No idea.", "2] is not one, nor is [two] or [", "[99]"] {
        assert_eq!(listed(State::Answering, answer), [0; 0], "{answer}");
        assert_eq!(listed(State::Failed, answer), [0; 0], "{answer}");
        assert_eq!(listed(State::Complete, answer), [1, 2, 3], "{answer}");
        assert_eq!(listed(State::Limited, answer), [1, 2, 3], "{answer}");
    }
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn histories_are_author_private_even_within_one_workspace(pool: PgPool) {
    let (agent, _, access, owner) = setup(&pool, false, 30).await;
    let (id, turns) = ask_finished(&agent, &access, "Who sees a workspace?").await;
    assert_eq!(turns[0].state, State::Complete);
    let (other, hash) = person(&pool, "other").await;
    let auth = &agent.0.store.0;
    telmoni_auth::test_support::join(&pool, access.workspace, other, Role::Member).await;
    let other_access = agent.access(hash, access.workspace).await.unwrap();
    assert!(matches!(
        agent.turns(&other_access, id).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        agent.delete(&other_access, id).await,
        Err(Error::NotFound)
    ));
    let mut tx = auth.scoped(Some(other)).await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_turns")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(
        count, 0,
        "the policy, independently of the service, hides another author's rows"
    );
    tx.rollback().await.unwrap();
    let elsewhere = auth.create_workspace(owner, "Other").await.unwrap().id;
    let wrong_workspace = agent.access(access.session, elsewhere).await.unwrap();
    assert!(matches!(
        agent.turns(&wrong_workspace, id).await,
        Err(Error::NotFound)
    ));
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn deleting_history_does_not_reset_usage_and_retention_runs_disabled(pool: PgPool) {
    let (agent, _, access, _) = setup(&pool, false, 1).await;
    let (id, _) = ask_finished(&agent, &access, "First question").await;
    agent.delete(&access, id).await.unwrap();
    assert!(matches!(
        agent
            .ask(
                access.clone(),
                RequestId::generate(),
                None,
                "Second question",
                documents()
            )
            .await,
        Err(Error::Forbidden(_))
    ));
    let disabled = Agent::disabled(agent.0.store.0.clone());
    sqlx::query("UPDATE agent_usage SET asked_at = now()-interval '31 days'")
        .execute(&pool)
        .await
        .unwrap();
    let mut held = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE agent_usage IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let capture = Capture::start();
    let pending = cleanup(&disabled.0.store, 1, Duration::from_millis(10));
    tokio::pin!(pending);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut pending)
            .await
            .is_err()
    );
    assert!(capture.text().contains("assistant.prune_slow"));
    held.rollback().await.unwrap();
    pending.await.unwrap();
    assert!(
        capture
            .text()
            .lines()
            .any(|line| line.contains("level=INFO") && line.contains("assistant.pruned"))
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_usage")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

/// The daily cap counts everybody's questions, in every workspace, and
/// lifts as the day rolls on; without one there is no cap.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_daily_cap_counts_everybody_and_lifts_as_the_day_rolls_on(pool: PgPool) {
    let (uncapped, model, owner, _) = setup(&pool, false, 30).await;
    let auth = uncapped.0.store.0.clone();
    let capped = Agent::new(auth.clone(), Some(model), 30, Some(2));
    let (other, hash) = person(&pool, "other").await;
    let theirs = auth.create_workspace(other, "Other").await.unwrap().id;
    let other = capped.access(hash, theirs).await.unwrap();
    for access in [&owner, &other] {
        ask_finished(&capped, access, "A question").await;
    }
    let refused = capped
        .ask(
            owner.clone(),
            RequestId::generate(),
            None,
            "One more",
            documents(),
        )
        .await;
    assert!(
        matches!(&refused, Err(Error::Forbidden(why)) if why.contains("daily limit")),
        "{refused:?}"
    );
    ask_finished(&uncapped, &owner, "No cap here").await;
    sqlx::query("UPDATE agent_usage SET asked_at = now() - interval '25 hours'")
        .execute(&pool)
        .await
        .unwrap();
    capped
        .ask(
            owner.clone(),
            RequestId::generate(),
            None,
            "A new day",
            documents(),
        )
        .await
        .unwrap();
}

async fn occupied_slots(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT app.agent_slots_in_use()")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// An unsuccessful reservation rolls back the charge, the turn and its conversation.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_failed_reservation_can_be_retried_without_a_second_charge(pool: PgPool) {
    let (agent, model, access, _) = setup(&pool, false, 1).await;
    let request = RequestId::generate();
    let ask = async || {
        agent
            .ask(access.clone(), request, None, "Question", documents())
            .await
    };
    sqlx::query("REVOKE INSERT ON agent_slots FROM telmoni_app")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(ask().await, Err(Error::Internal));
    assert_eq!(model.calls.load(Ordering::SeqCst), 0);
    assert_eq!(records(&pool).await, (0, 0, 0));
    assert_eq!(occupied_slots(&pool).await, 0);
    sqlx::query("GRANT INSERT ON agent_slots TO telmoni_app")
        .execute(&pool)
        .await
        .unwrap();
    finished(&agent, &access, ask().await.unwrap()).await;
    assert_eq!(model.calls.load(Ordering::SeqCst), 1);
    assert_eq!(records(&pool).await, (1, 1, 1));
    assert_eq!(occupied_slots(&pool).await, 0);
}

/// Independent workers with no daily cap still share the last response slot.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_last_response_slot_is_shared_across_servers(pool: PgPool) {
    let strict = telmoni_auth::test_support::repeatable_pool(&pool);
    let model = Arc::new(Streaming::default());
    let server = || Agent::with_model(telmoni_auth::test_support::auth(&strict), model.clone(), 30);
    let (first, second) = (server(), server());
    let asker = async |name: &str| {
        let (id, hash) = person(&pool, name).await;
        let workspace = first.0.store.0.create_workspace(id, "Lab").await.unwrap();
        first.access(hash, workspace.id).await.unwrap()
    };
    let mut reserved = Vec::new();
    for n in 1..SLOTS {
        let access = asker(&format!("waiting{n}")).await;
        let store::Admission::Started {
            conversation, turn, ..
        } = first
            .0
            .store
            .begin(&access, RequestId::generate(), None, "Waiting", 30, None)
            .await
            .unwrap()
        else {
            panic!("a new turn")
        };
        reserved.push((access, conversation, turn));
    }
    let a = asker("first").await;
    let b = asker("second").await;
    let request = RequestId::generate();
    let ask = async |agent: &Agent, access: &Access| {
        agent
            .ask(access.clone(), request, None, "Question", documents())
            .await
    };
    let mut held = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(app.agent_questions_lock())")
        .execute(&mut *held)
        .await
        .unwrap();
    let release = async {
        telmoni_auth::test_support::blocked_waiters(&pool, &mut held, 2).await;
        held.commit().await.unwrap();
    };
    let (one, two, ()) = tokio::join!(ask(&first, &a), ask(&second, &b), release);
    let (other, admitted, refused, id, error) = match (one, two) {
        (Ok(id), Err(error)) => (&second, &a, &b, id, error),
        (Err(error), Ok(id)) => (&first, &b, &a, id, error),
        pair => panic!("expected one admission: {pair:?}"),
    };
    assert!(matches!(&error, Error::Forbidden(why) if why.contains("assistant is busy")));
    assert_eq!(ask(other, admitted).await.unwrap(), id);
    let total = i64::from(SLOTS);
    assert_eq!(records(&pool).await, (total, total, total));
    wait_for(Duration::from_secs(5), || {
        model.started.load(Ordering::SeqCst) == 1
    })
    .await;

    // A remote deletion can reach the database before the worker drops its call.
    let (access, conversation, turn) = reserved.pop().unwrap();
    second.delete(&access, conversation).await.unwrap();
    assert_eq!(ask(other, refused).await, Err(error));
    first.0.store.abandon(&access, turn).await.unwrap();
    ask(other, refused).await.unwrap();
    wait_for(Duration::from_secs(5), || {
        model.started.load(Ordering::SeqCst) == 2
    })
    .await;
    first.shutdown().await;
    second.shutdown().await;
    assert_eq!(model.dropped.load(Ordering::SeqCst), 2);
    assert_eq!(occupied_slots(&pool).await, total - 2);
}

/// A different author cannot give back a worker's slot. Account deletion
/// removes its owner, and the deadline frees it even before cleanup runs.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_workers_slot_survives_account_deletion_without_identifying_the_author(pool: PgPool) {
    let (agent, _, access, owner) = setup(&pool, false, 30).await;
    let store = &agent.0.store;
    let store::Admission::Started { turn, .. } = store
        .begin(&access, RequestId::generate(), None, "Question", 30, None)
        .await
        .unwrap()
    else {
        panic!("a new turn")
    };
    let (other, _) = person(&pool, "other").await;
    let mut tx = store.0.scoped(Some(other)).await.unwrap();
    assert_eq!(
        sqlx::query("DELETE FROM agent_slots WHERE turn_id = $1")
            .bind(turn.0)
            .execute(&mut *tx)
            .await
            .unwrap()
            .rows_affected(),
        0
    );
    tx.commit().await.unwrap();
    let phrases = telmoni_auth::test_support::deletion_phrases(&store.0, owner).await;
    store
        .0
        .delete_account(owner, "", "", &phrases)
        .await
        .unwrap();
    assert_eq!(records(&pool).await, (0, 0, 0));
    let status: (bool, i64) =
        sqlx::query_as("SELECT person_id IS NULL, app.agent_slots_in_use() FROM agent_slots")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, (true, 1));
    sqlx::query("UPDATE agent_slots SET deadline = now()")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(occupied_slots(&pool).await, 0);
    store.prune().await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_slots")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// Two askers queued together on the daily cap's lock, at its last place:
/// exactly one is admitted.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_daily_cap_admits_one_of_two_askers_racing_for_its_last_place(pool: PgPool) {
    let (uncapped, model, owner, _) = setup(&pool, false, 30).await;
    let auth = uncapped.0.store.0.clone();
    let (other, hash) = person(&pool, "other").await;
    let theirs = auth.create_workspace(other, "Other").await.unwrap().id;
    let first = Agent::new(auth.clone(), Some(model.clone()), 30, Some(1));
    let second = Agent::new(auth, Some(model), 30, Some(1));
    let other = second.access(hash, theirs).await.unwrap();
    let mut holder = pool.acquire().await.unwrap();
    sqlx::query("SELECT pg_advisory_lock(app.agent_questions_lock())")
        .execute(&mut *holder)
        .await
        .unwrap();
    let release = async {
        // Both askers wait on the cap's lock.
        telmoni_auth::test_support::blocked_waiters(&pool, &mut holder, 2).await;
        sqlx::query("SELECT pg_advisory_unlock(app.agent_questions_lock())")
            .execute(&mut *holder)
            .await
            .unwrap();
    };
    let (a, b, ()) = tokio::join!(
        first.ask(
            owner.clone(),
            RequestId::generate(),
            None,
            "One",
            documents()
        ),
        second.ask(
            other.clone(),
            RequestId::generate(),
            None,
            "Two",
            documents()
        ),
        release,
    );
    assert_ne!(a.is_ok(), b.is_ok(), "{a:?} {b:?}");
    let refused = a.err().or(b.err()).unwrap();
    assert!(
        matches!(&refused, Error::Forbidden(why) if why.contains("daily limit")),
        "{refused:?}"
    );
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn concurrent_replicas_cannot_start_two_turns_and_stop_drops_model_work(pool: PgPool) {
    let (agent, model, access, _) = setup(&pool, true, 30).await;
    let other = Agent::with_model(agent.0.store.0.clone(), model.clone(), 30);
    let (a, b) = tokio::join!(
        agent.ask(
            access.clone(),
            RequestId::generate(),
            None,
            "One",
            documents()
        ),
        other.ask(
            access.clone(),
            RequestId::generate(),
            None,
            "Two",
            documents()
        )
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let id = a.or(b).unwrap();
    wait_for(Duration::from_secs(10), || {
        model.calls.load(Ordering::SeqCst) > 0
    })
    .await;
    agent.stop(&access, id).await.unwrap();
    wait_for(Duration::from_secs(5), || {
        model.dropped.load(Ordering::SeqCst) > 0
    })
    .await;
    assert_eq!(model.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        agent.turns(&access, id).await.unwrap()[0].state,
        State::Stopped
    );
}

/// A Stop the run's own writes notice, mid-stream or at its last write,
/// ends the run elsewhere and keeps the stopped turn's text.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_stop_seen_by_a_write_ends_the_run_elsewhere(pool: PgPool) {
    let (agent, _, access, _) = setup(&pool, false, 30).await;
    for steady in [true, false] {
        let model = Streaming {
            steady,
            ..Streaming::default()
        };
        let store::Admission::Started {
            conversation,
            turn,
            history,
            ..
        } = agent
            .0
            .store
            .begin(&access, RequestId::generate(), None, "Question", 30, None)
            .await
            .unwrap()
        else {
            panic!("a new request")
        };
        // The run alone, without the poll that would also notice the Stop.
        let run = agent.run(&access, turn, &model, "Question", history, documents());
        let stop = async {
            streaming_written(&pool, turn).await;
            agent.stop(&access, conversation).await.unwrap();
            model.release.notify_one();
        };
        let (outcome, ()) = tokio::join!(run, stop);
        assert!(
            matches!(outcome, Ok(Outcome::EndedElsewhere)),
            "steady {steady}: {outcome:?}"
        );
        let (state, answer) = stored(&pool, turn).await;
        assert_eq!(state, "stopped", "steady {steady}");
        assert!(answer.starts_with("Word."), "steady {steady}: {answer}");
        assert_ne!(answer, "Word. Done.", "a finished answer stays unwritten");
        assert_eq!(model.dropped.load(Ordering::SeqCst), 1);
    }
}

/// However it is noticed, a Stop mid-answer is logged as an interruption,
/// never as a finish, and the question stays out of the log.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_stop_mid_answer_is_logged_as_interrupted(pool: PgPool) {
    let capture = Capture::start();
    let (setup_agent, _, access, _) = setup(&pool, false, 30).await;
    let model = Arc::new(Streaming {
        steady: true,
        ..Streaming::default()
    });
    let agent = Agent::with_model(setup_agent.0.store.0.clone(), model.clone(), 30);
    let question = "A question nobody logs";
    let id = agent
        .ask(
            access.clone(),
            RequestId::generate(),
            None,
            question,
            documents(),
        )
        .await
        .unwrap();
    wait_for(Duration::from_secs(5), || {
        model.started.load(Ordering::SeqCst) > 0
    })
    .await;
    tokio::time::sleep(UPDATE * 2).await;
    agent.stop(&access, id).await.unwrap();
    wait_for(Duration::from_secs(5), || {
        capture.text().contains("assistant.turn_interrupted")
    })
    .await;
    let logs = capture.text();
    assert!(
        logs.contains("event=\"assistant.turn_interrupted\" validation_failed=false"),
        "{logs}"
    );
    assert!(!logs.contains("assistant.turn_finished"), "{logs}");
    assert!(!logs.contains(question), "{logs}");
    assert_eq!(model.dropped.load(Ordering::SeqCst), 1);
}

/// A stopping server ends its running answers as failed, promptly.
#[sqlx::test(migrations = "../auth/migrations")]
async fn shutdown_fails_running_answers(pool: PgPool) {
    let capture = Capture::start();
    let (agent, model, access, _) = setup(&pool, true, 30).await;
    let id = agent
        .ask(
            access.clone(),
            RequestId::generate(),
            None,
            "Question",
            documents(),
        )
        .await
        .unwrap();
    wait_for(Duration::from_secs(5), || {
        model.calls.load(Ordering::SeqCst) > 0
    })
    .await;
    let stopping = Instant::now();
    agent.shutdown().await;
    assert!(
        stopping.elapsed() < SHUTDOWN_GRACE,
        "{:?}",
        stopping.elapsed()
    );
    assert_eq!(model.dropped.load(Ordering::SeqCst), 1);
    assert_eq!(
        agent.turns(&access, id).await.unwrap()[0].state,
        State::Failed
    );
    assert!(
        capture
            .text()
            .contains("event=\"assistant.turn_shut_down\""),
        "{}",
        capture.text()
    );
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn revoked_sessions_stop_background_work_and_hide_history(pool: PgPool) {
    let (agent, model, access, _) = setup(&pool, true, 30).await;
    let request = RequestId::generate();
    let id = agent
        .ask(access.clone(), request, None, "Question", documents())
        .await
        .unwrap();
    wait_for(Duration::from_secs(10), || {
        model.calls.load(Ordering::SeqCst) > 0
    })
    .await;
    sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
        .bind(access.session.as_bytes())
        .execute(&pool)
        .await
        .unwrap();
    wait_for(Duration::from_secs(5), || {
        model.dropped.load(Ordering::SeqCst) > 0
    })
    .await;
    assert!(matches!(
        agent.turns(&access, id).await,
        Err(Error::Unauthenticated)
    ));
    let _slots = reserve_slots(&agent, SLOTS).await;
    assert_eq!(
        agent
            .ask(access, request, None, "Question", documents())
            .await,
        Err(Error::Unauthenticated)
    );
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn replayed_forms_reopen_the_same_turn_without_charging_again(pool: PgPool) {
    let (agent, model, access, _) = setup(&pool, false, 1).await;
    let request = RequestId::generate();
    let id = agent
        .ask(access.clone(), request, None, "Question", documents())
        .await
        .unwrap();
    finished(&agent, &access, id).await;
    assert_eq!(
        agent
            .ask(access.clone(), request, None, "Question", documents())
            .await
            .unwrap(),
        id
    );
    assert_eq!(model.calls.load(Ordering::SeqCst), 1);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_usage")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert!(
        agent
            .ask(access.clone(), request, None, "Different", documents())
            .await
            .is_err()
    );
    // With every slot taken a new form is turned away; this one starts nothing.
    let slots = reserve_slots(&agent, SLOTS).await;
    for (target, question) in [
        (None, "Changed"),
        (Some(ConversationId::generate()), "Question"),
    ] {
        assert!(matches!(
            agent
                .ask(access.clone(), request, target, question, documents())
                .await,
            Err(Error::Conflict(_))
        ));
    }
    assert_eq!(
        agent
            .ask(access.clone(), request, None, "Question", documents())
            .await
            .unwrap(),
        id
    );
    let busy = agent
        .ask(
            access.clone(),
            RequestId::generate(),
            None,
            "Another",
            documents(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        busy.to_string(),
        "The assistant is busy. Please try again shortly."
    );
    assert_eq!(model.calls.load(Ordering::SeqCst), 1);
    agent.delete(&access, id).await.unwrap();
    let gone = agent
        .ask(access.clone(), request, None, "Question", documents())
        .await;
    assert!(matches!(gone, Err(Error::Conflict(_))));
    drop(slots);
    assert_eq!(
        agent
            .ask(access, request, None, "Question", documents())
            .await,
        gone
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM agent_usage")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
}

/// A replay waits when the first copy has reserved the last slot but has yet to commit.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_replay_can_arrive_while_the_first_form_is_being_admitted(pool: PgPool) {
    let (agent, model, access, _) = setup(&pool, false, 30).await;
    let agent = Agent::new(agent.0.store.0.clone(), Some(model.clone()), 30, Some(1));
    let _reserved = reserve_slots(&agent, SLOTS - 1).await;
    let request = RequestId::generate();
    let ask = async || {
        agent
            .ask(access.clone(), request, None, "Question", documents())
            .await
    };
    let mut held = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(app.agent_questions_lock())")
        .execute(&mut *held)
        .await
        .unwrap();
    let resend = async {
        telmoni_auth::test_support::blocked_on_lock(&pool, &mut held).await;
        let release = async {
            // Both copies are queued: the original for the allowance, the resend for its author.
            telmoni_auth::test_support::blocked_waiters(&pool, &mut held, 2).await;
            held.commit().await.unwrap();
        };
        tokio::join!(ask(), release).0
    };
    let (first, second) = tokio::join!(ask(), resend);
    let id = first.unwrap();
    assert_eq!(second.unwrap(), id);
    assert_eq!(finished(&agent, &access, id).await.len(), 1);
    assert_eq!(model.calls.load(Ordering::SeqCst), 1);
}

/// A replay waiting for its author rechecks history expiry and session revocation.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_waiting_replay_rechecks_expiry_and_session(pool: PgPool) {
    let (agent, model, access, owner) = setup(&pool, false, 30).await;
    let request = RequestId::generate();
    let ask = async || {
        agent
            .ask(access.clone(), request, None, "Question", documents())
            .await
    };
    let id = ask().await.unwrap();
    finished(&agent, &access, id).await;
    let _slots = reserve_slots(&agent, SLOTS).await;
    for expected in [Error::NotFound, Error::Unauthenticated] {
        let mut held = pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM persons WHERE id = $1 FOR NO KEY UPDATE")
            .bind(owner.0)
            .execute(&mut *held)
            .await
            .unwrap();
        let expire = async {
            telmoni_auth::test_support::blocked_on_lock(&pool, &mut held).await;
            if expected == Error::NotFound {
                sqlx::query("UPDATE agent_conversations SET updated_at = clock_timestamp() - app.agent_history_window() WHERE id = $1")
                    .bind(id.0).execute(&mut *held).await.unwrap();
            } else {
                sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
                    .bind(access.session.as_bytes())
                    .execute(&mut *held)
                    .await
                    .unwrap();
            }
            held.commit().await.unwrap();
        };
        let (replayed, ()) = tokio::join!(ask(), expire);
        assert_eq!(replayed, Err(expected));
    }
    assert_eq!(model.calls.load(Ordering::SeqCst), 1);
}

/// A follow-up carries the newest completed turns that fit its byte budget,
/// oldest first, and never an unfinished or failed one.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_follow_up_carries_the_newest_completed_turns_that_fit(pool: PgPool) {
    let (agent, model, access, _) = setup(&pool, false, 1000).await;
    let store = &agent.0.store;
    // Earlier turns written through the store; `None` fails one.
    let converse = async |turns: &[(&str, Option<String>)]| {
        let mut conversation = None;
        for (question, answer) in turns {
            let store::Admission::Started {
                conversation: id,
                turn,
                ..
            } = store
                .begin(
                    &access,
                    RequestId::generate(),
                    conversation,
                    question,
                    1000,
                    None,
                )
                .await
                .unwrap()
            else {
                panic!("a new request")
            };
            conversation = Some(id);
            let (state, text) = match answer {
                Some(answer) => (State::Complete, answer.as_str()),
                None => (State::Failed, "Partial"),
            };
            assert!(
                store
                    .progress(&access, turn, state, text, &[])
                    .await
                    .unwrap()
            );
        }
        let follow_up = agent
            .ask(
                access.clone(),
                RequestId::generate(),
                conversation,
                "Next?",
                documents(),
            )
            .await
            .unwrap();
        finished(&agent, &access, follow_up).await;
        model.histories.lock().unwrap().pop().unwrap()
    };
    let said = |pairs: &[(&str, &str)]| {
        let mut messages = Vec::new();
        for (question, answer) in pairs {
            messages.push(Message {
                role: Speaker::User,
                content: (*question).to_owned(),
            });
            messages.push(Message {
                role: Speaker::Assistant,
                content: (*answer).to_owned(),
            });
        }
        messages.push(Message {
            role: Speaker::User,
            content: "Next?".into(),
        });
        messages
    };
    let mut turns: Vec<(String, Option<String>)> = (0..8)
        .map(|i| (format!("Q{i}"), Some(format!("A{i}"))))
        .collect();
    turns[6].1 = None;
    let turns: Vec<_> = turns.iter().map(|(q, a)| (q.as_str(), a.clone())).collect();
    assert_eq!(
        converse(&turns).await,
        said(&[
            ("Q1", "A1"),
            ("Q2", "A2"),
            ("Q3", "A3"),
            ("Q4", "A4"),
            ("Q5", "A5"),
            ("Q7", "A7")
        ]),
        "the newest {} completed turns",
        store::HISTORY_TURNS
    );
    // A turn past the byte budget ends the history there, older ones included.
    let large = "x".repeat(store::HISTORY_BYTES);
    assert_eq!(
        converse(&[
            ("Q0", Some("A0".into())),
            ("Q1", Some(large)),
            ("Q2", Some("A2".into())),
            ("Q3", Some("A3".into())),
        ])
        .await,
        said(&[("Q2", "A2"), ("Q3", "A3")])
    );
}

/// A conversation takes no follow-up once it is full, or once its history
/// has expired.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_full_or_expired_conversation_takes_no_follow_up(pool: PgPool) {
    let (agent, _, access, _) = setup(&pool, false, 1000).await;
    let (id, _) = ask_finished(&agent, &access, "Question").await;
    let follow_up = async || {
        agent
            .ask(
                access.clone(),
                RequestId::generate(),
                Some(id),
                "Next?",
                documents(),
            )
            .await
    };
    // The earlier turns' content is not the point: fill it in the table.
    sqlx::query(
        "INSERT INTO agent_turns
           (id, conversation_id, person_id, opening, question, request_id, state, deadline)
         SELECT gen_random_uuid(), conversation_id, person_id, false, 'Earlier',
                gen_random_uuid(), 'complete', now()
         FROM agent_turns, generate_series(2, $1) WHERE conversation_id = $2",
    )
    .bind(store::MAX_TURNS)
    .bind(id.0)
    .execute(&pool)
    .await
    .unwrap();
    let full = follow_up().await;
    assert!(
        matches!(&full, Err(Error::Invalid(why)) if why.contains("full")),
        "{full:?}"
    );
    sqlx::query(
        "DELETE FROM agent_turns WHERE id = (
           SELECT id FROM agent_turns WHERE conversation_id = $1 AND question = 'Earlier' LIMIT 1
         )",
    )
    .bind(id.0)
    .execute(&pool)
    .await
    .unwrap();
    // A minute either side of the window's edge.
    let age = async |minutes: f64| {
        sqlx::query(
            "UPDATE agent_conversations
             SET updated_at = now() - app.agent_history_window() + $1 * interval '1 minute'",
        )
        .bind(minutes)
        .execute(&pool)
        .await
        .unwrap();
    };
    age(-1.0).await;
    assert!(matches!(follow_up().await, Err(Error::NotFound)));
    age(1.0).await;
    let turns = finished(&agent, &access, follow_up().await.unwrap()).await;
    assert_eq!(turns.len(), usize::try_from(store::MAX_TURNS).unwrap());
}

/// A turn whose worker died reads failed past its deadline, frees its
/// author, and is recorded failed by admission or prune. A live turn's
/// deadline falls past its worker's own timeout.
#[sqlx::test(migrations = "../auth/migrations")]
async fn an_expired_turn_reads_failed_and_frees_its_author(pool: PgPool) {
    let (agent, _, access, _) = setup(&pool, false, 30).await;
    let begin = async || {
        let admission = agent
            .0
            .store
            .begin(&access, RequestId::generate(), None, "Question", 30, None)
            .await;
        match admission {
            Ok(store::Admission::Started {
                conversation, turn, ..
            }) => Ok((conversation, turn)),
            Ok(store::Admission::Existing(_)) => panic!("a new request"),
            Err(error) => Err(error),
        }
    };
    let (conversation, turn) = begin().await.unwrap();
    let left: f64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM deadline - now())::float8 FROM agent_turns WHERE id = $1",
    )
    .bind(turn.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    let bound = (TURN_TIMEOUT + store::DEADLINE_MARGIN).as_secs_f64();
    assert!(left > TURN_TIMEOUT.as_secs_f64() && left <= bound, "{left}");
    let reserved: bool = sqlx::query_scalar(
        "SELECT s.deadline = t.deadline FROM agent_turns t
         JOIN agent_slots s ON s.turn_id = t.id WHERE t.id = $1",
    )
    .bind(turn.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(reserved);
    let overdue = agent
        .drive(&access, turn, Instant::now(), async {
            panic!("a worker dispatched after its deadline contacted the model")
        })
        .await;
    assert!(matches!(overdue, Ending::TimedOut));
    assert!(matches!(begin().await, Err(Error::Conflict(_))));
    let expire = async || {
        sqlx::query("UPDATE agent_turns SET deadline = now() - interval '1 second'")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE agent_slots SET deadline = now() - interval '1 second'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(occupied_slots(&pool).await, 0);
    };
    expire().await;
    assert_eq!(
        agent.turns(&access, conversation).await.unwrap()[0].state,
        State::Failed
    );
    assert_eq!(stored(&pool, turn).await.0, "searching");
    agent.stop(&access, conversation).await.unwrap();
    assert_eq!(
        agent.turns(&access, conversation).await.unwrap()[0].state,
        State::Failed,
        "a late Stop preserves the failure shown before cleanup"
    );
    let (_, next) = begin().await.unwrap();
    assert_eq!(stored(&pool, turn).await.0, "failed", "admission frees it");
    expire().await;
    agent.0.store.prune().await.unwrap();
    assert_eq!(stored(&pool, next).await.0, "failed", "prune frees it");
}

/// Stop and worker writes recheck the deadline after obtaining the turn lock.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_waiting_writer_cannot_overwrite_an_elapsed_deadline(pool: PgPool) {
    let (agent, _, access, _) = setup(&pool, false, 30).await;
    let store = &agent.0.store;
    for stop in [true, false] {
        let store::Admission::Started {
            conversation, turn, ..
        } = store
            .begin(&access, RequestId::generate(), None, "Question", 30, None)
            .await
            .unwrap()
        else {
            panic!("a new request")
        };
        let mut held = pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM agent_turns WHERE id = $1 FOR UPDATE")
            .bind(turn.0)
            .execute(&mut *held)
            .await
            .unwrap();
        let expire = async {
            telmoni_auth::test_support::blocked_on_lock(&pool, &mut held).await;
            sqlx::query("UPDATE agent_turns SET deadline = clock_timestamp() WHERE id = $1")
                .bind(turn.0)
                .execute(&mut *held)
                .await
                .unwrap();
            held.commit().await.unwrap();
        };
        let write = async {
            if stop {
                agent.stop(&access, conversation).await.unwrap();
            } else {
                assert!(
                    !store
                        .progress(&access, turn, State::Complete, "Late", &[])
                        .await
                        .unwrap()
                );
            }
        };
        tokio::join!(expire, write);
        let turns = agent.turns(&access, conversation).await.unwrap();
        assert_eq!(turns[0].state, State::Failed);
        assert!(turns[0].answer.is_empty());
    }
}

/// Retrieval ranks a passage sharing the question's words above one only
/// nearer in meaning.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_word_match_outranks_a_nearer_meaning(pool: PgPool) {
    struct Meaning;
    #[async_trait]
    impl Model for Meaning {
        fn embedding_key(&self) -> String {
            "test-embedding".into()
        }
        async fn embed(&self, texts: &[String]) -> Result<Vec<Embedding>, Error> {
            // The zebra passage points one way; everything else, the question
            // included, another.
            let along = |axis: usize| {
                let mut values = vec![0.0; DIMENSIONS];
                values[axis] = 1.0;
                Embedding::new(values).unwrap()
            };
            Ok(texts
                .iter()
                .map(|text| along(usize::from(!text.starts_with("Zebra\n"))))
                .collect())
        }
        async fn answer(
            &self,
            _: &str,
            _: &[Message],
            _: watch::Sender<String>,
        ) -> Result<model::Answer, Error> {
            unreachable!("retrieval only")
        }
    }
    let auth = telmoni_auth::test_support::auth(&pool);
    let page = |title: &str, url: &str, text: &str| Document {
        title: title.into(),
        url: url.into(),
        text: text.into(),
    };
    let documents = [
        page("Other", "/docs/other", "Members of a workspace."),
        page("Zebra", "/docs/zebra", "Zebra crossings are striped."),
    ];
    let found = docs::search(&auth, &Meaning, &documents, "zebra", &Mutex::new(()))
        .await
        .unwrap();
    let urls: Vec<_> = found.iter().map(|found| found.url.as_str()).collect();
    assert_eq!(urls, ["/docs/zebra", "/docs/other"]);
}

/// The window and the form lifetime the docs state are the ones the database uses.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_history_window_is_the_documented_one(pool: PgPool) {
    let same: bool = sqlx::query_scalar(
        "SELECT app.agent_history_window() = make_interval(days => $1)
            AND app.agent_form_lifetime() = make_interval(days => $2)",
    )
    .bind(i32::try_from(HISTORY_DAYS).unwrap())
    .bind(i32::try_from(FORM_DAYS).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(same);
}

/// A form id as the app mints one (UUID version 7), dated `ago` before now.
fn form_minted(ago: Duration) -> RequestId {
    form_dated(std::time::SystemTime::now() - ago)
}

fn form_dated(at: std::time::SystemTime) -> RequestId {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let millis = at
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    format!(
        "{:08x}-{:04x}-7000-8000-{:012x}",
        millis >> 16,
        millis & 0xffff,
        NEXT.fetch_add(1, Ordering::SeqCst)
    )
    .parse()
    .unwrap()
}

/// How many conversations, turns and usage receipts exist, past the policies.
async fn records(pool: &PgPool) -> (i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM agent_conversations), (SELECT count(*) FROM agent_turns),
                (SELECT count(*) FROM agent_usage)",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The same request id is the same form only with the same question and the
/// same conversation, or none: with a slot free or with none.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_form_sent_again_must_name_the_same_conversation_or_none(pool: PgPool) {
    let (agent, model, access, _) = setup(&pool, false, 30).await;
    let (opening, follow_up) = (RequestId::generate(), RequestId::generate());
    let ask = async |request, conversation, question: &'static str| {
        agent
            .ask(access.clone(), request, conversation, question, documents())
            .await
    };
    let id = ask(opening, None, "Question").await.unwrap();
    finished(&agent, &access, id).await;
    assert_eq!(ask(follow_up, Some(id), "Next?").await.unwrap(), id);
    finished(&agent, &access, id).await;
    let other = ask_finished(&agent, &access, "Elsewhere").await.0;
    for saturated in [false, true] {
        let _slots = if saturated {
            Some(reserve_slots(&agent, SLOTS).await)
        } else {
            None
        };
        for (request, conversation, question) in [
            (opening, Some(id), "Question"),
            (opening, Some(other), "Question"),
            (opening, None, "Next?"),
            (follow_up, None, "Next?"),
            (follow_up, Some(other), "Next?"),
            (follow_up, Some(id), "Question"),
        ] {
            let changed = ask(request, conversation, question).await;
            assert!(
                matches!(changed, Err(Error::Conflict(_))),
                "saturated: {saturated}, {conversation:?}, {question}: {changed:?}"
            );
        }
        assert_eq!(ask(opening, None, "Question").await.unwrap(), id);
        assert_eq!(ask(follow_up, Some(id), "Next?").await.unwrap(), id);
    }
    assert_eq!(model.calls.load(Ordering::SeqCst), 3);
    assert_eq!(records(&pool).await, (2, 3, 3));
}

/// A form outlives neither its lifetime nor its records: once cleanup has
/// removed its turn and its receipt, sending it again starts and charges nothing.
#[sqlx::test(migrations = "../auth/migrations")]
async fn an_old_form_is_refused_once_cleanup_has_removed_its_records(pool: PgPool) {
    const LEFT: Duration = Duration::from_secs(4);
    let (agent, model, access, _) = setup(&pool, false, 30).await;
    let lifetime = Duration::from_secs(u64::from(FORM_DAYS) * 24 * 60 * 60);
    let minted = std::time::SystemTime::now() - (lifetime - LEFT);
    let request = form_dated(minted);
    let ask = async |request| {
        agent
            .ask(access.clone(), request, None, "Question", documents())
            .await
    };
    let id = ask(request).await.unwrap();
    finished(&agent, &access, id).await;
    assert_eq!(
        ask(request).await.unwrap(),
        id,
        "its history is still shown"
    );
    sqlx::query(
        "WITH aged AS (UPDATE agent_conversations SET updated_at = now() - interval '31 days')
         UPDATE agent_usage SET asked_at = now() - interval '31 days'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(ask(request).await, Err(Error::NotFound));
    agent.0.store.prune().await.unwrap();
    assert_eq!(
        records(&pool).await,
        (0, 0, 0),
        "cleanup removed every record"
    );
    tokio::time::sleep(LEFT + Duration::from_millis(500)).await;
    assert!(minted.elapsed().unwrap() > lifetime);
    let expired = Error::Conflict("This form has expired. Reload before asking a question.".into());
    assert_eq!(ask(request).await, Err(expired.clone()));
    let slots = reserve_slots(&agent, SLOTS).await;
    assert_eq!(
        ask(request).await,
        Err(expired.clone()),
        "with no slot free"
    );
    drop(slots);
    // No id can claim more time: one dated ahead, or one the app never minted.
    let ahead = form_dated(std::time::SystemTime::now() + Duration::from_secs(60 * 60));
    let unminted: RequestId = "5f0c2b1e-8a43-4c7d-9e21-3b6a7d8c9e0f".parse().unwrap();
    for request in [ahead, unminted, form_minted(lifetime + LEFT)] {
        assert_eq!(ask(request).await, Err(expired.clone()), "{request}");
    }
    assert_eq!(records(&pool).await, (0, 0, 0));
    assert_eq!(model.calls.load(Ordering::SeqCst), 1);
    // A server's clock a little ahead of the database's still mints good forms.
    let skewed = form_dated(std::time::SystemTime::now() + Duration::from_secs(60));
    let id = ask(skewed).await.unwrap();
    finished(&agent, &access, id).await;
    assert_eq!(records(&pool).await, (1, 1, 1));
}

/// Cleanup keeps a receipt for the form lifetime and the clock allowance
/// together, so none goes while a form it answers for could still be sent.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_receipt_outlasts_every_form_it_answers_for(pool: PgPool) {
    let (agent, _, access, _) = setup(&pool, false, 30).await;
    let id = ask_finished(&agent, &access, "Question").await.0;
    agent.delete(&access, id).await.unwrap();
    for (minutes, left) in [(-1.0, 1), (1.0, 0)] {
        sqlx::query(
            "UPDATE agent_usage SET asked_at = now() - app.agent_form_lifetime()
               - app.agent_form_skew() - $1 * interval '1 minute'",
        )
        .bind(minutes)
        .execute(&pool)
        .await
        .unwrap();
        agent.0.store.prune().await.unwrap();
        assert_eq!(records(&pool).await, (0, 0, left), "{minutes} minutes past");
    }
}

/// Two people at the daily cap's last place, where the database defaults to
/// REPEATABLE READ: one is admitted and charged once, at the time it was let in.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_last_daily_place_goes_to_one_asker_under_repeatable_read(pool: PgPool) {
    let strict = telmoni_auth::test_support::repeatable_pool(&pool);
    let (uncapped, model, owner, _) = setup(&strict, false, 30).await;
    let auth = uncapped.0.store.0.clone();
    let (other, hash) = person(&pool, "other").await;
    let theirs = auth.create_workspace(other, "Other").await.unwrap().id;
    let capped = Agent::new(auth, Some(model.clone()), 30, Some(1));
    let other = capped.access(hash, theirs).await.unwrap();
    let mut holder = pool.acquire().await.unwrap();
    sqlx::query("SELECT pg_advisory_lock(app.agent_questions_lock())")
        .execute(&mut *holder)
        .await
        .unwrap();
    let release = async {
        // Both askers wait on the cap's lock.
        telmoni_auth::test_support::blocked_waiters(&pool, &mut holder, 2).await;
        // Long enough to tell the charge's time from its transaction's start.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let released: f64 = sqlx::query_scalar(
            "SELECT extract(epoch FROM clock_timestamp())::float8
             FROM pg_advisory_unlock(app.agent_questions_lock())",
        )
        .fetch_one(&mut *holder)
        .await
        .unwrap();
        released
    };
    let ask = async |access: &Access, question| {
        capped
            .ask(
                access.clone(),
                RequestId::generate(),
                None,
                question,
                documents(),
            )
            .await
    };
    let (a, b, released) = tokio::join!(ask(&owner, "One"), ask(&other, "Two"), release);
    assert_ne!(a.is_ok(), b.is_ok(), "{a:?} {b:?}");
    let (winner, admitted) = match (&a, &b) {
        (Ok(id), _) => (&owner, *id),
        (_, Ok(id)) => (&other, *id),
        _ => unreachable!(),
    };
    let refused = a.err().or(b.err()).unwrap();
    assert!(
        matches!(&refused, Error::Forbidden(why) if why.contains("daily limit")),
        "{refused:?}"
    );
    finished(&capped, winner, admitted).await;
    assert_eq!(records(&pool).await, (1, 1, 1));
    assert_eq!(model.calls.load(Ordering::SeqCst), 1);
    let asked: f64 =
        sqlx::query_scalar("SELECT extract(epoch FROM asked_at)::float8 FROM agent_usage")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(asked >= released, "charged {asked}, let in {released}");
}

/// With no slot free and REPEATABLE READ the default, a form sent again
/// still sees the admission it waited behind.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_saturated_replay_sees_the_admission_it_waited_for(pool: PgPool) {
    let strict = telmoni_auth::test_support::repeatable_pool(&pool);
    let (agent, model, access, owner) = setup(&strict, false, 30).await;
    let _slots = reserve_slots(&agent, SLOTS).await;
    let request = RequestId::generate();
    let conversation = ConversationId::generate();
    let mut held = pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM persons WHERE id = $1 FOR NO KEY UPDATE")
        .bind(owner.0)
        .execute(&mut *held)
        .await
        .unwrap();
    // The first copy's admission, committed while the second waits for its author.
    let admit = async {
        telmoni_auth::test_support::blocked_on_lock(&pool, &mut held).await;
        sqlx::query(
            "WITH opened AS (
               INSERT INTO agent_conversations (id, person_id, workspace_id, title)
               VALUES ($1, $2, $3, 'Question')
             ), charged AS (
               INSERT INTO agent_usage (id, person_id, request_id) VALUES ($1, $2, $4)
             )
             INSERT INTO agent_turns
               (id, conversation_id, person_id, opening, question, request_id, state, deadline)
             VALUES ($1, $1, $2, true, 'Question', $4, 'complete', now())",
        )
        .bind(conversation.0)
        .bind(owner.0)
        .bind(access.workspace.0)
        .bind(request.0)
        .execute(&mut *held)
        .await
        .unwrap();
        held.commit().await.unwrap();
    };
    let (replayed, ()) = tokio::join!(
        agent.ask(access.clone(), request, None, "Question", documents()),
        admit
    );
    assert_eq!(replayed, Ok(conversation));
    assert_eq!(records(&pool).await, (1, 1, 1));
    assert_eq!(model.calls.load(Ordering::SeqCst), 0);
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn a_workspaces_conversations_stay_in_it_and_go_with_it(pool: PgPool) {
    let (agent, _, access, owner) = setup(&pool, false, 30).await;
    let (id, _) = ask_finished(&agent, &access, "Question").await;
    let auth = agent.0.store.0.clone();
    // Another workspace of the same person's opens none of them.
    let elsewhere = auth.create_workspace(owner, "Elsewhere").await.unwrap().id;
    let elsewhere = agent.access(access.session, elsewhere).await.unwrap();
    assert!(matches!(
        agent.turns(&elsewhere, id).await,
        Err(Error::NotFound)
    ));
    auth.delete_workspace(owner, access.workspace, "delete Lab")
        .await
        .unwrap();
    assert!(matches!(
        agent.turns(&access, id).await,
        Err(Error::NotFound)
    ));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_turns")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn a_lost_membership_hides_history_and_an_unfinished_turn_refuses_new_work_cleanly(
    pool: PgPool,
) {
    let (agent, _, owner_access, owner) = setup(&pool, false, 30).await;
    let lab = owner_access.workspace;
    let (member, hash) = person(&pool, "member").await;
    let auth = &agent.0.store.0;
    telmoni_auth::test_support::join(&pool, lab, member, Role::Member).await;
    let mine = auth.create_workspace(member, "Mine").await.unwrap().id;
    let access = agent.access(hash, lab).await.unwrap();
    let other = agent.access(hash, mine).await.unwrap();
    // A persisted run can outlive its worker after a process restart.
    let request = RequestId::generate();
    let store::Admission::Started {
        conversation, turn, ..
    } = agent
        .0
        .store
        .begin(&access, request, None, "Question", 30, None)
        .await
        .unwrap()
    else {
        panic!("new request")
    };
    auth.remove_member(owner, lab, member).await.unwrap();
    assert!(matches!(
        agent.turns(&access, conversation).await,
        Err(Error::NotFound)
    ));
    let slots = reserve_slots(&agent, SLOTS).await;
    assert_eq!(
        agent
            .ask(access.clone(), request, None, "Question", documents())
            .await,
        Err(Error::NotFound)
    );
    assert!(matches!(
        agent
            .ask(other.clone(), request, None, "Question", documents())
            .await,
        Err(Error::Conflict(_))
    ));
    drop(slots);
    assert!(matches!(
        agent
            .0
            .store
            .begin(
                &other,
                RequestId::generate(),
                None,
                "Other question",
                30,
                None
            )
            .await,
        Err(Error::Conflict(_))
    ));
    // Another person cannot use the cancellation helper to end this run.
    agent.0.store.abandon(&owner_access, turn).await.unwrap();
    assert_eq!(stored(&pool, turn).await.0, "searching");
    agent.0.store.abandon(&access, turn).await.unwrap();
    assert_eq!(
        stored(&pool, turn).await.0,
        "failed",
        "revoked access is not an explicit Stop"
    );
    assert!(
        agent
            .0
            .store
            .begin(
                &other,
                RequestId::generate(),
                None,
                "Other question",
                30,
                None
            )
            .await
            .is_ok()
    );
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn expired_history_and_account_deletion_remove_private_records(pool: PgPool) {
    let (agent, model, access, owner) = setup(&pool, false, 30).await;
    let request = RequestId::generate();
    let id = agent
        .ask(access.clone(), request, None, "Question", documents())
        .await
        .unwrap();
    finished(&agent, &access, id).await;
    sqlx::query("UPDATE agent_conversations SET updated_at = now() - interval '31 days'")
        .execute(&pool)
        .await
        .unwrap();
    let disabled = Agent::disabled(agent.0.store.0.clone());
    assert!(disabled.conversations(&access).await.unwrap().is_empty());
    assert!(matches!(
        disabled.turns(&access, id).await,
        Err(Error::NotFound)
    ));
    assert_eq!(
        agent
            .ask(access.clone(), request, None, "Question", documents())
            .await,
        Err(Error::NotFound),
        "replaying a form cannot reopen expired history before pruning"
    );
    let slots = reserve_slots(&agent, SLOTS).await;
    assert_eq!(
        agent
            .ask(access.clone(), request, None, "Question", documents())
            .await,
        Err(Error::NotFound)
    );
    drop(slots);
    assert_eq!(model.calls.load(Ordering::SeqCst), 1);
    let recorded: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM agent_usage), (SELECT count(*) FROM agent_turns)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        recorded,
        (1, 1),
        "the replay charged nothing and began no turn"
    );
    disabled.0.store.prune().await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_turns")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    ask_finished(&agent, &access, "Another question").await;
    let auth = &agent.0.store.0;
    auth.delete_account(
        owner,
        "",
        "delete",
        &telmoni_auth::test_support::deletion_phrases(auth, owner).await,
    )
    .await
    .unwrap();
    let count: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM agent_conversations)
              + (SELECT count(*) FROM agent_turns)
              + (SELECT count(*) FROM agent_usage)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 0);
}

/// Asks in the workspace while its deletion waits to commit, then commits it.
async fn ask_while_deleted(
    pool: &PgPool,
    agent: &Agent,
    access: &Access,
    conversation: Option<ConversationId>,
) -> Result<ConversationId, Error> {
    let mut deleting = pool.begin().await.unwrap();
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
        .bind(access.workspace.0)
        .execute(&mut *deleting)
        .await
        .unwrap();
    let asking = tokio::spawn({
        let (agent, access) = (agent.clone(), access.clone());
        async move {
            agent
                .ask(
                    access,
                    RequestId::generate(),
                    conversation,
                    "Another question",
                    documents(),
                )
                .await
        }
    });
    telmoni_auth::test_support::blocked_on_lock(pool, &mut deleting).await;
    deleting.commit().await.unwrap();
    asking.await.unwrap()
}

/// A first question that waited for its workspace's deletion finds it gone, and says so plainly.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_first_question_that_loses_to_its_workspaces_deletion_is_not_found(pool: PgPool) {
    let capture = Capture::start();
    let (agent, _, access, _) = setup(&pool, false, 30).await;
    assert_eq!(
        ask_while_deleted(&pool, &agent, &access, None).await,
        Err(Error::NotFound)
    );
    let logs = capture.text();
    assert!(!logs.contains("database.failed"), "{logs}");
}

/// So does a follow-up in a conversation the deletion takes with it.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_follow_up_that_loses_to_its_workspaces_deletion_is_not_found(pool: PgPool) {
    let capture = Capture::start();
    let (agent, _, access, _) = setup(&pool, false, 30).await;
    let (conversation, _) = ask_finished(&agent, &access, "A question").await;
    assert_eq!(
        ask_while_deleted(&pool, &agent, &access, Some(conversation)).await,
        Err(Error::NotFound)
    );
    let logs = capture.text();
    assert!(!logs.contains("database.failed"), "{logs}");
}

/// Holds the first write it is asked about until released, so a question
/// waits there with what its admission holds.
#[derive(Default)]
struct Paused {
    reached: tokio::sync::Notify,
    release: tokio::sync::Notify,
    passed: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl telmoni_auth::Entitlements for Paused {
    async fn write_restriction(
        &self,
        _: &mut sqlx::PgConnection,
        _: WorkspaceId,
    ) -> Result<Option<String>, Error> {
        if !self.passed.swap(true, Ordering::SeqCst) {
            self.reached.notify_one();
            self.release.notified().await;
        }
        Ok(None)
    }
}

/// A first question, and the deletion of the workspace it is asked in, which
/// is also the asker's home: both take the workspace before the asker's row,
/// so one waits for the other and neither deadlocks.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_question_and_its_home_workspaces_deletion_do_not_deadlock(pool: PgPool) {
    let paused = Arc::new(Paused::default());
    let auth = Auth::new(pool.clone(), None, paused.clone());
    let (owner, hash) = person(&pool, "owner").await;
    let lab = auth.create_workspace(owner, "Lab").await.unwrap().id;
    auth.set_home_workspace(owner, Some(lab)).await.unwrap();
    let agent = Agent::with_model(auth, Arc::new(Fake::default()), 30);
    let access = agent.access(hash, lab).await.unwrap();
    let asking = tokio::spawn({
        let agent = agent.clone();
        async move {
            agent
                .ask(
                    access,
                    RequestId::generate(),
                    None,
                    "A question",
                    documents(),
                )
                .await
        }
    });
    paused.reached.notified().await;
    let deleting = tokio::spawn({
        let pool = pool.clone();
        async move {
            sqlx::query("DELETE FROM workspaces WHERE id = $1")
                .bind(lab.0)
                .execute(&pool)
                .await
        }
    });
    // The deletion waits on what the question holds.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity
                 WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if waiting > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the deletion waits");
    paused.release.notify_one();
    let asked = asking.await.unwrap();
    let deleted = deleting.await.unwrap();
    assert!(deleted.is_ok(), "{deleted:?}");
    assert!(asked.is_ok(), "{asked:?}");
}
