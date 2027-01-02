//! Readiness for the load balancer. Storage and job counts stay in the operator's logs.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use telmoni_api::{request::auth, response::machine_headers};
use telmoni_auth::{Auth, database_error};
use telmoni_types::Error;
use tokio::{
    sync::Mutex,
    time::{sleep, timeout},
};
use topcoat::{
    context::{Cx, context},
    router::{
        StatusCode,
        response::{IntoResponse, Response},
        route,
    },
};
use tracing::Instrument as _;

/// Hold the lock through the check so simultaneous probes share one result.
#[derive(Clone, Default)]
pub(crate) struct Probe(Arc<Mutex<Option<(Instant, State)>>>);

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Writable,
    ReadOnly,
    Timeout,
    Failed,
}

impl State {
    fn report_change(self, previous: Option<Self>) {
        if previous == Some(self) {
            return;
        }
        match self {
            Self::ReadOnly => tracing::warn!(
                event = "server.not_ready",
                reason = "read_only",
                "database is read-only"
            ),
            Self::Timeout => tracing::warn!(
                event = "server.not_ready",
                reason = "timeout",
                "database readiness check timed out"
            ),
            Self::Writable if previous.is_some() => {
                tracing::info!(event = "server.ready", "database readiness recovered")
            }
            // SQL errors are logged at the operation that failed.
            Self::Writable | Self::Failed => {}
        }
    }
}

impl Probe {
    async fn check(&self, auth: &Auth) -> State {
        let mut cached = self.0.clone().lock_owned().await;
        if let Some((at, state)) = *cached
            && at.elapsed() < Duration::from_secs(1)
        {
            return state;
        }
        // Finish and cache the check even if the client disconnects.
        let auth = auth.clone();
        tokio::spawn(
            async move {
                let state = match timeout(Duration::from_secs(1), writable(&auth)).await {
                    Ok(Ok(true)) => State::Writable,
                    Ok(Ok(false)) => State::ReadOnly,
                    Ok(Err(_)) => State::Failed,
                    Err(_) => State::Timeout,
                };
                let previous = cached.replace((Instant::now(), state)).map(|(_, s)| s);
                state.report_change(previous);
                state
            }
            .in_current_span(),
        )
        .await
        .unwrap_or(State::Failed)
    }
}

