//! An event or span's fields, collected and redacted on the way in, and the
//! line written from them, as text or JSON.

use std::{
    error::Error,
    fmt::{self, Write as _},
    time::{SystemTime, UNIX_EPOCH},
};

use time::UtcDateTime;
use tracing::{
    Level,
    field::{Field, Visit},
};

use crate::{
    config::Format,
    redact::{self, MAX_MESSAGE_CHARS, MAX_TARGET_CHARS, MAX_VALUE_CHARS, REDACTED},
};

/// A field's value, kept typed so JSON gets numbers as numbers.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Text(String),
    Int(i128),
    Uint(u128),
    Float(f64),
    Bool(bool),
}

/// What a visit to an event or span yields: its message, its fields, and for
/// a record bridged from the `log` crate, that record's own target.
#[derive(Default)]
pub(crate) struct Collector {
    pub message: Option<String>,
    pub values: Vec<(&'static str, Value)>,
    pub log_target: Option<String>,
}

impl Collector {
    /// A text value, written only as far as it could be kept.
    fn text(&mut self, field: &Field, write: impl FnOnce(&mut Capped) -> fmt::Result) {
        let scrubbed = |max: usize| {
            let mut capped = Capped::new(max);
            // Keep the prefix if the writer or the value stops formatting.
            let _ = write(&mut capped);
            redact::scrub(&capped.text, max)
        };
        match field.name() {
            "message" => self.message = Some(scrubbed(MAX_MESSAGE_CHARS)),
            "log.target" => self.log_target = Some(scrubbed(MAX_TARGET_CHARS)),
            _ => self.field(field, false, || Value::Text(scrubbed(MAX_VALUE_CHARS))),
        }
    }

    /// `value` is built only for a field that is shown.
    fn field(&mut self, field: &Field, integer: bool, value: impl FnOnce() -> Value) {
        let name = field.name();
        // Bridged source metadata is not an application field.
        if name.starts_with("log.") {
            return;
        }
        // An integer named for tokens counts them (`max_tokens`); other
        // numbers by a sensitive name can be secrets.
        let count = integer
            && name.len() >= 6
            && name.as_bytes()[name.len() - 6..].eq_ignore_ascii_case(b"tokens");
        let value = if redact::sensitive_name(name) && !count {
            Value::Text(REDACTED.into())
        } else {
            value()
        };
        self.values.push((name, value));
    }

    pub(crate) fn has(&self, name: &str) -> bool {
        self.values.iter().any(|(n, _)| *n == name)
    }
}

/// Formatting that stops where `scrub` stops reading: twice the cap, and one
/// character more to show the value went on.
struct Capped {
    text: String,
    room: usize,
}

impl Capped {
    fn new(max: usize) -> Self {
        Self {
            text: String::new(),
            room: max.saturating_mul(2).saturating_add(1),
        }
    }
}

impl fmt::Write for Capped {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let mut kept = s.len();
        let mut count = 0;
        for (at, _) in s.char_indices() {
            if count == self.room {
                kept = at;
                break;
            }
            count += 1;
        }
        self.text.push_str(&s[..kept]);
        self.room -= count;
        // An error ends the value's formatting: nothing more would be kept.
        if kept < s.len() {
            Err(fmt::Error)
        } else {
            Ok(())
        }
    }
}

pub(super) fn write_error_chain(
    out: &mut impl fmt::Write,
    error: &(dyn Error + 'static),
) -> fmt::Result {
    write!(out, "{error}")?;
    let mut source = error.source();
    while let Some(cause) = source {
        write!(out, ": {cause}")?;
        source = cause.source();
    }
    Ok(())
}

impl Visit for Collector {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.text(field, |out| out.write_str(value));
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.text(field, |out| write!(out, "{value:?}"));
    }

    /// The error and its causes, outermost first.
    fn record_error(&mut self, field: &Field, value: &(dyn Error + 'static)) {
        self.text(field, |out| write_error_chain(out, value));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.record_i128(field, value.into());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.record_u128(field, value.into());
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        self.field(field, true, || Value::Int(value));
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        self.field(field, true, || Value::Uint(value));
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.field(field, false, || Value::Float(value));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.field(field, false, || Value::Bool(value));
    }
}

/// One line's content, before it is written in a format.
pub(crate) struct Line<'a> {
    pub time: SystemTime,
    pub level: Level,
    pub component: &'a str,
    pub message: &'a str,
    /// The event's own fields.
    pub fields: &'a [(&'static str, Value)],
    /// Its spans' fields, innermost first, without names the event has.
    pub context: &'a [(&'static str, Value)],
    /// The innermost span's name.
    pub span: Option<&'a str>,
}

