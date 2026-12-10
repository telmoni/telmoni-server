//! Structured, redacted logs to standard output, on `tracing`.
//!
//! `TELMONI_LOG_*` settings are read at start-up; a change takes a restart.
//! The workspaces' audit log stays in the database, independent of these settings.

mod config;
mod format;
mod layer;
mod redact;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
mod tests;

use std::{
    io::{IsTerminal, Write},
    process::ExitCode,
};

pub use config::ConfigError;
use tracing::Subscriber;
use tracing_subscriber::{
    layer::SubscriberExt as _, registry::Registry, util::SubscriberInitExt as _,
};

use crate::{
    config::{Config, Format},
    format::Stamp,
    layer::{Out, Sink},
};

/// Identifies the binary on every JSON line.
#[derive(Clone, Copy, Debug)]
pub struct Service {
    pub name: &'static str,
    pub version: &'static str,
}

/// Installs logging once, including bridged `log` records and redacted panic
/// reports. A refusal is written to standard error too: no logger took it.
///
/// # Errors
///
/// A setting that cannot be used, or a logger already installed.
pub fn init(service: Service) -> Result<(), ConfigError> {
    let installed = install(service);
    if let Err(e) = &installed {
        emergency(&format!("logging is misconfigured: {e}"));
    }
    installed
}

fn install(service: Service) -> Result<(), ConfigError> {
    let config = Config::from_env()?;
    let host = std::env::var("HOSTNAME")
        .ok()
        .map(|h| safe_host(&h))
        .filter(|h| !h.is_empty());
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    build(&config, service, host, Out::Stdout, color)
        .try_init()
        .map_err(|_| ConfigError::new("a logger is already installed in this process"))?;
    install_panic_hook();
    announce(&config);
    Ok(())
}

/// Reports the process outcome; a filtered failure still reaches redacted standard error.
#[must_use = "the exit code carries the failure"]
pub fn finish(outcome: Result<(), impl std::fmt::Display>) -> ExitCode {
    match outcome {
        Ok(()) => {
            tracing::info!(target: "telmoni_log", event = "process.stopped", "stopped");
            ExitCode::SUCCESS
        }
        Err(error) => {
            // Alternate formatting includes an `anyhow` error's causes.
            let reason = format!("{error:#}");
            let visible = tracing::enabled!(target: "telmoni_log", tracing::Level::ERROR);
            tracing::error!(
                target: "telmoni_log",
                event = "process.failed",
                error = %reason,
                "cannot go on"
            );
            if !visible {
                emergency(&format!("cannot go on: {reason}"));
            }
            ExitCode::FAILURE
        }
    }
}

/// A UUIDv7 keeps request ids sortable by time.
#[must_use]
pub fn new_request_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// Keeps failures visible when logging cannot, with the same redaction and escaping.
pub(crate) fn emergency(message: &str) {
    let mut line = String::from("telmoni-log: ");
    redact::escape_into(
        &mut line,
        &redact::scrub(message, redact::MAX_MESSAGE_CHARS),
    );
    line.push('\n');
    let _ = std::io::stderr().lock().write_all(line.as_bytes());
}

pub(crate) fn build(
    config: &Config,
    service: Service,
    host: Option<String>,
    out: Out,
    color: bool,
) -> impl Subscriber + Send + Sync + 'static {
    Registry::default().with(Sink {
        level: config.level,
        components: config.components.clone(),
        format: config.format,
        color: color && config.format == Format::Text,
        out,
        stamp: Stamp {
            service: service.name,
            version: service.version,
            host,
        },
    })
}

pub(crate) fn announce(config: &Config) {
    tracing::info!(
        target: "telmoni_log",
        event = "log.configured",
        pid = std::process::id(),
        threshold = %config.level,
        format = %config.format,
        components = %config.components,
        "logging configured"
    );
    for name in &config.unknown {
        tracing::warn!(
            target: "telmoni_log",
            event = "log.setting_unused",
            setting = %name,
            "not a logging setting; ignored"
        );
    }
    if config.rust_log {
        tracing::warn!(
            target: "telmoni_log",
            event = "log.setting_unused",
            setting = "RUST_LOG",
            "not read; TELMONI_LOG_COMPONENT_LEVELS sets levels by component"
        );
    }
}

/// The fallback uses the same redaction: the default hook exposes the raw payload.
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let location = info
            .location()
            .map(|at| format!("{}:{}:{}", at.file(), at.line(), at.column()));
        let backtrace = std::backtrace::Backtrace::capture();
        let backtrace = (backtrace.status() == std::backtrace::BacktraceStatus::Captured)
            .then(|| backtrace.to_string());
        let thread = std::thread::current();
        let visible = tracing::enabled!(target: "telmoni_log", tracing::Level::ERROR);
        tracing::error!(
            target: "telmoni_log",
            event = "process.panicked",
            panic = info.payload_as_str().unwrap_or("(no message)"),
            location = location.as_deref(),
            thread = thread.name(),
            backtrace = backtrace.as_deref(),
            "a thread panicked"
        );
        if !visible {
            let mut message = format!("{info}");
            if let Some(backtrace) = backtrace {
                message.push('\n');
                message.push_str(&backtrace);
            }
            emergency(&message);
        }
    }));
}

fn safe_host(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
        .take(255)
        .collect()
}
