//! For tests: what code under test emits, before any redaction, to prove
//! something is never logged, and a test run again in a process of its own.

use std::{
    fmt::{Debug, Write as _},
    process::{Command, Output},
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use tracing::{
    Event, Metadata, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
    subscriber::{DefaultGuard, Interest},
};

/// This thread's events and span fields, a `name=value` line each, errors
/// with their causes, until dropped. An event's or new span's line starts
/// with its `level` and `target`. Async tests need a current-thread
/// runtime (`#[tokio::test]`'s and `#[sqlx::test]`'s), so their tasks stay
/// here. Takes the process's global default: install no other.
pub struct Capture {
    text: Arc<Mutex<String>>,
    _scope: DefaultGuard,
}

impl Capture {
    #[must_use]
    pub fn start() -> Self {
        keep_every_callsite_open();
        let text = Arc::new(Mutex::new(String::new()));
        let scope = tracing::subscriber::set_default(Recorder(text.clone()));
        Self {
            text,
            _scope: scope,
        }
    }

    /// Everything captured so far.
    #[must_use]
    pub fn text(&self) -> String {
        self.text
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// tracing decides whether a callsite is wanted when a thread first reaches
/// it, and a thread with no subscriber decides "never" for every capture
/// after. A global subscriber that answers "ask each time" prevents that.
fn keep_every_callsite_open() {
    static OPEN: OnceLock<()> = OnceLock::new();
    OPEN.get_or_init(|| {
        let _ = tracing::subscriber::set_global_default(Open);
    });
}

/// Records nothing; only keeps callsites asking the thread's subscriber.
struct Open;

impl Subscriber for Open {
    fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
        Interest::sometimes()
    }
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        false
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, _: &Event<'_>) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

struct Recorder(Arc<Mutex<String>>);

impl Recorder {
    /// A later span record has no metadata of its own, so no `origin`.
    fn line(&self, origin: Option<&Metadata<'_>>, record: impl FnOnce(&mut dyn Visit)) {
        let mut text = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(origin) = origin {
            let _ = write!(text, "level={} target={} ", origin.level(), origin.target());
        }
        record(&mut Fields(&mut text));
        text.push('\n');
    }
}

impl Subscriber for Recorder {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, span: &Attributes<'_>) -> Id {
        self.line(Some(span.metadata()), |fields| span.record(fields));
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, values: &Record<'_>) {
        self.line(None, |fields| values.record(fields));
    }
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        self.line(Some(event.metadata()), |fields| event.record(fields));
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

struct Fields<'a>(&'a mut String);

impl Visit for Fields<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        let _ = write!(self.0, "{}={value:?} ", field.name());
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        let _ = write!(self.0, "{}=", field.name());
        let _ = crate::format::write_error_chain(self.0, value);
        self.0.push(' ');
    }
}

/// This test binary, set to run `test` alone (its path, as `--exact` names
/// it): for a test that needs a process of its own, to set the environment
/// or a global. The caller adds the rest, then runs it with [`passed`].
#[must_use]
pub fn rerun(test: &str) -> Command {
    let mut child = Command::new(std::env::current_exe().expect("the test binary"));
    child.args(["--exact", test]);
    child
}

/// Runs a [`rerun`] and asserts that its test ran and passed: a renamed test
/// would leave the child nothing to run, which also succeeds. Its output.
#[track_caller]
pub fn passed(child: &mut Command) -> Output {
    let output = child.output().expect("the test binary runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed;"),
        "{child:?}\n{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[cfg(test)]
mod tests {
    use std::{error::Error, fmt};

    use super::Capture;

    #[derive(Debug)]
    struct Failed(std::io::Error);

    impl fmt::Display for Failed {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("it failed")
        }
    }

    impl Error for Failed {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            Some(&self.0)
        }
    }

    fn emit(marker: &str) {
        let error = Failed(std::io::Error::other("its cause"));
        tracing::info!(marker, error = &error as &dyn Error, "an event");
    }

    /// Another thread cannot cache away a live capture's first event.
    #[test]
    fn a_callsite_first_reached_elsewhere_is_still_captured() {
        let mode = std::env::var("TELMONI_CAPTURE_TEST_CHILD");
        let Ok(mode) = mode else {
            // A fresh process cannot inherit dispatches from parallel tests.
            for mode in ["empty", "global"] {
                super::passed(
                    super::rerun(
                        "test_support::tests::a_callsite_first_reached_elsewhere_is_still_captured",
                    )
                    .arg("--nocapture")
                    .env("TELMONI_CAPTURE_TEST_CHILD", mode),
                );
            }
            return;
        };
        if mode == "global" {
            tracing::subscriber::set_global_default(tracing::subscriber::NoSubscriber::default())
                .unwrap();
        }
        let capture = Capture::start();
        std::thread::spawn(|| emit("unheard")).join().unwrap();
        emit("heard");
        let text = capture.text();
        assert!(text.contains("marker=\"heard\""), "{text}");
        assert!(text.contains("error=it failed: its cause"), "{text}");
        assert!(!text.contains("unheard"), "{text}");
    }

    /// A line says how loud its event was and where it was aimed.
    #[test]
    fn a_line_starts_with_its_level_and_target() {
        let capture = Capture::start();
        tracing::warn!(target: "fixture_target", marker = "loud", "an event");
        tracing::debug!(marker = "quiet", "an event");
        let text = capture.text();
        let line = |marker: &str| {
            text.lines()
                .find(|line| line.contains(marker))
                .unwrap_or_else(|| panic!("{marker} missing from {text}"))
        };
        assert!(
            line("\"loud\"").starts_with("level=WARN target=fixture_target "),
            "{text}"
        );
        assert!(
            line("\"quiet\"").starts_with(&format!("level=DEBUG target={} ", module_path!())),
            "{text}"
        );
    }
}
