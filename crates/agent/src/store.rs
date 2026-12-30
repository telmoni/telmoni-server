//! Conversations are always read through the same author and workspace policies.

use std::time::{Duration, Instant};

use sqlx::{PgConnection, Row, postgres::PgRow};
use telmoni_auth::Auth;
use telmoni_types::{ConversationId, Error, RequestId, TurnId};

use crate::{
    Access, Conversation, SLOTS, Source, State, Turn, cited,
    config::TURN_TIMEOUT,
    model::{Message, Speaker},
};

pub(crate) use telmoni_auth::database_error as internal;
use telmoni_auth::{gone, hold_workspace};

/// How far past its worker's own timeout a turn's deadline falls, so a live
/// worker always ends the turn itself.
pub(crate) const DEADLINE_MARGIN: Duration = Duration::from_secs(30);
/// The newest completed turns a follow-up carries, and their most bytes.
pub(crate) const HISTORY_TURNS: i64 = 6;
pub(crate) const HISTORY_BYTES: usize = 12_000;
/// The most turns one conversation holds.
pub(crate) const MAX_TURNS: i64 = 100;

fn busy() -> Error {
    Error::Conflict("A response is already running. Stop it or wait for it to finish.".into())
}

pub(super) fn no_slots(access: &Access) -> Error {
    tracing::info!(
        event = "assistant.busy",
        person_id = %access.person,
        "a question was turned away: every assistant slot is in use"
    );
    Error::Forbidden("The assistant is busy. Please try again shortly.".into())
}

fn admission_error(error: sqlx::Error) -> Error {
    // RLS can hide an unfinished run after the author leaves its workspace.
    if error
        .as_database_error()
        .is_some_and(|e| e.constraint() == Some("agent_turns_one_active"))
    {
        return busy();
    }
    // Its conversation went with its workspace while the turn waited.
    gone(error, "agent_turns_conversation_id_person_id_fkey").unwrap_or_else(internal)
}

#[derive(Clone)]
pub(crate) struct Store(pub Auth);

pub(crate) enum Admission {
    Existing(ConversationId),
    Started {
        conversation: ConversationId,
        turn: TurnId,
        history: Vec<Message>,
        started: Instant,
    },
}

impl Store {
    /// A transaction for `access`, once its session still names its person
    /// and they still belong to its workspace.
    pub(crate) async fn scoped(
        &self,
        access: &Access,
    ) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, Error> {
        let mut tx = self.0.scoped(Some(access.person)).await?;
        require_access(&mut tx, access).await?;
        Ok(tx)
    }