/// Who wrote the line: on every JSON line.
#[derive(Clone, Debug)]
pub(crate) struct Stamp {
    pub service: &'static str,
    pub version: &'static str,
    pub host: Option<String>,
}

/// Keys a JSON line uses for itself; a field by one of these names is
/// written as `field.{name}`.
const RESERVED: [&str; 8] = [
    "timestamp",
    "level",
    "component",
    "message",
    "span",
    "service",
    "version",
    "host",
];

pub(crate) fn write(out: &mut String, line: &Line<'_>, format: Format, stamp: &Stamp, color: bool) {
    match format {
        Format::Text => text(out, line, color),
        Format::Json => {
            json(out, line, stamp).expect("serializing scalar log fields to memory cannot fail");
        }
    }
    out.push('\n');
}

fn text(out: &mut String, line: &Line<'_>, color: bool) {
    out.push_str(&timestamp(line.time));
    out.push(' ');
    let level = line.level.as_str();
    if color {
        let code = match line.level {
            Level::TRACE => "35",
            Level::DEBUG => "34",
            Level::INFO => "32",
            Level::WARN => "33",
            Level::ERROR => "31",
        };
        let _ = write!(out, "\x1b[{code}m{level:>5}\x1b[0m");
    } else {
        let _ = write!(out, "{level:>5}");
    }
    out.push(' ');
    redact::escape_into(out, line.component);
    out.push_str(": ");
    redact::escape_into(out, line.message);
    for (name, value) in line.fields.iter().chain(line.context) {
        out.push(' ');
        out.push_str(name);
        out.push('=');
        text_value(out, value);
    }
    if let Some(span) = line.span {
        out.push_str(" span=");
        redact::escape_into(out, span);
    }
}

fn text_value(out: &mut String, value: &Value) {
    match value {
        Value::Text(s) => {
            let quote = s.is_empty()
                || s.contains(|c: char| c.is_whitespace() || matches!(c, '"' | '=' | '\\'));
            if quote {
                out.push('"');
                for c in s.chars() {
                    // Backslashes too, so `x\"` cannot end the quotes early.
                    if matches!(c, '\\' | '"') {
                        out.push('\\');
                        out.push(c);
                    } else {
                        redact::escape_char(out, c);
                    }
                }
                out.push('"');
            } else {
                redact::escape_into(out, s);
            }
        }
        Value::Int(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Uint(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Float(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Bool(b) => {
            let _ = write!(out, "{b}");
        }
    }
}

fn json(out: &mut String, line: &Line<'_>, stamp: &Stamp) -> serde_json::Result<()> {
    use serde::Serializer as _;
    use serde::ser::SerializeMap as _;

    let mut bytes = Vec::new();
    let mut serializer = serde_json::Serializer::new(&mut bytes);
    let mut map = serializer.serialize_map(None)?;
    map.serialize_entry("timestamp", &timestamp(line.time))?;
    map.serialize_entry("level", line.level.as_str())?;
    map.serialize_entry("component", &visible(line.component))?;
    map.serialize_entry("message", &visible(line.message))?;
    for &(name, ref value) in line.fields.iter().chain(line.context) {
        let key = if RESERVED.contains(&name) {
            format!("field.{name}").into()
        } else {
            visible(name)
        };
        map.serialize_entry(&key, value)?;
    }
    if let Some(span) = line.span {
        map.serialize_entry("span", &visible(span))?;
    }
    map.serialize_entry("service", &visible(stamp.service))?;
    map.serialize_entry("version", &visible(stamp.version))?;
    if let Some(host) = &stamp.host {
        map.serialize_entry("host", &visible(host))?;
    }
    map.end()?;
    out.push_str(std::str::from_utf8(&bytes).expect("JSON is UTF-8"));
    Ok(())
}

impl serde::Serialize for Value {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Text(s) => serializer.serialize_str(&visible(s)),
            Self::Int(n) => serializer.serialize_i128(*n),
            Self::Uint(n) => serializer.serialize_u128(*n),
            Self::Float(n) if n.is_finite() => serializer.serialize_f64(*n),
            Self::Float(n) => serializer.collect_str(n),
            Self::Bool(b) => serializer.serialize_bool(*b),
        }
    }
}

fn visible(s: &str) -> std::borrow::Cow<'_, str> {
    if s.chars().any(redact::unsafe_char) {
        let mut escaped = String::new();
        redact::escape_into(&mut escaped, s);
        escaped.into()
    } else {
        s.into()
    }
}

