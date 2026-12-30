//! The `TELMONI_LOG_*` settings: read once at start-up, refused when wrong.

use std::{collections::HashSet, fmt, str::FromStr};

use tracing::level_filters::LevelFilter;

const LEVEL: &str = "TELMONI_LOG_LEVEL";
const FORMAT: &str = "TELMONI_LOG_FORMAT";
const COMPONENT_LEVELS: &str = "TELMONI_LOG_COMPONENT_LEVELS";
const VARIABLES: [&str; 3] = [LEVEL, FORMAT, COMPONENT_LEVELS];

/// What Telmoni's own components are named after.
pub(crate) const FIRST_PARTY: &str = "telmoni";

/// Named levels only, so a mistyped number cannot enable verbose logging.
fn parse_level(setting: &str, raw: &str) -> Result<LevelFilter, ConfigError> {
    Ok(match raw.trim().to_ascii_lowercase().as_str() {
        "trace" => LevelFilter::TRACE,
        "debug" => LevelFilter::DEBUG,
        "info" => LevelFilter::INFO,
        "warn" | "warning" => LevelFilter::WARN,
        "error" => LevelFilter::ERROR,
        "off" => LevelFilter::OFF,
        _ => {
            return Err(ConfigError::new(format!(
                "{setting} requires a level (trace, debug, info, warn, error or off)"
            )));
        }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Text,
    Json,
}

impl FromStr for Format {
    type Err = ConfigError;

    fn from_str(raw: &str) -> Result<Self, ConfigError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "text" => Ok(Self::Text),
            "json" => Ok(Self::Json),
            _ => Err(ConfigError::new(format!("{FORMAT} must be text or json"))),
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Text => "text",
            Self::Json => "json",
        })
    }
}

/// The most specific rule wins: the longest name, then a name over a `*` prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Components {
    rules: Vec<Rule>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    key: String,
    wildcard: bool,
    threshold: LevelFilter,
}

impl Rule {
    fn matches(&self, target: &str) -> bool {
        if self.wildcard {
            return target.starts_with(&self.key);
        }
        target == self.key
            || target
                .strip_prefix(&self.key)
                .is_some_and(|rest| rest.starts_with("::"))
    }
}

impl Components {
    fn defaults() -> Self {
        let mut components = Self { rules: Vec::new() };
        components.set(FIRST_PARTY.into(), true, LevelFilter::TRACE);
        components.set(String::new(), true, LevelFilter::INFO);
        components
    }

    fn set(&mut self, key: String, wildcard: bool, threshold: LevelFilter) {
        self.rules
            .retain(|r| r.key != key || r.wildcard != wildcard);
        self.rules.push(Rule {
            key,
            wildcard,
            threshold,
        });
        // Most specific first: longer names, then names over prefixes.
        self.rules.sort_by(|a, b| {
            b.key
                .len()
                .cmp(&a.key.len())
                .then(a.wildcard.cmp(&b.wildcard))
        });
    }

    pub(crate) fn threshold(&self, target: &str) -> LevelFilter {
        self.rules
            .iter()
            .find(|r| r.matches(target))
            .map_or(LevelFilter::INFO, |r| r.threshold)
    }
}

impl fmt::Display for Components {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, rule) in self.rules.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            let star = if rule.wildcard { "*" } else { "" };
            write!(f, "{}{star}={}", rule.key, rule.threshold)?;
        }
        Ok(())
    }
}

/// A setting that cannot be used, named, with what it should be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError(String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

impl ConfigError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Config {
    pub level: LevelFilter,
    pub format: Format,
    pub components: Components,
    /// `TELMONI_LOG_*` names that are not settings, sorted.
    pub unknown: Vec<String>,
    /// `RUST_LOG` is set, though nothing reads it.
    pub rust_log: bool,
}