    pub async fn list(&self, access: &Access) -> Result<Vec<Conversation>, Error> {
        let mut tx = self.scoped(access).await?;
        let rows = sqlx::query(
            "SELECT id, title FROM agent_conversations
             WHERE workspace_id = $1
               AND updated_at > statement_timestamp() - app.agent_history_window()
             ORDER BY updated_at DESC, id DESC LIMIT 50",
        )
        .bind(access.workspace.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        let result = rows
            .iter()
            .map(|row| {
                Ok(Conversation {
                    id: ConversationId(row.try_get("id").map_err(internal)?),
                    title: row.try_get("title").map_err(internal)?,
                })
            })
            .collect::<Result<_, Error>>()?;
        tx.commit().await.map_err(internal)?;
        Ok(result)
    }

    pub async fn turns(
        &self,
        access: &Access,
        conversation: ConversationId,
    ) -> Result<Vec<Turn>, Error> {
        let mut tx = self.scoped(access).await?;
        require_conversation(&mut tx, access, conversation).await?;
        let rows = sqlx::query(
            "SELECT id, question, answer, sources,
                    CASE WHEN running AND deadline <= statement_timestamp()
                         THEN 'failed' ELSE state END AS state
             FROM agent_turns WHERE conversation_id = $1 ORDER BY created_at, id",
        )
        .bind(conversation.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        let turns = rows.iter().map(turn).collect::<Result<Vec<_>, Error>>()?;
        tx.commit().await.map_err(internal)?;
        Ok(turns)
    }

    /// A replay arriving during admission waits for the original request to
    /// commit, and each statement after a wait sees what the last holder
    /// committed, whatever the database's default isolation.
    async fn admission_tx(
        &self,
        access: &Access,
    ) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, Error> {
        let mut tx = self.0.scoped(Some(access.person)).await?;
        // The workspace before the person's row, the order its deletion takes
        // them in: a deletion in flight is waited out, then not found.
        hold_workspace(&mut tx, access.workspace).await?;
        // Shared by all conversations and server replicas. It leaves the key
        // alone, so the person's new sessions and memberships need not wait.
        sqlx::query("SELECT id FROM persons WHERE id = $1 FOR NO KEY UPDATE")
            .bind(access.person.0)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
            .ok_or(Error::Unauthenticated)?;
        require_write(&self.0, &mut tx, access).await?;
        Ok(tx)
    }

    /// Admits a question: a new turn with the history a follow-up carries, or
    /// the conversation the same form already started.
    pub async fn begin(
        &self,
        access: &Access,
        request: RequestId,
        conversation: Option<ConversationId>,
        question: &str,
        questions_per_hour: u16,
        questions_per_day: Option<u32>,
    ) -> Result<Admission, Error> {
        let mut tx = self.admission_tx(access).await?;
        if let Some(id) = replayed(&mut tx, access, request, conversation, question).await? {
            tx.commit().await.map_err(internal)?;
            return Ok(Admission::Existing(id));
        }
        allowed(
            &self.0,
            &mut tx,
            access,
            questions_per_hour,
            questions_per_day,
        )
        .await?;
        let opening = conversation.is_none();
        let conversation = match conversation {
            Some(id) => continued(&mut tx, access, id).await?,
            None => opened(&mut tx, access, question).await?,
        };
        let history = history(&mut tx, conversation, question).await?;
        // The worker's budget runs alongside the stored deadline, including a delayed commit.
        let started = Instant::now();
        let turn = recorded(&mut tx, access, conversation, opening, request, question).await?;
        tx.commit().await.map_err(internal)?;
        Ok(Admission::Started {
            conversation,
            turn,
            history,
            started,
        })
    }

    /// The conversation this form already started, if it did: what [`Self::begin`]
    /// answers a form sent again, for when no new turn could start anyway.
    pub async fn replay(
        &self,
        access: &Access,
        request: RequestId,
        conversation: Option<ConversationId>,
        question: &str,
    ) -> Result<Option<ConversationId>, Error> {
        let mut tx = self.admission_tx(access).await?;
        let existing = replayed(&mut tx, access, request, conversation, question).await?;
        tx.commit().await.map_err(internal)?;
        Ok(existing)
    }

    /// Writes a running turn's state, its answer and which of `sources` that
    /// cites; `false` when something else ended it first (a Stop, a deletion,
    /// lost access, its deadline). One statement under the author's policies:
    /// [`Store::active`] is what re-authorizes.
    pub async fn progress(
        &self,
        access: &Access,
        turn: TurnId,
        state: State,
        answer: &str,
        sources: &[Source],
    ) -> Result<bool, Error> {
        let sources = serde_json::to_value(cited(state, answer, sources)).map_err(|_| {
            tracing::error!(
                event = "assistant.turn_unwritable",
                "a turn's sources could not be stored as JSON"
            );
            Error::Internal
        })?;
        let mut tx = self.0.scoped(Some(access.person)).await?;
        let changed = sqlx::query(
            "WITH running AS MATERIALIZED (
               SELECT id, deadline FROM agent_turns
               WHERE id = $1 AND running FOR NO KEY UPDATE
             )
             UPDATE agent_turns t SET state = $2, answer = $3, sources = $4 FROM running
             WHERE t.id = running.id AND running.deadline > clock_timestamp()",
        )
        .bind(turn.0)
        .bind(state.as_str())
        .bind(answer)
        .bind(sources)
        .execute(&mut *tx)
        .await
        .map_err(internal)?
        .rows_affected()
            == 1;
        if !state.active() {
            release_slot(&mut tx, turn).await?;
        }
        tx.commit().await.map_err(internal)?;
        Ok(changed)
    }

    /// Whether the turn still runs, its session, workspace and write access
    /// checked again.
    pub async fn active(&self, access: &Access, turn: TurnId) -> Result<bool, Error> {
        let mut tx = self.0.scoped(Some(access.person)).await?;
        require_write(&self.0, &mut tx, access).await?;
        let active = sqlx::query_scalar(
            "SELECT EXISTS (
               SELECT 1 FROM agent_turns
               WHERE id = $1 AND running AND deadline > statement_timestamp()
             )",
        )
        .bind(turn.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        Ok(active)
    }

    /// Stops the conversation's running turn. One past its deadline already
    /// reads failed, and stays so.
    pub async fn stop(&self, access: &Access, conversation: ConversationId) -> Result<(), Error> {
        let mut tx = self.scoped(access).await?;
        require_conversation(&mut tx, access, conversation).await?;
        sqlx::query(
            "WITH running AS MATERIALIZED (
               SELECT id, deadline FROM agent_turns
               WHERE conversation_id = $1 AND running FOR NO KEY UPDATE
             )
             UPDATE agent_turns t SET state = 'stopped' FROM running
             WHERE t.id = running.id AND running.deadline > clock_timestamp()",
        )
        .bind(conversation.0)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        tx.commit().await.map_err(internal)
    }