/// RFC 3339 in UTC to the microsecond: `2026-11-14T22:43:55.885750Z`.
fn timestamp(time: SystemTime) -> String {
    let utc = UtcDateTime::from(time.max(UNIX_EPOCH));
    let (hour, minute, second, micros) = utc.as_hms_micro();
    let date = utc.date();
    format!("{date}T{hour:02}:{minute:02}:{second:02}.{micros:06}Z")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn at(secs: u64, micros: u32) -> SystemTime {
        UNIX_EPOCH + Duration::new(secs, micros * 1000)
    }

    /// Known instants, leap days and century years included.
    #[test]
    fn timestamps_are_rfc3339_utc() {
        for (secs, expected) in [
            (0, "1970-01-01T00:00:00.000000Z"),
            (951_782_400, "2000-02-29T00:00:00.000000Z"),
            (1_700_000_000, "2023-11-14T22:13:20.000000Z"),
            (4_107_542_400, "2100-03-01T00:00:00.000000Z"),
            (1_798_761_599, "2026-12-31T23:59:59.000000Z"),
            (253_402_300_800, "+10000-01-01T00:00:00.000000Z"),
        ] {
            assert_eq!(timestamp(at(secs, 0)), expected, "{secs}");
        }
        assert_eq!(
            timestamp(UNIX_EPOCH - Duration::from_secs(1)),
            "1970-01-01T00:00:00.000000Z"
        );
        assert_eq!(
            timestamp(UNIX_EPOCH + Duration::from_nanos(123_456_999)),
            "1970-01-01T00:00:00.123456Z"
        );
        assert_eq!(
            timestamp(at(1_700_000_000, 885_750)),
            "2023-11-14T22:13:20.885750Z"
        );
    }

    /// The JSON writer preserves the same visible escapes as the serialized scrubbed string.
    #[test]
    fn json_strings_round_trip_visible_characters() {
        let mut raw: String = ('\0'..='\u{1f}').collect();
        raw.push_str("\"\\\u{7f}\u{85}\u{2028}\u{2029}😀\u{e0001}");
        let mut expected = String::new();
        redact::escape_into(&mut expected, &raw);
        let quoted = serde_json::to_string(&Value::Text(raw)).unwrap();
        assert_eq!(quoted, serde_json::to_string(&expected).unwrap());
        assert_eq!(serde_json::from_str::<String>(&quoted).unwrap(), expected);
    }

    /// Multibyte writes retain the extra scalar that distinguishes a cut after redaction.
    #[test]
    fn capped_formatting_keeps_the_scrub_lookahead() {
        let mut out = Capped::new(8);
        out.write_str("😀😀😀😀😀😀😀😀").unwrap();
        out.write_str("éééééééé").unwrap();
        assert!(out.write_str("尾余").is_err());
        assert_eq!(out.text.chars().count(), 17);
        assert!(out.text.ends_with('尾'));
        assert!(out.write_str("x").is_err());
    }

    fn line<'a>(
        fields: &'a [(&'static str, Value)],
        context: &'a [(&'static str, Value)],
    ) -> Line<'a> {
        Line {
            time: at(1_700_000_000, 1),
            level: Level::WARN,
            component: "telmoni_server::request_log",
            message: "a \"quoted\"\nmessage",
            fields,
            context,
            span: Some("request"),
        }
    }

    fn stamp() -> Stamp {
        Stamp {
            service: "telmoni",
            version: "1.2.3",
            host: Some("pod-1".into()),
        }
    }

    /// Text: one line, escapes for line breaks, quotes for spaced values.
    #[test]
    fn text_lines() {
        let fields = [
            ("status", Value::Uint(503)),
            ("note", Value::Text("two words".into())),
            ("bare", Value::Text("one".into())),
            ("ratio", Value::Float(0.5)),
        ];
        let context = [("request_id", Value::Text("r-1".into()))];
        let mut out = String::new();
        write(
            &mut out,
            &line(&fields, &context),
            Format::Text,
            &stamp(),
            false,
        );
        assert_eq!(
            out,
            "2023-11-14T22:13:20.000001Z  WARN telmoni_server::request_log: a \"quoted\"\\nmessage status=503 note=\"two words\" bare=one ratio=0.5 request_id=r-1 span=request\n"
        );
        assert_eq!(out.matches('\n').count(), 1);
    }

    /// A value cannot close its own quotes and pass off text as fields.
    #[test]
    fn text_values_cannot_forge_fields() {
        let fields = [("note", Value::Text(r#"x\" level=ERROR forged="1"#.into()))];
        let mut out = String::new();
        write(&mut out, &line(&fields, &[]), Format::Text, &stamp(), false);
        assert!(
            out.contains(r#"note="x\\\" level=ERROR forged=\"1""#),
            "{out}"
        );
        // Unescaped, the quoted value is exactly what was logged.
        let start = out.find("note=\"").unwrap() + "note=\"".len();
        let mut value = String::new();
        let mut chars = out[start..].chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => value.push(chars.next().unwrap()),
                '"' => break,
                c => value.push(c),
            }
        }
        assert_eq!(value, r#"x\" level=ERROR forged="1"#);
    }

    /// JSON: the schema's keys in order, typed values, reserved names moved aside.
    #[test]
    fn json_lines() {
        let fields = [
            ("status", Value::Uint(503)),
            ("ok", Value::Bool(false)),
            ("delta", Value::Int(-2)),
            ("nan", Value::Float(f64::NAN)),
            ("message", Value::Text("shadow".into())),
        ];
        let context = [("request_id", Value::Text("r-1".into()))];
        let mut out = String::new();
        write(
            &mut out,
            &line(&fields, &context),
            Format::Json,
            &stamp(),
            false,
        );
        assert!(
            out.ends_with("}\n") && out.matches('\n').count() == 1,
            "{out}"
        );
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["timestamp"], "2023-11-14T22:13:20.000001Z");
        assert_eq!(value["level"], "WARN");
        assert_eq!(value["component"], "telmoni_server::request_log");
        assert_eq!(value["message"], "a \"quoted\"\\nmessage");
        assert_eq!(value["status"], 503);
        assert_eq!(value["ok"], false);
        assert_eq!(value["delta"], -2);
        assert_eq!(value["nan"], "NaN");
        assert_eq!(value["field.message"], "shadow");
        assert_eq!(value["request_id"], "r-1");
        assert_eq!(value["span"], "request");
        assert_eq!(value["service"], "telmoni");
        assert_eq!(value["version"], "1.2.3");
        assert_eq!(value["host"], "pod-1");
        assert!(out.starts_with("{\"timestamp\":"), "{out}");
    }

    /// A terminal escape or bidi mark in any value comes out visible, in both formats.
    #[test]
    fn hostile_characters_are_visible_escapes() {
        let fields = [("name", Value::Text("x\u{1b}[2J\u{202e}y".into()))];
        for format in [Format::Text, Format::Json] {
            let mut out = String::new();
            write(&mut out, &line(&fields, &[]), format, &stamp(), false);
            assert!(
                !out.contains('\u{1b}') && !out.contains('\u{202e}'),
                "{format}: {out}"
            );
            if format == Format::Json {
                let value: serde_json::Value = serde_json::from_str(&out).unwrap();
                assert_eq!(value["name"], "x\\u{1b}[2J\\u{202e}y");
            }
        }
    }

    /// Colour only wraps the level.
    #[test]
    fn colour_marks_the_level() {
        let mut out = String::new();
        write(&mut out, &line(&[], &[]), Format::Text, &stamp(), true);
        assert!(out.contains("\x1b[33m WARN\x1b[0m"), "{out}");
    }
}
