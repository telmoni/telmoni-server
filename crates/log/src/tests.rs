//! Filtering, request context and redaction through the real subscriber.

use std::{
    process::ExitCode,
    sync::{Arc, Mutex},
};

use tracing::{Dispatch, Instrument as _};

use crate::{
    Service, build,
    config::Config,
    layer::Out,
    test_support::{passed, rerun},
};

const SERVICE: Service = Service {
    name: "telmoni-test",
    version: "9.9.9",
};

struct Harness {
    config: Config,
    console: Arc<Mutex<Vec<u8>>>,
    dispatch: Dispatch,
}

impl Harness {
    fn new(vars: &[(&str, &str)]) -> Self {
        let config = Config::from_vars(vars).unwrap();
        let console = Arc::new(Mutex::new(Vec::new()));
        let subscriber = build(
            &config,
            SERVICE,
            Some("host-1".into()),
            Out::Memory(Arc::clone(&console)),
            false,
        );
        Self {
            config,
            console,
            dispatch: Dispatch::new(subscriber),
        }
    }

    fn run<T>(&self, f: impl FnOnce() -> T) -> T {
        tracing::dispatcher::with_default(&self.dispatch, f)
    }

    fn console(&self) -> String {
        String::from_utf8(self.console.lock().unwrap().clone()).unwrap()
    }
}

fn every_level() {
    tracing::trace!(target: "telmoni_console::x", "at trace");
    tracing::debug!(target: "telmoni_console::x", "at debug");
    tracing::info!(target: "telmoni_console::x", "at info");
    tracing::warn!(target: "telmoni_console::x", "at warn");
    tracing::error!(target: "telmoni_console::x", "at error");
}

/// Every threshold keeps itself and higher severities; OFF keeps nothing.
#[test]
fn thresholds_keep_higher_severities() {
    for format in ["text", "json"] {
        for (level, expected) in [
            ("trace", &["trace", "debug", "info", "warn", "error"][..]),
            ("debug", &["debug", "info", "warn", "error"][..]),
            ("info", &["info", "warn", "error"][..]),
            ("warn", &["warn", "error"][..]),
            ("error", &["error"][..]),
            ("off", &[][..]),
        ] {
            let h = Harness::new(&[("TELMONI_LOG_LEVEL", level), ("TELMONI_LOG_FORMAT", format)]);
            h.run(every_level);
            let text = h.console();
            let found: Vec<&str> = ["trace", "debug", "info", "warn", "error"]
                .into_iter()
                .filter(|l| text.contains(&format!("at {l}")))
                .collect();
            assert_eq!(found, expected, "{format}/{level}: {text}");
            assert_eq!(text.lines().count(), expected.len());
        }
    }
}

/// One component can be verbose while the others stay quiet.
#[test]
fn debugging_one_component() {
    let h = Harness::new(&[
        ("TELMONI_LOG_LEVEL", "trace"),
        (
            "TELMONI_LOG_COMPONENT_LEVELS",
            "telmoni*=info,telmoni_auth=debug",
        ),
    ]);
    h.run(|| {
        tracing::debug!(target: "telmoni_auth::store", "auth detail");
        tracing::trace!(target: "telmoni_auth::store", "auth trace");
        tracing::debug!(target: "telmoni_server::request_log", "web detail");
        tracing::info!(target: "telmoni_server::request_log", "web info");
        tracing::debug!(target: "telmoni_auth_provider", "provider detail");
    });
    let text = h.console();
    assert!(
        text.contains("auth detail") && text.contains("web info"),
        "{text}"
    );
    assert!(
        !text.contains("auth trace") && !text.contains("web detail"),
        "{text}"
    );
    assert!(
        !text.contains("provider detail"),
        "module boundaries: {text}"
    );
}