    pub async fn delete(&self, access: &Access, conversation: ConversationId) -> Result<(), Error> {
        let mut tx = self.scoped(access).await?;
        require_conversation(&mut tx, access, conversation).await?;
        sqlx::query(
            "DELETE FROM agent_conversations
             WHERE id = $1 AND workspace_id = $2",
        )
        .bind(conversation.0)
        .bind(access.workspace.0)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        tx.commit().await.map_err(internal)
    }

    pub async fn prune(&self) -> Result<(), Error> {
        let mut tx = self.0.scoped(None).await?;
        sqlx::query("SELECT app.prune_agent()")
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        tx.commit().await.map_err(internal)
    }

    /// Fails a turn still running, past a lost membership or session; a Stop
    /// already changed its state.
    pub async fn abandon(&self, access: &Access, turn: TurnId) -> Result<(), Error> {
        let mut tx = self.0.scoped(Some(access.person)).await?;
        sqlx::query("SELECT app.fail_agent_turn($1)")
            .bind(turn.0)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        release_slot(&mut tx, turn).await?;
        tx.commit().await.map_err(internal)
    }
}

async fn release_slot(db: &mut PgConnection, turn: TurnId) -> Result<(), Error> {
    sqlx::query("DELETE FROM agent_slots WHERE turn_id = $1")
        .bind(turn.0)
        .execute(db)
        .await
        .map_err(internal)?;
    Ok(())
}

/// Session, membership and write restrictions may change during either lock wait.
async fn require_write(auth: &Auth, db: &mut PgConnection, access: &Access) -> Result<(), Error> {
    require_access(db, access).await?;
    auth.require_workspace_writable(db, access.workspace).await
}

async fn require_access(db: &mut PgConnection, access: &Access) -> Result<(), Error> {
    let (live, belongs): (bool, bool) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM sessions WHERE token_hash = $1 AND kind = 'browser'
                          AND expires_at > statement_timestamp()),
                EXISTS (SELECT 1 FROM workspaces WHERE id = $2)",
    )
    .bind(access.session.as_bytes())
    .bind(access.workspace.0)
    .fetch_one(db)
    .await
    .map_err(internal)?;
    if !live {
        return Err(Error::Unauthenticated);
    }
    belongs.then_some(()).ok_or(Error::NotFound)
}

/// Requires `conversation` to be the author's, in this workspace, and inside the
/// history window.
async fn require_conversation(
    db: &mut PgConnection,
    access: &Access,
    conversation: ConversationId,
) -> Result<(), Error> {
    let visible: bool = sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM agent_conversations
           WHERE id = $1 AND workspace_id = $2
             AND updated_at > statement_timestamp() - app.agent_history_window()
         )",
    )
    .bind(conversation.0)
    .bind(access.workspace.0)
    .fetch_one(db)
    .await
    .map_err(internal)?;
    visible.then_some(()).ok_or(Error::NotFound)
}

fn turn(row: &PgRow) -> Result<Turn, Error> {
    let sources: serde_json::Value = row.try_get("sources").map_err(internal)?;
    Ok(Turn {
        id: TurnId(row.try_get("id").map_err(internal)?),
        question: row.try_get("question").map_err(internal)?,
        answer: row.try_get("answer").map_err(internal)?,
        state: State::read(row.try_get("state").map_err(internal)?)?,
        sources: serde_json::from_value(sources).map_err(|_| {
            tracing::error!(
                event = "assistant.turn_unreadable",
                field = "sources",
                "a stored turn's sources are not a list of sources"
            );
            Error::Internal
        })?,
    })
}

