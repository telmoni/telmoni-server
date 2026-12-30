//! Keeps redacted span fields and writes filtered events to standard output.

use std::{
    io::{self, Write},
    sync::Once,
    time::SystemTime,
};

#[cfg(test)]
use std::sync::{Arc, Mutex};

use tracing::{
    Event, Metadata, Subscriber,
    level_filters::LevelFilter,
    span::{Attributes, Id, Record},
    subscriber::Interest,
};
use tracing_subscriber::{
    layer::{Context, Layer},
    registry::LookupSpan,
};

use crate::{
    config::{Components, FIRST_PARTY, Format},
    format::{self, Collector, Line, Stamp, Value},
};

/// A span's fields, redacted once when recorded and read by every line in it.
struct SpanFields(Vec<(&'static str, Value)>);

pub(crate) enum Out {
    Stdout,
    #[cfg(test)]
    Memory(Arc<Mutex<Vec<u8>>>),
}

pub(crate) struct Sink {
    pub level: LevelFilter,
    pub components: Components,
    pub format: Format,
    pub color: bool,
    pub out: Out,
    pub stamp: Stamp,
}

impl<S> Layer<S> for Sink
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn enabled(&self, meta: &Metadata<'_>, _: Context<'_, S>) -> bool {
        self.accepts(meta)
    }

    fn register_callsite(&self, meta: &'static Metadata<'static>) -> Interest {
        // Bridged records share a callsite; their real targets need individual checks.
        if meta.target() == "log" {
            return Interest::sometimes();
        }
        if self.accepts(meta) {
            Interest::always()
        } else {
            Interest::never()
        }
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        // Telmoni's spans keep context above the event threshold.
        Some(if self.level == LevelFilter::OFF {
            LevelFilter::OFF
        } else {
            LevelFilter::TRACE
        })
    }

    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        let mut fields = Collector::default();
        attrs.record(&mut fields);
        if let Some(span) = ctx.span(id) {
            span.extensions_mut().insert(SpanFields(fields.values));
        }
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        let mut fields = Collector::default();
        values.record(&mut fields);
        let Some(span) = ctx.span(id) else {
            return;
        };
        let mut extensions = span.extensions_mut();
        if let Some(stored) = extensions.get_mut::<SpanFields>() {
            for (name, value) in fields.values {
                stored.0.retain(|(n, _)| *n != name);
                stored.0.push((name, value));
            }
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let meta = event.metadata();
        let mut fields = Collector::default();
        event.record(&mut fields);
        let mut context: Vec<(&'static str, Value)> = Vec::new();
        let mut span = None;
        if let Some(scope) = ctx.event_scope(event) {
            for entered in scope {
                span.get_or_insert(entered.name());
                if let Some(stored) = entered.extensions().get::<SpanFields>() {
                    for (name, value) in &stored.0 {
                        if !fields.has(name) && !context.iter().any(|(n, _)| n == name) {
                            context.push((name, value.clone()));
                        }
                    }
                }
            }
        }
        let line = Line {
            time: SystemTime::now(),
            level: *meta.level(),
            component: fields.log_target.as_deref().unwrap_or(meta.target()),
            message: fields.message.as_deref().unwrap_or_default(),
            fields: &fields.values,
            context: &context,
            span,
        };
        self.emit(&line);
    }
}

impl Sink {
    fn accepts(&self, meta: &Metadata<'_>) -> bool {
        if self.level == LevelFilter::OFF {
            return false;
        }
        // rmcp traces complete tool arguments and replies. Its startup
        // event also includes client-supplied metadata on every request, and
        // its debug events carry whatever error object a client sent.
        if meta.target().starts_with("rmcp::")
            && (*meta.level() == tracing::Level::TRACE
                || meta.fields().field("peer_info").is_some()
                || (*meta.level() == tracing::Level::DEBUG
                    && meta.fields().field("error").is_some()))
        {
            return false;
        }
        // A request id stays on events even when its span's component is quieter.
        if meta.is_span() && meta.target().starts_with(FIRST_PARTY) {
            return true;
        }
        meta.level() <= &self.components.threshold(meta.target())
            && (meta.is_span() || meta.level() <= &self.level)
    }

    fn emit(&self, line: &Line<'_>) {
        let mut text = String::with_capacity(256);
        format::write(&mut text, line, self.format, &self.stamp, self.color);
        match &self.out {
            Out::Stdout => {
                if io::stdout().lock().write_all(text.as_bytes()).is_err() {
                    static REPORTED: Once = Once::new();
                    REPORTED.call_once(|| {
                        crate::emergency("cannot write log lines to standard output");
                    });
                }
            }
            #[cfg(test)]
            Out::Memory(buffer) => {
                if let Ok(mut buffer) = buffer.lock() {
                    buffer.extend_from_slice(text.as_bytes());
                }
            }
        }
    }
}