#[test]
fn mcp_tool_payloads_stay_out_of_verbose_logs() {
    let h = Harness::new(&[
        ("TELMONI_LOG_LEVEL", "trace"),
        ("TELMONI_LOG_COMPONENT_LEVELS", "rmcp=trace"),
    ]);
    h.run(|| {
        tracing::info!(target: "rmcp::service", peer_info = "private client", "Service started as server");
        tracing::trace!(target: "rmcp::service", request = "private proposal", "received request payload");
        tracing::trace!(target: "rmcp::service", result = "private result", "response message payload");
        tracing::trace!(target: "rmcp::transport::streamable_http_server::tower", message = "private memory");
        tracing::debug!(target: "rmcp::service", error = "private error", "received id-less peer error");
        tracing::debug!(target: "rmcp::service", method = "tools/call", "received request");
        tracing::warn!(target: "rmcp::service", "transport stopped");
    });
    let text = h.console();
    assert!(text.contains("transport stopped") && text.contains("tools/call"));
    assert!(!text.contains("private"), "{text}");
}

/// Libraries stay at INFO unless named; a newly named library needs no registration.
#[test]
fn libraries_are_quiet_until_named() {
    let h = Harness::new(&[("TELMONI_LOG_LEVEL", "trace")]);
    h.run(|| {
        tracing::debug!(target: "sqlx::query", "a query");
        tracing::warn!(target: "sqlx::query", "a slow query");
        tracing::trace!(target: "telmoni_mail", "mail detail");
    });
    let text = h.console();
    assert!(
        !text.contains("a query") && text.contains("a slow query"),
        "{text}"
    );
    assert!(text.contains("mail detail"), "{text}");
    let h = Harness::new(&[
        ("TELMONI_LOG_LEVEL", "trace"),
        ("TELMONI_LOG_COMPONENT_LEVELS", "other_library=debug"),
    ]);
    h.run(|| tracing::debug!(target: "other_library::query", "a query"));
    assert!(h.console().contains("a query"));
    assert!(h.config.unknown.is_empty());
}

/// A component's OFF rule hides its errors without hiding another component's events.
#[test]
fn components_can_be_disabled() {
    let h = Harness::new(&[("TELMONI_LOG_COMPONENT_LEVELS", "telmoni_mail=off")]);
    h.run(|| {
        tracing::info!(target: "telmoni_console", "web line");
        tracing::error!(target: "telmoni_mail", "mail line");
    });
    let text = h.console();
    assert!(
        text.contains("web line") && !text.contains("mail line"),
        "{text}"
    );
}

/// OFF avoids building events and spans, even with verbose component rules.
#[test]
fn off_is_silent_and_cheap() {
    let h = Harness::new(&[
        ("TELMONI_LOG_LEVEL", "off"),
        ("TELMONI_LOG_COMPONENT_LEVELS", "*=trace"),
    ]);
    h.run(|| {
        assert!(!tracing::enabled!(target: "telmoni_console", tracing::Level::ERROR));
        assert!(tracing::info_span!(target: "telmoni_console", "request").is_disabled());
        tracing::error!(target: "telmoni_console", "nowhere");
    });
    assert_eq!(h.console(), "");
    let h = Harness::new(&[]);
    h.run(|| assert!(tracing::enabled!(target: "telmoni_console", tracing::Level::INFO)));
}

/// JSON lines retain typed fields and request context after recording.
#[test]
fn json_lines_carry_their_context() {
    let h = Harness::new(&[("TELMONI_LOG_FORMAT", "json")]);
    h.run(|| {
        let span = tracing::info_span!(target: "telmoni_console", "request", request_id = "r-1", route = "/x");
        let _entered = span.enter();
        tracing::info!(target: "telmoni_server::request_log", event = "http.request.completed", status = 200_u16, duration_ms = 1.5, "request finished");
        tracing::warn!(target: "telmoni_server::request_log", "outside the schema's names");
    });
    let text = h.console();
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "{text}");
    let first = &lines[0];
    let stamp = first["timestamp"].as_str().unwrap();
    assert_eq!(stamp.len(), "2026-11-14T22:43:55.885750Z".len());
    assert!(
        stamp.ends_with('Z') && stamp.as_bytes()[10] == b'T',
        "{stamp}"
    );
    assert_eq!(first["level"], "INFO");
    assert_eq!(first["component"], "telmoni_server::request_log");
    assert_eq!(first["message"], "request finished");
    assert_eq!(first["event"], "http.request.completed");
    assert_eq!(first["status"], 200);
    assert_eq!(first["duration_ms"], 1.5);
    assert_eq!(first["request_id"], "r-1");
    assert_eq!(first["route"], "/x");
    assert_eq!(first["span"], "request");
    assert_eq!(first["service"], "telmoni-test");
    assert_eq!(first["version"], "9.9.9");
    assert_eq!(first["host"], "host-1");
    assert_eq!(lines[1]["level"], "WARN");
    assert_eq!(lines[1]["request_id"], "r-1");
}