impl Config {
    pub(crate) fn from_env() -> Result<Self, ConfigError> {
        // A name that is not text names no setting.
        let vars: Vec<(String, String)> = std::env::vars_os()
            .filter_map(|(name, value)| {
                Some((
                    name.into_string().ok()?,
                    value.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        Self::from_vars(&vars)
    }

    /// From the environment's pairs, names and values.
    pub(crate) fn from_vars(
        vars: &[(impl AsRef<str>, impl AsRef<str>)],
    ) -> Result<Self, ConfigError> {
        // An empty value is unset, as `.env.example`'s `NAME=` lines are.
        let set = |name: &str| {
            vars.iter()
                .find(|(n, _)| n.as_ref() == name)
                .map(|(_, v)| v.as_ref().trim())
                .filter(|v| !v.is_empty())
        };
        let level = set(LEVEL)
            .map(|raw| parse_level(LEVEL, raw))
            .transpose()?
            .unwrap_or(LevelFilter::INFO);
        let format = set(FORMAT)
            .map(str::parse)
            .transpose()?
            .unwrap_or(Format::Text);

        let mut components = Components::defaults();
        if let Some(raw) = set(COMPONENT_LEVELS) {
            let mut seen = HashSet::new();
            for entry in raw.split(',').map(str::trim).filter(|e| !e.is_empty()) {
                let Some((key, value)) = entry.split_once('=') else {
                    return Err(ConfigError::new(format!(
                        "{COMPONENT_LEVELS} requires component=level"
                    )));
                };
                let Some((base, wildcard)) = component_key(key.trim()) else {
                    return Err(ConfigError::new(format!(
                        "{COMPONENT_LEVELS} requires a crate or module path optionally ending in *"
                    )));
                };
                let threshold = parse_level(COMPONENT_LEVELS, value)?;
                if !seen.insert((base.clone(), wildcard)) {
                    return Err(ConfigError::new(format!(
                        "{COMPONENT_LEVELS} repeats a component"
                    )));
                }
                components.set(base, wildcard, threshold);
            }
        }

        let mut unknown: Vec<String> = vars
            .iter()
            .map(|(name, _)| name.as_ref())
            .filter(|name| name.starts_with("TELMONI_LOG_") && !VARIABLES.contains(name))
            .map(str::to_owned)
            .collect();
        unknown.sort_unstable();
        unknown.dedup();
        Ok(Self {
            level,
            format,
            components,
            unknown,
            rust_log: vars.iter().any(|(name, _)| name.as_ref() == "RUST_LOG"),
        })
    }
}

fn component_key(raw: &str) -> Option<(String, bool)> {
    let (base, wildcard) = match raw.strip_suffix('*') {
        Some(base) => (base, true),
        None => (raw, false),
    };
    if base.is_empty() {
        return wildcard.then(|| (String::new(), true));
    }
    let path = if wildcard {
        base.strip_suffix("::").unwrap_or(base)
    } else {
        base
    };
    let valid = !path.is_empty()
        && path.split("::").all(|segment| {
            !segment.is_empty()
                && segment
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
    valid.then(|| (base.to_owned(), wildcard))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(vars: &[(&str, &str)]) -> Result<Config, ConfigError> {
        Config::from_vars(vars)
    }

    /// Named levels are case-insensitive; removed levels and numeric aliases are refused.
    #[test]
    fn level_names_parse_in_any_case() {
        for (raw, expected) in [
            ("trace", LevelFilter::TRACE),
            ("DEBUG", LevelFilter::DEBUG),
            ("Info", LevelFilter::INFO),
            ("warn", LevelFilter::WARN),
            ("WARNING", LevelFilter::WARN),
            ("error", LevelFilter::ERROR),
            (" OFF ", LevelFilter::OFF),
        ] {
            assert_eq!(parse_level(LEVEL, raw), Ok(expected), "{raw}");
        }
        for bad in [
            "",
            "fatal",
            "verbose",
            "critical",
            "5",
            "info,debug",
            "tr ace",
        ] {
            assert!(parse_level(LEVEL, bad).is_err(), "{bad}");
        }
    }

    /// Defaults and blank values keep INFO text with libraries quiet below INFO.
    #[test]
    fn defaults_and_empty_values() {
        for vars in [
            vec![],
            vec![("TELMONI_LOG_LEVEL", " "), ("TELMONI_LOG_FORMAT", "")],
        ] {
            let c = config(&vars).unwrap();
            assert_eq!(c.level, LevelFilter::INFO);
            assert_eq!(c.format, Format::Text);
            assert_eq!(
                c.components.threshold("telmoni_auth::store"),
                LevelFilter::TRACE
            );
            assert_eq!(c.components.threshold("sqlx::query"), LevelFilter::INFO);
            assert!(c.unknown.is_empty() && !c.rust_log);
        }
        let c = config(&[("TELMONI_LOG_LEVEL", "off"), ("TELMONI_LOG_FORMAT", "JSON")]).unwrap();
        assert_eq!(c.level, LevelFilter::OFF);
        assert_eq!(c.format, Format::Json);
    }

    /// Malformed settings are refused by name, including FATAL in component rules.
    #[test]
    fn bad_values_are_refused_by_name() {
        for (vars, needle) in [
            (
                vec![("TELMONI_LOG_LEVEL", "verbose")],
                "TELMONI_LOG_LEVEL requires a level",
            ),
            (
                vec![("TELMONI_LOG_LEVEL", "fatal")],
                "TELMONI_LOG_LEVEL requires a level",
            ),
            (
                vec![("TELMONI_LOG_FORMAT", "xml")],
                "TELMONI_LOG_FORMAT must be text or json",
            ),
            (
                vec![("TELMONI_LOG_COMPONENT_LEVELS", "telmoni_auth")],
                "TELMONI_LOG_COMPONENT_LEVELS requires component=level",
            ),
            (
                vec![("TELMONI_LOG_COMPONENT_LEVELS", "telmoni auth=debug")],
                "TELMONI_LOG_COMPONENT_LEVELS requires a crate or module path",
            ),
            (
                vec![("TELMONI_LOG_COMPONENT_LEVELS", "telmoni_auth=loud")],
                "TELMONI_LOG_COMPONENT_LEVELS requires a level",
            ),
            (
                vec![("TELMONI_LOG_COMPONENT_LEVELS", "telmoni_log=fatal")],
                "TELMONI_LOG_COMPONENT_LEVELS requires a level",
            ),
            (
                vec![("TELMONI_LOG_COMPONENT_LEVELS", "a::=debug")],
                "TELMONI_LOG_COMPONENT_LEVELS requires a crate or module path",
            ),
            (
                vec![("TELMONI_LOG_COMPONENT_LEVELS", "sqlx=debug,sqlx=info")],
                "TELMONI_LOG_COMPONENT_LEVELS repeats a component",
            ),
        ] {
            let error = config(&vars).unwrap_err().to_string();
            assert!(error.contains(needle), "{vars:?}: {error}");
        }
    }

    /// Refusing a setting keeps its value out of emergency output.
    #[test]
    fn a_bad_value_is_never_quoted() {
        for (key, value) in [
            ("TELMONI_LOG_LEVEL", "private-marker"),
            ("TELMONI_LOG_FORMAT", "private-marker"),
            (
                "TELMONI_LOG_COMPONENT_LEVELS",
                "https://example.test/private-marker",
            ),
            ("TELMONI_LOG_COMPONENT_LEVELS", "private-marker=info"),
            ("TELMONI_LOG_COMPONENT_LEVELS", "sqlx=private-marker"),
            (
                "TELMONI_LOG_COMPONENT_LEVELS",
                "private_marker=debug,private_marker=off",
            ),
        ] {
            let error = config(&[(key, value)]).unwrap_err().to_string();
            assert!(error.contains(key) && !error.contains("private"), "{error}");
        }
        let error = config(&[("TELMONI_LOG_LEVEL", "a\nb\u{1b}[31m")])
            .unwrap_err()
            .to_string();
        assert!(
            !error.contains('\n') && !error.contains('\u{1b}'),
            "{error}"
        );
        let long = "x".repeat(500);
        let error = config(&[("TELMONI_LOG_LEVEL", &long)])
            .unwrap_err()
            .to_string();
        assert!(error.len() < 160, "{error}");
    }

    /// Specific names beat prefixes; targets need no registration and module boundaries hold.
    #[test]
    fn component_rules_match_the_most_specific() {
        let c = config(&[("TELMONI_LOG_COMPONENT_LEVELS",
            "telmoni=info,telmoni_auth=debug,telmoni_auth::store=trace,sqlx=warn,telmoni_extra*=error,hyper=off,*=error")]).unwrap();
        for (target, expected) in [
            ("telmoni", LevelFilter::INFO),
            ("telmoni::anything", LevelFilter::INFO),
            ("telmoni_auth", LevelFilter::DEBUG),
            ("telmoni_auth::service", LevelFilter::DEBUG),
            ("telmoni_auth::store", LevelFilter::TRACE),
            ("telmoni_auth::store::inner", LevelFilter::TRACE),
            ("telmoni_auth_provider", LevelFilter::TRACE),
            ("telmoni_server::request_log", LevelFilter::TRACE),
            ("telmoni_extra_payments::client", LevelFilter::ERROR),
            ("sqlx::query", LevelFilter::WARN),
            ("hyper::proto", LevelFilter::OFF),
            ("reqwest::connect", LevelFilter::ERROR),
        ] {
            assert_eq!(c.components.threshold(target), expected, "{target}");
        }
        assert!(c.unknown.is_empty() && !c.rust_log);
    }

    /// An operator's rule replaces a built-in rule of the same name.
    #[test]
    fn rules_replace_the_defaults() {
        let c = config(&[("TELMONI_LOG_COMPONENT_LEVELS", "telmoni*=warn,*=off")]).unwrap();
        assert_eq!(c.components.threshold("telmoni_console"), LevelFilter::WARN);
        assert_eq!(c.components.threshold("sqlx"), LevelFilter::OFF);
        assert_eq!(c.components.to_string(), "telmoni*=warn, *=off");
    }

    /// Unknown settings are warned about and ignored; arbitrary component names are accepted.
    #[test]
    fn unknown_settings_are_reported() {
        let c = config(&[
            ("TELMONI_LOG_COMPONENT_LEVELS", "other_library=debug"),
            ("TELMONI_LOG_CONSOLE_ENABLED", "false"),
            ("TELMONI_LOG_CONSOLE_LEVEL", "off"),
            ("TELMONI_LOG_DIAGNOSTIC_ENABLED", "true"),
            ("TELMONI_LOG_FILE_MAX_BACKUPS", "7"),
            ("RUST_LOG", "debug"),
        ])
        .unwrap();
        assert_eq!(c.level, LevelFilter::INFO);
        assert_eq!(c.components.threshold("other_library"), LevelFilter::DEBUG);
        assert_eq!(
            c.unknown,
            [
                "TELMONI_LOG_CONSOLE_ENABLED",
                "TELMONI_LOG_CONSOLE_LEVEL",
                "TELMONI_LOG_DIAGNOSTIC_ENABLED",
                "TELMONI_LOG_FILE_MAX_BACKUPS",
            ]
        );
        assert!(c.rust_log);
    }
}
