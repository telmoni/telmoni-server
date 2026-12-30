//! Provider settings stay on the server and are never included in page state.

use std::{fmt::Display, ops::RangeInclusive, str::FromStr, time::Duration};

use anyhow::{Context, ensure};
use reqwest::{
    Url,
    header::{AUTHORIZATION, HeaderName, HeaderValue},
};
use serde::Serialize;
use telmoni_http::UnsafeEndpoint;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Protocol {
    OpenAi,
    Anthropic,
}

impl FromStr for Protocol {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "openai" => Ok(Self::OpenAi),
            "anthropic" => Ok(Self::Anthropic),
            _ => anyhow::bail!("the provider must be openai or anthropic"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ReasoningEffort {
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
}

impl FromStr for ReasoningEffort {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "none" => Ok(Self::None),
            "minimal" => Ok(Self::Minimal),
            "low" => Ok(Self::Low),
            "medium" => Ok(Self::Medium),
            "high" => Ok(Self::High),
            "xhigh" => Ok(Self::Xhigh),
            _ => anyhow::bail!(
                "the reasoning effort must be none, minimal, low, medium, high or xhigh"
            ),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Endpoint {
    pub(crate) url: Url,
    pub(crate) model: String,
    pub(crate) auth: Option<(HeaderName, HeaderValue)>,
}

/// The assistant's settings, read and checked before the database is
/// touched; `Agent::configured` takes them.
#[derive(Clone)]
pub struct Config {
    pub(crate) protocol: Protocol,
    pub(crate) model: Endpoint,
    pub(crate) embeddings: Endpoint,
    pub(crate) request_dimensions: bool,
    pub(crate) reasoning_effort: Option<ReasoningEffort>,
    pub(crate) max_tokens: u32,
    pub(crate) questions_per_hour: u16,
    /// Questions from everybody together in a rolling day; `None` is no cap.
    pub(crate) questions_per_day: Option<u32>,
}

/// An embedding's width: the passages' column is `vector(768)`.
pub const DIMENSIONS: usize = 768;
/// How long one answer may run.
pub const TURN_TIMEOUT: Duration = Duration::from_secs(180);
pub(crate) const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a provider has to accept the connection.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// `AGENT_MAX_TOKENS` when unset.
pub const DEFAULT_MAX_TOKENS: u32 = 2048;
/// The most `AGENT_MAX_TOKENS` allows: more tokens than this can outgrow an
/// answer's byte limits.
pub const MAX_TOKENS: u32 = 4096;
/// `AGENT_QUESTIONS_PER_HOUR` when unset.
pub const DEFAULT_QUESTIONS_PER_HOUR: u16 = 30;
/// The one vendor host the compatible protocol treats apart.
pub(crate) const OPENAI_HOST: &str = "api.openai.com";
/// The Anthropic protocol's own host, which serves only with a key.
const ANTHROPIC_HOST: &str = "api.anthropic.com";

impl Endpoint {
    pub(crate) fn read(
        get: &impl Fn(&str) -> anyhow::Result<Option<String>>,
        prefix: &str,
        model_key: &str,
        protocol: Protocol,
    ) -> anyhow::Result<Self> {
        let required = |key: &str| get(key)?.with_context(|| format!("{key} is required"));
        let url_key = format!("{prefix}_URL");
        let url = endpoint_url(&required(&url_key)?).with_context(|| url_key.clone())?;
        let key_name = format!("{prefix}_API_KEY");
        let key = get(&key_name)?;
        ensure!(
            key.is_some() || !requires_key(&url),
            "{key_name} is required for this hosted endpoint"
        );
        let auth = if let Some(key) = key {
            let (name, value) = match protocol {
                Protocol::OpenAi => (AUTHORIZATION, format!("Bearer {key}")),
                Protocol::Anthropic => (HeaderName::from_static("x-api-key"), key),
            };
            let mut header = HeaderValue::try_from(value)
                .with_context(|| format!("{key_name} must be text a request header can carry"))?;
            header.set_sensitive(true);
            Some((name, header))
        } else {
            None
        };
        Ok(Endpoint {
            url,
            model: required(model_key)?,
            auth,
        })
    }

    pub(crate) fn embeddings(
        get: &impl Fn(&str) -> anyhow::Result<Option<String>>,
    ) -> anyhow::Result<(Self, bool)> {
        let dimensions = get("EMBEDDINGS_REQUEST_DIMENSIONS")?
            .map(|value| value.parse::<bool>())
            .transpose()
            .context("EMBEDDINGS_REQUEST_DIMENSIONS must be true or false")?;
        Ok((
            Self::read(get, "EMBEDDINGS", "EMBEDDINGS_MODEL", Protocol::OpenAi)?,
            dimensions.unwrap_or(false),
        ))
    }
}

impl Config {
    /// `None` when `AGENT_MODEL_PROVIDER` is unset: the assistant is off.
    /// `get` is the core's reader: it trims each value, reads a blank one
    /// as unset, and refuses one that is no text.
    pub fn from_settings(
        get: impl Fn(&str) -> anyhow::Result<Option<String>>,
    ) -> anyhow::Result<Option<Self>> {
        let Some(provider) = get("AGENT_MODEL_PROVIDER")? else {
            return Ok(None);
        };
        let protocol: Protocol = provider.parse().context("AGENT_MODEL_PROVIDER")?;
        let reasoning_effort = get("AGENT_REASONING_EFFORT")?
            .map(|value| value.parse())
            .transpose()
            .context("AGENT_REASONING_EFFORT")?;
        ensure!(
            protocol == Protocol::OpenAi || reasoning_effort.is_none(),
            "AGENT_REASONING_EFFORT requires the openai-compatible protocol"
        );
        let model = Endpoint::read(&get, "AGENT_MODEL", "AGENT_MODEL", protocol)?;
        let (embeddings, request_dimensions) = Endpoint::embeddings(&get)?;
        Ok(Some(Self {
            protocol,
            model,
            embeddings,
            request_dimensions,
            reasoning_effort,
            max_tokens: bounded(&get, "AGENT_MAX_TOKENS", 1..=MAX_TOKENS)?
                .unwrap_or(DEFAULT_MAX_TOKENS),
            questions_per_hour: bounded(&get, "AGENT_QUESTIONS_PER_HOUR", 1..=1000)?
                .unwrap_or(DEFAULT_QUESTIONS_PER_HOUR),
            questions_per_day: bounded(&get, "AGENT_QUESTIONS_PER_DAY", 1..=1_000_000)?,
        }))
    }
}

/// `key` as a number in `range`, or `None` when it is unset.
fn bounded<T>(
    get: impl Fn(&str) -> anyhow::Result<Option<String>>,
    key: &str,
    range: RangeInclusive<T>,
) -> anyhow::Result<Option<T>>
where
    T: FromStr + PartialOrd + Display,
{
    get(key)?
        .map(|value| {
            value
                .parse()
                .ok()
                .filter(|number| range.contains(number))
                .with_context(|| {
                    format!(
                        "{key} must be between {} and {}",
                        range.start(),
                        range.end()
                    )
                })
        })
        .transpose()
}

/// The hosts of the two protocols the core implements serve only with a key.
fn requires_key(url: &Url) -> bool {
    matches!(url.host_str(), Some(OPENAI_HOST | ANTHROPIC_HOST))
}

fn endpoint_url(value: &str) -> anyhow::Result<Url> {
    let url =
        Url::parse(value).map_err(|_| anyhow::anyhow!("must be an absolute HTTP endpoint"))?;
    let parts = "credentials, queries and fragments do not belong in endpoint URLs";
    match telmoni_http::check_endpoint(&url, true) {
        Err(UnsafeEndpoint::Scheme) => {
            anyhow::bail!("requires HTTPS, or HTTP on loopback for a local model")
        }
        Err(UnsafeEndpoint::Parts) => anyhow::bail!(parts),
        // A request's own query is the protocol's to write.
        Ok(()) => ensure!(url.query().is_none(), parts),
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Configuration from a reader that never refuses a value.
    fn from_values(get: impl Fn(&str) -> Option<String>) -> anyhow::Result<Option<Config>> {
        Config::from_settings(|key| Ok(get(key)))
    }

    fn local_setting(key: &str) -> Option<String> {
        match key {
            "AGENT_MODEL_PROVIDER" => Some("openai".into()),
            "AGENT_MODEL_URL" | "EMBEDDINGS_URL" => Some("http://localhost:11434/v1".into()),
            "AGENT_MODEL" | "EMBEDDINGS_MODEL" => Some("test-model".into()),
            _ => None,
        }
    }

    #[test]
    fn reasoning_effort_is_optional_typed_and_protocol_specific() {
        assert!(
            from_values(local_setting)
                .unwrap()
                .unwrap()
                .reasoning_effort
                .is_none()
        );
        for value in ["none", "minimal", "low", "medium", "high", "xhigh"] {
            let config = from_values(|key| {
                if key == "AGENT_REASONING_EFFORT" {
                    Some(value.into())
                } else {
                    local_setting(key)
                }
            })
            .unwrap()
            .unwrap();
            assert_eq!(
                serde_json::to_value(config.reasoning_effort.unwrap()).unwrap(),
                value
            );
        }
        assert!(
            from_values(|key| match key {
                "AGENT_REASONING_EFFORT" => Some("minimal".into()),
                "AGENT_MODEL_PROVIDER" => Some("anthropic".into()),
                _ => local_setting(key),
            })
            .is_err()
        );
        let error = "sensitive-invalid-value"
            .parse::<ReasoningEffort>()
            .unwrap_err()
            .to_string();
        assert!(!error.contains("sensitive-invalid-value"));
    }

    #[test]
    fn known_hosted_endpoints_require_each_key_before_startup() {
        for host in ["api.openai.com", "api.anthropic.com"] {
            for (url_key, api_key) in [
                ("AGENT_MODEL_URL", "AGENT_MODEL_API_KEY"),
                ("EMBEDDINGS_URL", "EMBEDDINGS_API_KEY"),
            ] {
                let get = |key: &str| {
                    if key == url_key {
                        Some(format!("https://{host}/v1"))
                    } else {
                        local_setting(key)
                    }
                };
                let error = from_values(get).err().unwrap().to_string();
                assert!(error.contains(api_key));
                assert!(!error.contains(host));
                assert!(
                    from_values(|key| if key == api_key {
                        Some("fixture-key".into())
                    } else {
                        get(key)
                    })
                    .is_ok()
                );
            }
        }
        assert!(!requires_key(
            &Url::parse("https://api.openai.com.example.test/v1").unwrap()
        ));
    }

    /// A key no header can carry is refused at startup, by name alone.
    #[test]
    fn a_key_no_header_can_carry_stops_startup() {
        for api_key in ["AGENT_MODEL_API_KEY", "EMBEDDINGS_API_KEY"] {
            let error = from_values(|key| {
                if key == api_key {
                    Some("secret-marker\u{7}key".into())
                } else {
                    local_setting(key)
                }
            })
            .err()
            .unwrap()
            .to_string();
            assert!(error.contains(api_key), "{error}");
            assert!(!error.contains("secret-marker"), "{error}");
        }
    }

    #[test]
    fn endpoints_cannot_smuggle_credentials_or_use_remote_plaintext() {
        for url in [
            "http://example.com",
            "https://secret@example.com",
            "https://example.com?key=secret",
            "file:///etc/passwd",
            "https://example.com/#secret",
        ] {
            assert!(endpoint_url(url).is_err());
        }
        for url in [
            "https://example.com/v1",
            "http://localhost:11434/v1",
            "http://[::1]:11434/v1",
        ] {
            assert!(endpoint_url(url).is_ok());
        }
    }

    #[test]
    fn an_unconfigured_installation_makes_no_provider_choice() {
        assert!(from_values(|_| None).unwrap().is_none());
        let error = from_values(|key| (key == "AGENT_MODEL_PROVIDER").then(|| "openai".into()))
            .err()
            .unwrap();
        assert!(error.to_string().contains("AGENT_MODEL_URL"));
    }

    /// Every number keeps to its range (the reader trims; `telmoni-server` tests it).
    #[test]
    fn numbers_keep_to_their_ranges() {
        let config = from_values(|key| match key {
            "AGENT_MODEL_PROVIDER" => Some("openai".into()),
            "AGENT_MODEL_API_KEY" => Some("fixture-key".into()),
            "AGENT_MAX_TOKENS" => Some("4096".into()),
            "AGENT_QUESTIONS_PER_HOUR" => Some("12".into()),
            _ => local_setting(key),
        })
        .unwrap()
        .unwrap();
        let (name, value) = config.model.auth.unwrap();
        assert_eq!(name, "authorization");
        assert_eq!(value, "Bearer fixture-key");
        assert!(value.is_sensitive());
        assert_eq!(
            (config.max_tokens, config.questions_per_hour),
            (MAX_TOKENS, 12)
        );
        let defaults = from_values(local_setting).unwrap().unwrap();
        assert_eq!(
            (defaults.max_tokens, defaults.questions_per_hour),
            (DEFAULT_MAX_TOKENS, DEFAULT_QUESTIONS_PER_HOUR)
        );
        for (key, refused) in [
            ("AGENT_MAX_TOKENS", "0"),
            ("AGENT_MAX_TOKENS", "4097"),
            ("AGENT_QUESTIONS_PER_HOUR", "1001"),
            ("AGENT_QUESTIONS_PER_HOUR", "lots"),
            ("EMBEDDINGS_REQUEST_DIMENSIONS", "yes"),
        ] {
            let error = from_values(|k| {
                if k == key {
                    Some(refused.into())
                } else {
                    local_setting(k)
                }
            })
            .err()
            .unwrap_or_else(|| panic!("{key}={refused} was accepted"));
            assert!(error.to_string().contains(key), "{key}={refused}: {error}");
        }
    }

    #[test]
    fn the_daily_question_cap_is_optional_and_bounded() {
        let read = |cap: Option<&str>| {
            from_values(|key| match key {
                "AGENT_QUESTIONS_PER_DAY" => cap.map(str::to_owned),
                _ => local_setting(key),
            })
        };
        assert_eq!(read(None).unwrap().unwrap().questions_per_day, None);
        assert_eq!(
            read(Some("500")).unwrap().unwrap().questions_per_day,
            Some(500)
        );
        for refused in ["0", "-1", "lots", "1000001"] {
            assert!(read(Some(refused)).is_err(), "{refused}");
        }
    }

    /// A value the core's reader refuses stops startup rather than turning the assistant off.
    #[test]
    fn a_refused_value_stops_startup() {
        let error = Config::from_settings(|key| {
            if key == "AGENT_MODEL_PROVIDER" {
                anyhow::bail!("{key} must contain text");
            }
            Ok(local_setting(key))
        })
        .err()
        .unwrap();
        assert_eq!(error.to_string(), "AGENT_MODEL_PROVIDER must contain text");
    }
}