/// Events without spans omit request context.
#[test]
fn no_context_is_fine() {
    let h = Harness::new(&[("TELMONI_LOG_FORMAT", "json")]);
    h.run(|| tracing::info!(target: "telmoni_console", "alone"));
    let line: serde_json::Value = serde_json::from_str(h.console().trim()).unwrap();
    assert!(
        line.get("request_id").is_none() && line.get("span").is_none(),
        "{line}"
    );
}

/// A request id follows its work across awaits and into a spawned task.
#[test]
fn context_crosses_awaits_and_tasks() {
    let h = Harness::new(&[]);
    h.run(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(
            async {
                tokio::task::yield_now().await;
                tracing::info!(target: "telmoni_console", "after an await");
                tokio::spawn(
                    async {
                        tokio::task::yield_now().await;
                        tracing::info!(target: "telmoni_agent", "in a task");
                    }
                    .instrument(tracing::Span::current()),
                )
                .await
                .unwrap();
            }
            .instrument(
                tracing::info_span!(target: "telmoni_console", "request", request_id = "r-7"),
            ),
        );
    });
    let text = h.console();
    assert_eq!(
        text.lines()
            .filter(|l| l.contains("request_id=r-7"))
            .count(),
        2,
        "{text}"
    );
}

/// Quiet components retain request context on events that pass their threshold.
#[test]
fn a_quieter_component_keeps_request_context() {
    let h = Harness::new(&[
        ("TELMONI_LOG_LEVEL", "warn"),
        ("TELMONI_LOG_COMPONENT_LEVELS", "telmoni_server=warn"),
    ]);
    h.run(|| {
        let span =
            tracing::debug_span!(target: "telmoni_server::request_log", "request", request_id = "r-9");
        let _entered = span.enter();
        tracing::info!(target: "telmoni_server", "hidden");
        tracing::warn!(target: "telmoni_server", "shown");
    });
    let text = h.console();
    assert!(!text.contains("hidden"), "{text}");
    assert!(
        text.contains("shown") && text.contains("request_id=r-9"),
        "{text}"
    );
}

#[derive(Debug)]
struct Outer(Inner);
#[derive(Debug)]
struct Inner;
impl std::fmt::Display for Outer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("loading the page")
    }
}
impl std::fmt::Display for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("connection refused")
    }
}
impl std::error::Error for Outer {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}
impl std::error::Error for Inner {}

/// An error is written once, with its causes.
#[test]
fn errors_carry_their_causes_once() {
    let h = Harness::new(&[]);
    h.run(|| {
        let error = Outer(Inner);
        tracing::error!(target: "telmoni_console", error = &error as &dyn std::error::Error, "a page failed");
    });
    let text = h.console();
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(
        text.contains("error=\"loading the page: connection refused\""),
        "{text}"
    );
}