/// The conversation this form already started, or `None` for a new request.
/// The same form is the same question, and the same conversation or none: a
/// follow-up never passes for the question that opened its conversation.
async fn replayed(
    db: &mut PgConnection,
    access: &Access,
    request: RequestId,
    conversation: Option<ConversationId>,
    question: &str,
) -> Result<Option<ConversationId>, Error> {
    let Some(row) = sqlx::query(
        "SELECT t.conversation_id, t.opening, t.question
         FROM agent_turns t JOIN agent_conversations c ON c.id = t.conversation_id
         WHERE t.request_id = $1 AND t.person_id = $2
           AND c.workspace_id = $3",
    )
    .bind(request.0)
    .bind(access.person.0)
    .bind(access.workspace.0)
    .fetch_optional(&mut *db)
    .await
    .map_err(internal)?
    else {
        // Usage outlives a deleted conversation and follows its author across
        // workspaces; a form older than usage is kept is refused for its age.
        let (used, fresh): (bool, bool) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM agent_usage WHERE person_id = $1 AND request_id = $2),
                    app.agent_form_fresh($2)",
        )
        .bind(access.person.0)
        .bind(request.0)
        .fetch_one(db)
        .await
        .map_err(internal)?;
        if used {
            return Err(Error::Conflict(
                "This form was already submitted. Start a new conversation.".into(),
            ));
        }
        if !fresh {
            return Err(Error::Conflict(
                "This form has expired. Reload before asking a question.".into(),
            ));
        }
        return Ok(None);
    };
    let id = ConversationId(row.try_get("conversation_id").map_err(internal)?);
    require_conversation(db, access, id).await?;
    let previous: String = row.try_get("question").map_err(internal)?;
    let opening: bool = row.try_get("opening").map_err(internal)?;
    let same_conversation = match conversation {
        None => opening,
        Some(given) => !opening && given == id,
    };
    if previous != question || !same_conversation {
        return Err(Error::Conflict(
            "This form was already submitted. Reload before asking another question.".into(),
        ));
    }
    Ok(Some(id))
}

/// A replay is free even when every slot or allowance is taken.
async fn allowed(
    auth: &Auth,
    db: &mut PgConnection,
    access: &Access,
    questions_per_hour: u16,
    questions_per_day: Option<u32>,
) -> Result<(), Error> {
    // A turn whose worker died frees its author once its deadline passes.
    sqlx::query(
        "UPDATE agent_turns SET state = 'failed'
         WHERE person_id = $1 AND running AND deadline <= statement_timestamp()",
    )
    .bind(access.person.0)
    .execute(&mut *db)
    .await
    .map_err(internal)?;
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM agent_turns
           WHERE person_id = $1 AND running
         )",
    )
    .bind(access.person.0)
    .fetch_one(&mut *db)
    .await
    .map_err(internal)?;
    if active {
        return Err(busy());
    }
    let asked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_usage
         WHERE person_id = $1 AND asked_at > statement_timestamp() - interval '1 hour'",
    )
    .bind(access.person.0)
    .fetch_one(&mut *db)
    .await
    .map_err(internal)?;
    if asked >= i64::from(questions_per_hour) {
        return Err(Error::Forbidden(
            "You have reached the assistant's hourly limit. Please try again later.".into(),
        ));
    }
    // A new statement after waiting sees the previous holder's admission.
    // Keep the lock through recording the turn and charging its question.
    sqlx::query("SELECT pg_advisory_xact_lock(app.agent_questions_lock())")
        .execute(&mut *db)
        .await
        .map_err(internal)?;
    require_write(auth, db, access).await?;
    let slots: i64 = sqlx::query_scalar("SELECT app.agent_slots_in_use()")
        .fetch_one(&mut *db)
        .await
        .map_err(internal)?;
    if slots >= i64::from(SLOTS) {
        return Err(no_slots(access));
    }
    if let Some(cap) = questions_per_day {
        let asked: i64 = sqlx::query_scalar("SELECT app.agent_questions_in_last_day()")
            .fetch_one(&mut *db)
            .await
            .map_err(internal)?;
        if asked >= i64::from(cap) {
            tracing::warn!(
                event = "assistant.daily_cap_reached",
                cap,
                "the assistant refused a question: this installation's daily cap is reached"
            );
            return Err(Error::Forbidden(
                "The assistant has reached this installation's daily limit. Please try again later."
                    .into(),
            ));
        }
    }
    Ok(())
}