/// Limit work in PostgreSQL too. Keep a stricter operator limit and restore it on commit.
async fn transaction(
    auth: &Auth,
    max_ms: i32,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, Error> {
    let mut tx = auth.scoped(None).await?;
    sqlx::query(
        "SELECT set_config('statement_timeout', LEAST(NULLIF(setting::int, 0), $1)::text, true)
         FROM pg_settings WHERE name = 'statement_timeout'",
    )
    .bind(max_ms)
    .execute(&mut *tx)
    .await
    .map_err(database_error)?;
    Ok(tx)
}

/// A standby can still answer a ping. Check the app's transaction without writing.
async fn writable(auth: &Auth) -> Result<bool, Error> {
    let mut tx = transaction(auth, 750).await?;
    let can_write = sqlx::query_scalar("SELECT current_setting('transaction_read_only') = 'off'")
        .fetch_one(&mut *tx)
        .await
        .map_err(database_error)?;
    tx.commit().await.map_err(database_error)?;
    Ok(can_write)
}

#[route(GET "/readyz")]
async fn ready(cx: &Cx) -> topcoat::Result<Response> {
    let status = match context::<Probe>(cx).check(auth(cx)).await {
        State::Writable => StatusCode::NO_CONTENT,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    let mut response = status.into_response(cx)?;
    machine_headers(&mut response);
    Ok(response)
}

/// Never run a database size scan for an HTTP request or inside a cleanup transaction.
#[tracing::instrument(name = "server_health", skip_all, parent = None)]
async fn sample(auth: &Auth) -> Result<(), Error> {
    let mut tx = transaction(auth, 1500).await?;
    let (database_bytes, assistant_slots_in_use): (Option<i64>, i64) = sqlx::query_as(
        "SELECT CASE WHEN has_database_privilege(current_database(), 'CONNECT')
                     THEN pg_database_size(current_database()) END, app.agent_slots_in_use()",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| {
        if error
            .as_database_error()
            .and_then(|db| db.code())
            .as_deref()
            == Some("57014")
        {
            tracing::warn!(
                event = "server.health_timeout",
                "database cancelled the diagnostic query"
            );
            Error::Internal
        } else {
            database_error(error)
        }
    })?;
    tx.commit().await.map_err(database_error)?;
    tracing::info!(
        event = "server.health",
        database_bytes,
        size_available = database_bytes.is_some(),
        assistant_slots_in_use,
        assistant_slots_limit = telmoni_agent::SLOTS,
        "database storage and assistant capacity"
    );
    Ok(())
}

pub(crate) async fn monitor(auth: Auth) -> ! {
    loop {
        // Database errors are already logged where they occur.
        if timeout(Duration::from_secs(2), sample(&auth))
            .await
            .is_err()
        {
            tracing::warn!(
                event = "server.health_timeout",
                "database diagnostics timed out"
            );
        }
        sleep(Duration::from_secs(60)).await;
    }
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;
    use telmoni_auth::NoLimits;
    use telmoni_log::test_support::Capture;

    use super::*;

    #[sqlx::test(migrations = "../auth/migrations")]
    async fn monitor_reports_an_exhausted_pool(pool: PgPool) {
        let auth = Auth::new(pool.clone(), None, Arc::new(NoLimits));
        let mut held = Vec::new();
        for _ in 0..pool.options().get_max_connections() {
            held.push(pool.acquire().await.unwrap());
        }
        let capture = Capture::start();
        tokio::select! {
            never = monitor(auth) => never,
            () = sleep(Duration::from_secs(3)) => {}
        }
        assert!(capture.text().contains("server.health_timeout"));
        assert!(!capture.text().contains("database_bytes="));
    }

    #[sqlx::test(migrations = "../auth/migrations")]
    async fn a_read_only_database_is_not_ready(pool: PgPool) {
        let options = pool
            .connect_options()
            .as_ref()
            .clone()
            .options([("default_transaction_read_only", "on")]);
        let read_only = PgPool::connect_with(options).await.unwrap();
        let auth = Auth::new(read_only, None, Arc::new(NoLimits));
        assert!(!writable(&auth).await.unwrap());
    }

    #[sqlx::test(migrations = "../auth/migrations")]
    async fn diagnostics_time_out_in_postgres_and_recover(pool: PgPool) {
        let auth = Auth::new(pool.clone(), None, Arc::new(NoLimits));
        let mut held = pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE agent_slots IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *held)
            .await
            .unwrap();
        let capture = Capture::start();
        timeout(Duration::from_secs(5), sample(&auth))
            .await
            .expect("PostgreSQL must cancel the blocked statement")
            .unwrap_err();
        assert!(capture.text().contains("server.health_timeout"));
        assert!(!capture.text().contains("database_bytes="));
        held.rollback().await.unwrap();
        sample(&auth).await.unwrap();
        assert!(capture.text().contains("database_bytes="));
    }

    #[sqlx::test(migrations = "../auth/migrations")]
    async fn diagnostics_count_live_reservations_without_logging_identifiers(pool: PgPool) {
        let id = telmoni_types::TurnId::generate();
        sqlx::query(
            "INSERT INTO agent_slots (turn_id, deadline)
             VALUES ($1, now() + interval '1 minute'), (gen_random_uuid(), now())",
        )
        .bind(id.0)
        .execute(&pool)
        .await
        .unwrap();
        let auth = Auth::new(pool.clone(), None, Arc::new(NoLimits));
        let capture = Capture::start();
        sample(&auth).await.unwrap();
        let logs = capture.text();
        let event = logs
            .lines()
            .find(|line| line.contains("event=\"server.health\""))
            .unwrap();
        assert!(event.contains("assistant_slots_in_use=1 "));
        assert!(event.contains(&format!("assistant_slots_limit={} ", telmoni_agent::SLOTS)));
        let size = event
            .split_once("database_bytes=")
            .unwrap()
            .1
            .split_whitespace()
            .next()
            .unwrap();
        assert!(size.parse::<u64>().unwrap() > 0);
        assert!(!logs.contains(&id.to_string()));
        pool.close().await;
        assert!(sample(&auth).await.is_err());
        assert_eq!(capture.text().matches("event=\"server.health\"").count(), 1);
    }
}