/// Both formats redact secrets in messages, fields, spans and errors without forged lines.
#[test]
fn redaction_reaches_every_format() {
    for format in ["text", "json"] {
        let h = Harness::new(&[
            ("TELMONI_LOG_LEVEL", "trace"),
            ("TELMONI_LOG_FORMAT", format),
        ]);
        h.run(|| {
            let span = tracing::info_span!(target: "telmoni_console", "request", session_id = "s3cr3t-session");
            let _entered = span.enter();
            tracing::debug!(target: "telmoni_console", password = "hunter2", api_key = "plainkey123", tokens = 42_u64,
                url = "postgresql://u:pw@db/telmoni", note = "line one\nFAKE 2026-01-01T00:00:00Z ERROR forged",
                "mailed ada@example.com with Bearer abc.def");
            let error = std::io::Error::other("auth failed for sk_live_0123456789abcdefABCDEF");
            tracing::error!(target: "telmoni_console", error = &error as &dyn std::error::Error, "failed");
        });
        let text = h.console();
        for secret in [
            "hunter2",
            "plainkey123",
            ":pw@",
            "ada@example.com",
            "abc.def",
            "sk_live_",
            "s3cr3t-session",
        ] {
            assert!(!text.contains(secret), "{format} shows {secret}: {text}");
        }
        assert!(text.contains("42"), "token count: {text}");
        assert_eq!(text.lines().count(), 2, "{format}: {text}");
    }
}

/// Sensitive fields stay hidden in events and updated spans, while counts keep their types.
#[test]
fn sensitive_fields_are_redacted_regardless_of_value_type() {
    for format in ["text", "json"] {
        let h = Harness::new(&[("TELMONI_LOG_FORMAT", format)]);
        h.run(|| {
            let span = tracing::info_span!(target: "telmoni_console", "request", session_id = tracing::field::Empty);
            span.record("session_id", 975_310_u64);
            let _entered = span.enter();
            tracing::info!(target: "telmoni_console", password = 123_456_u64, client_secret = -654_321_i64,
                signature = 321.125_f64, cookie = true, token = 246_802_u64, tokens = 42_u64,
                max_tokens = 1_024_u32, status = 200_u64, delta = -2_i64, duration_ms = 0.25_f64,
                complete = false, "numeric fields");
            tracing::info!(target: "telmoni_console", tokens = "opaque-value", "text token");
        });
        let text = h.console();
        assert_eq!(text.lines().count(), 2);
        let first = text.lines().next().unwrap();
        for name in [
            "password",
            "client_secret",
            "signature",
            "cookie",
            "token",
            "session_id",
        ] {
            if format == "json" {
                let value: serde_json::Value = serde_json::from_str(first).unwrap();
                assert_eq!(value[name], "[redacted]", "{name}: {text}");
            } else {
                assert!(first.contains(&format!("{name}=[redacted]")), "{text}");
            }
        }
        assert!(!text.contains("opaque-value"), "{text}");
        if format == "json" {
            let value: serde_json::Value = serde_json::from_str(first).unwrap();
            assert_eq!(value["tokens"], 42);
            assert_eq!(value["max_tokens"], 1024);
            assert_eq!(value["status"], 200);
            assert_eq!(value["delta"], -2);
            assert_eq!(value["duration_ms"], 0.25);
            assert_eq!(value["complete"], false);
        } else {
            for field in [
                "tokens=42",
                "max_tokens=1024",
                "status=200",
                "delta=-2",
                "duration_ms=0.25",
                "complete=false",
            ] {
                assert!(first.contains(field), "{text}");
            }
        }
    }
}

const CHILD: &str = "TELMONI_TEST_LOG_CHILD";
const FAILURE: &str =
    "synthetic sk_test_1234567890abcdefghijklmnop panic@example.test\nFORGED\u{1b}[2J";