/// A follow-up's conversation, while it is still the author's and has room.
async fn continued(
    db: &mut PgConnection,
    access: &Access,
    conversation: ConversationId,
) -> Result<ConversationId, Error> {
    require_conversation(db, access, conversation).await?;
    let turns: i64 =
        sqlx::query_scalar("SELECT count(*) FROM agent_turns WHERE conversation_id = $1")
            .bind(conversation.0)
            .fetch_one(&mut *db)
            .await
            .map_err(internal)?;
    if turns >= MAX_TURNS {
        return Err(Error::Invalid(
            "This conversation is full. Start a new conversation.".into(),
        ));
    }
    Ok(conversation)
}

async fn opened(
    db: &mut PgConnection,
    access: &Access,
    question: &str,
) -> Result<ConversationId, Error> {
    let id = ConversationId::generate();
    let title: String = question.chars().take(80).collect();
    sqlx::query(
        "INSERT INTO agent_conversations (id, person_id, workspace_id, title)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(id.0)
    .bind(access.person.0)
    .bind(access.workspace.0)
    .bind(title)
    .execute(db)
    .await
    // Its workspace went while the conversation waited.
    .map_err(|e| gone(e, "agent_conversations_workspace_id_fkey").unwrap_or_else(internal))?;
    Ok(id)
}

/// The newest completed turns that fit, oldest first, then the question.
async fn history(
    db: &mut PgConnection,
    conversation: ConversationId,
    question: &str,
) -> Result<Vec<Message>, Error> {
    let rows = sqlx::query(
        "SELECT question, answer FROM agent_turns
         WHERE conversation_id = $1 AND state IN ('complete', 'limited')
         ORDER BY created_at DESC, id DESC LIMIT $2",
    )
    .bind(conversation.0)
    .bind(HISTORY_TURNS)
    .fetch_all(db)
    .await
    .map_err(internal)?;
    let mut kept = Vec::new();
    let mut size = 0;
    for row in &rows {
        let question: String = row.try_get("question").map_err(internal)?;
        let answer: String = row.try_get("answer").map_err(internal)?;
        size += question.len() + answer.len();
        if size > HISTORY_BYTES {
            break;
        }
        kept.push((question, answer));
    }
    let mut messages = Vec::with_capacity(2 * kept.len() + 1);
    for (question, answer) in kept.into_iter().rev() {
        messages.push(Message {
            role: Speaker::User,
            content: question,
        });
        messages.push(Message {
            role: Speaker::Assistant,
            content: answer,
        });
    }
    messages.push(Message {
        role: Speaker::User,
        content: question.to_owned(),
    });
    Ok(messages)
}

/// Records the turn, charges its question and freshens its conversation.
async fn recorded(
    db: &mut PgConnection,
    access: &Access,
    conversation: ConversationId,
    opening: bool,
    request: RequestId,
    question: &str,
) -> Result<TurnId, Error> {
    let turn = TurnId::generate();
    // Counted from this statement, after any wait on the locks above.
    sqlx::query(
        "WITH admitted AS (
         INSERT INTO agent_turns
           (id, conversation_id, person_id, opening, question, request_id, state, deadline)
         VALUES ($1, $2, $3, $7, $4, $5, 'searching',
                 statement_timestamp() + $6 * interval '1 second')
         RETURNING id, person_id, request_id)
         INSERT INTO agent_usage (id, person_id, request_id)
         SELECT id, person_id, request_id FROM admitted",
    )
    .bind(turn.0)
    .bind(conversation.0)
    .bind(access.person.0)
    .bind(question)
    .bind(request.0)
    .bind((TURN_TIMEOUT + DEADLINE_MARGIN).as_secs_f64())
    .bind(opening)
    .execute(&mut *db)
    .await
    .map_err(admission_error)?;
    let reserved = sqlx::query(
        "INSERT INTO agent_slots (turn_id, person_id, deadline)
         SELECT id, person_id, deadline FROM agent_turns WHERE id = $1",
    )
    .bind(turn.0)
    .execute(&mut *db)
    .await
    .map_err(internal)?;
    if reserved.rows_affected() != 1 {
        return Err(Error::NotFound);
    }
    sqlx::query("UPDATE agent_conversations SET updated_at = statement_timestamp() WHERE id = $1")
        .bind(conversation.0)
        .execute(db)
        .await
        .map_err(internal)?;
    Ok(turn)
}