fn process_output(test: &str, vars: &[(&str, &str)]) -> (String, String) {
    let output = passed(
        rerun(test)
            .arg("--nocapture")
            .env_clear()
            .env(CHILD, "1")
            .env("RUST_BACKTRACE", "1")
            .env("TELMONI_LOG_FORMAT", "json")
            .envs(vars.iter().copied()),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    for text in [&stdout, &stderr] {
        for secret in [
            "sk_test_1234567890abcdefghijklmnop",
            "panic@example.test",
            "\nFORGED",
            "\u{1b}",
        ] {
            assert!(!text.contains(secret), "raw failure data: {text}");
        }
    }
    (stdout, stderr)
}

const FAILURE_FILTERS: [(&str, &str, bool); 5] = [
    ("TELMONI_LOG_LEVEL", "info", true),
    ("TELMONI_LOG_LEVEL", "error", true),
    ("TELMONI_LOG_LEVEL", "off", false),
    ("TELMONI_LOG_COMPONENT_LEVELS", "telmoni_log=off", false),
    ("TELMONI_LOG_COMPONENT_LEVELS", "*=off,telmoni*=off", false),
];

/// Panics reach one redacted output even when global or component filtering hides ERROR.
#[test]
fn panic_reports_are_redacted_with_every_console_filter() {
    if std::env::var_os(CHILD).is_some() {
        crate::init(SERVICE).unwrap();
        assert!(std::panic::catch_unwind(|| panic!("{FAILURE}")).is_err());
        return;
    }
    for (key, value, visible) in FAILURE_FILTERS {
        let (stdout, stderr) = process_output(
            "tests::panic_reports_are_redacted_with_every_console_filter",
            &[(key, value)],
        );
        if visible {
            assert!(stderr.is_empty(), "duplicate panic: {stderr}");
            assert_eq!(stdout.matches("process.panicked").count(), 1, "{stdout}");
        } else {
            assert!(!stdout.contains("process.panicked"), "{stdout}");
            assert!(
                stderr.contains("panicked at") && stderr.contains("[redacted]"),
                "{stderr}"
            );
            assert_eq!(stderr.lines().count(), 1, "{stderr}");
        }
    }
}

/// Process failures remain ERRORs with a failing exit status and no duplicate or raw report.
#[test]
fn process_failures_are_reported_once() {
    if std::env::var_os(CHILD).is_some() {
        crate::init(SERVICE).unwrap();
        assert_eq!(crate::finish(Err(FAILURE)), ExitCode::FAILURE);
        return;
    }
    for (key, value, visible) in FAILURE_FILTERS {
        let (stdout, stderr) =
            process_output("tests::process_failures_are_reported_once", &[(key, value)]);
        if visible {
            assert!(stderr.is_empty(), "duplicate failure: {stderr}");
            let events: Vec<serde_json::Value> = stdout
                .lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect();
            let failed: Vec<_> = events
                .iter()
                .filter(|e| e["event"] == "process.failed")
                .collect();
            assert_eq!(failed.len(), 1, "{stdout}");
            assert_eq!(failed[0]["level"], "ERROR");
            assert!(failed[0].get("fatal").is_none());
        } else {
            assert!(!stdout.contains("process.failed"), "{stdout}");
            assert!(
                stderr.contains("cannot go on") && stderr.contains("[redacted]"),
                "{stderr}"
            );
            assert_eq!(stderr.lines().count(), 1, "{stderr}");
        }
    }
}

/// A successful exit reports completion once and returns success.
#[test]
fn successful_exit_is_reported() {
    let h = Harness::new(&[]);
    assert_eq!(
        h.run(|| crate::finish(Ok::<(), &str>(()))),
        ExitCode::SUCCESS
    );
    let text = h.console();
    assert_eq!(text.lines().count(), 1);
    assert!(text.contains("process.stopped"), "{text}");
}

/// Startup describes the active settings and names each unused one in a field.
#[test]
fn the_start_up_line_describes_the_settings() {
    let h = Harness::new(&[
        ("TELMONI_LOG_LEVEL", "debug"),
        ("TELMONI_LOG_DIAGNOSTIC_ENABLED", "true"),
        ("RUST_LOG", "debug"),
    ]);
    h.run(|| crate::announce(&h.config));
    let text = h.console();
    assert!(
        text.contains("logging configured")
            && text.contains("threshold=debug")
            && text.contains("format=text"),
        "{text}"
    );
    for line in [
        "not a logging setting; ignored event=log.setting_unused setting=TELMONI_LOG_DIAGNOSTIC_ENABLED",
        "not read; TELMONI_LOG_COMPONENT_LEVELS sets levels by component event=log.setting_unused setting=RUST_LOG",
    ] {
        assert!(text.contains(line), "{text}");
    }
}

/// A refused setting is said once on standard error, without its value.
#[test]
fn a_refused_setting_is_reported_once() {
    if std::env::var_os(CHILD).is_some() {
        assert!(crate::init(SERVICE).is_err());
        return;
    }
    let (stdout, stderr) = process_output(
        "tests::a_refused_setting_is_reported_once",
        &[("TELMONI_LOG_LEVEL", "private-marker")],
    );
    assert_eq!(
        stderr,
        "telmoni-log: logging is misconfigured: TELMONI_LOG_LEVEL requires a level (trace, debug, info, warn, error or off)\n"
    );
    assert!(!stdout.contains("private-marker"), "{stdout}");
}

/// Records bridged from `log` keep their own component, and its rule decides each.
#[test]
fn bridged_log_records_keep_their_component() {
    if std::env::var_os(CHILD).is_some() {
        crate::init(SERVICE).unwrap();
        // One callsite carries every bridged warning: the first must not decide the rest.
        log::warn!(target: "quiet_library", "a quiet warning");
        log::warn!(target: "loud_library::module", "a loud warning");
        return;
    }
    let (stdout, _) = process_output(
        "tests::bridged_log_records_keep_their_component",
        &[("TELMONI_LOG_COMPONENT_LEVELS", "quiet_library=error")],
    );
    assert!(!stdout.contains("a quiet warning"), "{stdout}");
    let loud: serde_json::Value = stdout
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .find(|line: &serde_json::Value| line["message"] == "a loud warning")
        .unwrap_or_else(|| panic!("{stdout}"));
    assert_eq!(loud["component"], "loud_library::module");
    assert_eq!(loud["level"], "WARN");
}

/// A value is formatted only as far as it could be kept.
#[test]
fn a_huge_value_is_formatted_only_as_far_as_it_is_kept() {
    struct Huge(std::sync::atomic::AtomicUsize);
    impl std::fmt::Debug for Huge {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            for _ in 0..100_000 {
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                f.write_str("chunk ")?;
            }
            Ok(())
        }
    }
    let huge = Huge(std::sync::atomic::AtomicUsize::new(0));
    let h = Harness::new(&[]);
    h.run(|| tracing::info!(target: "telmoni_console", password = ?huge));
    assert_eq!(huge.0.load(std::sync::atomic::Ordering::Relaxed), 0);
    h.run(|| tracing::info!(target: "telmoni_console", huge = ?huge, "a huge value"));
    // Twice the cap is about 700 chunks of the 100,000.
    let written = huge.0.load(std::sync::atomic::Ordering::Relaxed);
    assert!(written < 1_000, "{written}");
    assert!(h.console().contains("…[cut]\""), "{}", h.console());
}

/// Wide integer token counts keep their full precision in both formats.
#[test]
fn wide_integer_token_counts_keep_their_precision() {
    for format in ["text", "json"] {
        let h = Harness::new(&[("TELMONI_LOG_FORMAT", format)]);
        h.run(|| {
            tracing::info!(target: "telmoni_console", input_tokens = i128::MIN,
                OUTPUT_TOKENS = u128::MAX, private_token = i128::MAX);
        });
        let line = h.console();
        let (input, output, hidden) = if format == "json" {
            (
                "\"input_tokens\":",
                "\"OUTPUT_TOKENS\":",
                "\"private_token\":\"[redacted]\"",
            )
        } else {
            (
                "input_tokens=",
                "OUTPUT_TOKENS=",
                "private_token=[redacted]",
            )
        };
        assert!(line.contains(&format!("{input}{}", i128::MIN)));
        assert!(line.contains(&format!("{output}{}", u128::MAX)));
        assert!(line.contains(hidden));
    }
}
