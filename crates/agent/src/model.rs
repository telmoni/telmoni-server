//! Provider streams are bounded and never expose their raw errors.

use async_trait::async_trait;
use reqwest::{Client, RequestBuilder, Response, header::HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use telmoni_http::BodyError;
use telmoni_types::{Error, millis};
use tokio::sync::watch;

use crate::config::{Config, DIMENSIONS, IDLE_TIMEOUT, OPENAI_HOST, Protocol, TURN_TIMEOUT};

const MAX_ANSWER_BYTES: usize = 32_768;
const MAX_EVENT_BYTES: usize = 65_536;
const MAX_STREAM_BYTES: usize = 2 * 1024 * 1024;
const MAX_EMBEDDING_BYTES: usize = 4 * 1024 * 1024;
/// The most texts one embedding request carries; the docs index sends batches of it.
pub(crate) const EMBED_BATCH: usize = 16;

/// Who said a message in a conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Speaker {
    User,
    Assistant,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Message {
    pub role: Speaker,
    pub content: String,
}

pub struct Answer {
    pub text: String,
    pub limited: bool,
}

/// A text's meaning: `DIMENSIONS` finite numbers, not all zero.
#[derive(Clone, Debug, PartialEq)]
pub struct Embedding(Vec<f32>);

impl Embedding {
    /// `None` for the wrong width, a value that is not finite, or all zeros.
    #[must_use]
    pub fn new(values: Vec<f32>) -> Option<Self> {
        (values.len() == DIMENSIONS
            && values.iter().all(|v| v.is_finite())
            && values.iter().any(|v| *v != 0.0))
        .then_some(Self(values))
    }

    /// pgvector's text form, for a `$n::vector` parameter.
    pub(crate) fn literal(&self) -> String {
        let values: Vec<String> = self.0.iter().map(ToString::to_string).collect();
        format!("[{}]", values.join(","))
    }
}

#[async_trait]
pub trait Model: Send + Sync {
    fn embedding_key(&self) -> String;
    async fn embed(&self, texts: &[String]) -> Result<Vec<Embedding>, Error>;
    async fn answer(
        &self,
        system: &str,
        history: &[Message],
        progress: watch::Sender<String>,
    ) -> Result<Answer, Error>;
}

pub(crate) struct HttpModel {
    /// For the model's endpoint.
    chat: Client,
    /// For the embeddings' endpoint, which may be elsewhere.
    embed: Client,
    config: Config,
}

/// A client for `url`, with a turn's deadlines.
fn client_for(url: &reqwest::Url) -> anyhow::Result<Client> {
    Ok(telmoni_http::client_for(url)
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(TURN_TIMEOUT)
        .read_timeout(IDLE_TIMEOUT)
        .build()?)
}

impl HttpModel {
    pub(crate) fn new(config: Config) -> anyhow::Result<Self> {
        Ok(Self {
            chat: client_for(&config.model.url)?,
            embed: client_for(&config.embeddings.url)?,
            config,
        })
    }

    /// The chat request for this protocol, its key included.
    fn chat(&self, system: &str, history: &[Message]) -> Result<RequestBuilder, Error> {
        let config = &self.config;
        let request = match config.protocol {
            Protocol::OpenAi => {
                let mut messages = vec![json!({"role": "system", "content": system})];
                for message in history {
                    messages.push(serde_json::to_value(message).map_err(|_| unavailable())?);
                }
                let mut body = json!({
                    "model": config.model.model,
                    "messages": messages,
                    "stream": true,
                });
                body[token_limit_field(&config.model.url)] = json!(config.max_tokens);
                if let Some(effort) = config.reasoning_effort {
                    body["reasoning_effort"] = json!(effort);
                }
                self.chat
                    .post(endpoint(&config.model.url, "/chat/completions"))
                    .json(&body)
            }
            Protocol::Anthropic => self
                .chat
                .post(endpoint(&config.model.url, "/v1/messages"))
                .header("anthropic-version", "2023-06-01")
                .json(&json!({
                    "model": config.model.model,
                    "system": system,
                    "messages": history,
                    "max_tokens": config.max_tokens,
                    "stream": true,
                })),
        };
        Ok(match (&config.model.key, config.protocol) {
            (None, _) => request,
            (Some(key), Protocol::OpenAi) => request.bearer_auth(key),
            (Some(key), Protocol::Anthropic) => request.header("x-api-key", secret(key)?),
        })
    }
}

pub(crate) fn unavailable() -> Error {
    Error::Forbidden("The assistant could not finish this response. Please try again.".into())
}

/// Why a provider call failed, logged where it is known: the person only
/// sees [`unavailable`], and the provider's own text is never kept.
fn failed(call: &'static str, reason: &'static str) -> Error {
    tracing::warn!(
        event = "assistant.provider_failed",
        call,
        reason,
        "the model provider's reply could not be used"
    );
    unavailable()
}

fn transport_failed(call: &'static str, e: &reqwest::Error) -> Error {
    let reason = if e.is_timeout() {
        "timed out"
    } else if e.is_connect() {
        "could not connect"
    } else {
        "the request failed"
    };
    failed(call, reason)
}

fn refused(call: &'static str, status: reqwest::StatusCode) -> Error {
    tracing::warn!(
        event = "assistant.provider_refused",
        call,
        status = status.as_u16(),
        "the model provider refused the request"
    );
    unavailable()
}

/// A key as a header that debug output hides, as `bearer_auth` makes its own.
fn secret(key: &str) -> Result<HeaderValue, Error> {
    let mut value = HeaderValue::from_str(key)
        .map_err(|_| failed("answer", "the API key is not a valid header value"))?;
    value.set_sensitive(true);
    Ok(value)
}

fn endpoint(base: &reqwest::Url, path: &str) -> String {
    format!("{}{path}", base.as_str().trim_end_matches('/'))
}

#[async_trait]
impl Model for HttpModel {
    fn embedding_key(&self) -> String {
        format!(
            "{}\n{}\n{}",
            self.config.embeddings.url, self.config.embeddings.model, DIMENSIONS
        )
    }

    async fn embed(&self, texts: &[String]) -> Result<Vec<Embedding>, Error> {
        if texts.is_empty() || texts.len() > EMBED_BATCH {
            return Err(crate::docs::rejected(
                "an embedding request held no texts or more than one batch",
                texts.len(),
            ));
        }
        let mut body = json!({"model": self.config.embeddings.model, "input": texts});
        if self.config.request_dimensions {
            body["dimensions"] = json!(DIMENSIONS);
        }
        let mut request = self
            .embed
            .post(endpoint(&self.config.embeddings.url, "/embeddings"))
            .json(&body);
        if let Some(key) = &self.config.embeddings.key {
            request = request.bearer_auth(key);
        }
        let started = std::time::Instant::now();
        let response = request
            .send()
            .await
            .map_err(|e| transport_failed("embeddings", &e))?;
        if !response.status().is_success() {
            return Err(refused("embeddings", response.status()));
        }
        #[derive(Deserialize)]
        struct Item {
            // Protobuf-backed endpoints leave index 0 out.
            #[serde(default)]
            index: usize,
            embedding: Vec<f32>,
        }
        #[derive(Deserialize)]
        struct Embeddings {
            data: Vec<Item>,
        }
        let decoded: Embeddings =
            serde_json::from_slice(&bounded(response, MAX_EMBEDDING_BYTES).await?)
                .map_err(|_| failed("embeddings", "the reply was not embeddings"))?;
        if decoded.data.len() != texts.len() {
            return Err(failed(
                "embeddings",
                "the reply held the wrong number of vectors",
            ));
        }
        let mut result = vec![None; texts.len()];
        for item in decoded.data {
            let embedding = Embedding::new(item.embedding)
                .ok_or_else(|| failed("embeddings", "a vector had the wrong width or values"))?;
            let slot = result
                .get_mut(item.index)
                .ok_or_else(|| failed("embeddings", "a vector's index is out of range"))?;
            if slot.replace(embedding).is_some() {
                return Err(failed("embeddings", "two vectors share an index"));
            }
        }
        let vectors = result
            .into_iter()
            .map(|v| v.ok_or_else(|| failed("embeddings", "a vector is missing")))
            .collect::<Result<Vec<_>, Error>>()?;
        tracing::debug!(
            event = "assistant.embedded",
            texts = texts.len(),
            duration_ms = millis(started.elapsed()),
            "embedded"
        );
        Ok(vectors)
    }

    async fn answer(
        &self,
        system: &str,
        history: &[Message],
        progress: watch::Sender<String>,
    ) -> Result<Answer, Error> {
        let request = self.chat(system, history)?;
        let started = std::time::Instant::now();
        let mut response = request
            .send()
            .await
            .map_err(|e| transport_failed("answer", &e))?;
        if !response.status().is_success() {
            return Err(refused("answer", response.status()));
        }
        if !response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            // A media type's name is case-insensitive; parameters may follow.
            .is_some_and(|v| {
                v.split(';')
                    .next()
                    .is_some_and(|name| name.trim().eq_ignore_ascii_case("text/event-stream"))
            })
        {
            return Err(failed("answer", "the reply was not a stream"));
        }
        tracing::debug!(
            event = "assistant.answer_started",
            duration_ms = millis(started.elapsed()),
            "the model started answering"
        );
        let mut reader = Events::default();
        let mut text = String::new();
        let mut bytes = 0usize;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| transport_failed("answer", &e))?
        {
            let take = chunk.len().min(MAX_STREAM_BYTES - bytes);
            bytes += take;
            for &byte in &chunk[..take] {
                let Some(data) = reader.feed(byte)? else {
                    continue;
                };
                if data.is_empty() {
                    continue;
                }
                if data == "[DONE]" {
                    return Err(failed("answer", "the stream ended without a finish reason"));
                }
                let event: Value = serde_json::from_str(&data)
                    .map_err(|_| failed("answer", "a stream event was not JSON"))?;
                let (delta, finish) = delta(self.config.protocol, &event)?;
                if let Some(delta) = delta {
                    if delta.contains('\0') {
                        return Err(failed("answer", "the answer contained a null character"));
                    }
                    if text.len() + delta.len() > MAX_ANSWER_BYTES {
                        return Err(failed("answer", "the answer ran past its size limit"));
                    }
                    text.push_str(delta);
                    // In place: the turn samples this, and a copy per delta grows with the answer.
                    progress.send_modify(|shown| shown.push_str(delta));
                }
                if let Some(limited) = finish {
                    if text.trim().is_empty() {
                        return Err(failed("answer", "the answer was empty"));
                    }
                    tracing::debug!(
                        event = "assistant.answered",
                        limited,
                        bytes,
                        answer_bytes = text.len(),
                        duration_ms = millis(started.elapsed()),
                        "the model finished answering"
                    );
                    return Ok(Answer { text, limited });
                }
            }
            if take < chunk.len() {
                return Err(failed("answer", "the stream ran past its size limit"));
            }
        }
        Err(failed("answer", "the stream closed before it finished"))
    }
}

fn delta(protocol: Protocol, event: &Value) -> Result<(Option<&str>, Option<bool>), Error> {
    // Some compatible servers send `"error": null` with every event.
    if event.get("error").is_some_and(|error| !error.is_null())
        || event.get("type").and_then(Value::as_str) == Some("error")
    {
        return Err(failed("answer", "the stream reported an error"));
    }
    let (text, reason) = match protocol {
        Protocol::OpenAi => {
            let choice = &event["choices"][0];
            (
                choice["delta"]["content"].as_str(),
                choice["finish_reason"].as_str(),
            )
        }
        Protocol::Anthropic => {
            let kind = event["type"].as_str().unwrap_or_default();
            let text = event["delta"]["text"].as_str().filter(|_| {
                kind == "content_block_delta" && event["delta"]["type"] == "text_delta"
            });
            (
                text,
                event["delta"]["stop_reason"]
                    .as_str()
                    .filter(|_| kind == "message_delta"),
            )
        }
    };
    let finish = match reason {
        None => None,
        Some("stop" | "end_turn" | "stop_sequence") => Some(false),
        Some("length" | "max_tokens") => Some(true),
        Some(_) => {
            return Err(failed(
                "answer",
                "the stream finished for a reason not understood",
            ));
        }
    };
    Ok((text, finish))
}

// Native reasoning models reject the compatible protocol's older field.
fn token_limit_field(url: &reqwest::Url) -> &'static str {
    if url.host_str() == Some(OPENAI_HOST) {
        "max_completion_tokens"
    } else {
        "max_tokens"
    }
}

async fn bounded(response: Response, max: usize) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    let reason = match telmoni_http::read_bounded(response, max, &mut bytes).await {
        Ok(()) => return Ok(bytes),
        Err(BodyError::TooLarge) => "the reply ran past its size limit",
        Err(BodyError::Interrupted { timeout: true }) => "timed out",
        Err(BodyError::Interrupted { timeout: false }) => "the request failed",
    };
    Err(failed("embeddings", reason))
}

#[derive(Default)]
struct Events {
    buffer: Vec<u8>,
    data: String,
    size: usize,
    after_cr: bool,
    seen_line: bool,
}

impl Events {
    /// Counts all fields, including ignored ones. A blank line ends the event.
    fn feed(&mut self, byte: u8) -> Result<Option<String>, Error> {
        let paired_lf = self.after_cr && byte == b'\n';
        self.after_cr = byte == b'\r';
        if paired_lf && self.size == 0 {
            return Ok(None);
        }
        if !paired_lf && matches!(byte, b'\r' | b'\n') && self.buffer.is_empty() {
            self.seen_line = true;
            self.size = 0;
            return Ok(self.data.pop().map(|_| std::mem::take(&mut self.data)));
        }
        self.size += 1;
        if self.size > MAX_EVENT_BYTES {
            return Err(failed("answer", "a stream event ran past its size limit"));
        }
        if paired_lf {
            return Ok(None);
        }
        if matches!(byte, b'\r' | b'\n') {
            let mut line = std::str::from_utf8(&self.buffer)
                .map_err(|_| failed("answer", "a stream event was not UTF-8"))?;
            if !self.seen_line {
                line = line.strip_prefix('\u{feff}').unwrap_or(line);
                self.seen_line = true;
            }
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            if field == "data" {
                self.data.push_str(value.strip_prefix(' ').unwrap_or(value));
                self.data.push('\n');
            }
            self.buffer.clear();
        } else {
            self.buffer.push(byte);
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::embedding;
    use telmoni_http_fake::{Fake, Reply};
    use telmoni_log::test_support::{passed, rerun};

    #[test]
    fn the_vendor_host_alone_takes_the_newer_token_field() {
        assert_eq!(
            token_limit_field(&reqwest::Url::parse("https://api.openai.com/v1").unwrap()),
            "max_completion_tokens"
        );
        assert_eq!(
            token_limit_field(&reqwest::Url::parse("http://localhost:11434/v1").unwrap()),
            "max_tokens"
        );
    }

    async fn endpoint_reply(status: &str, content_type: &str, body: &str) -> (reqwest::Url, Fake) {
        let status = status.split_once(' ').unwrap().0.parse().unwrap();
        let reply = Reply::raw(status, body).header("content-type", content_type);
        let fake = Fake::start(move |_| reply.clone()).await;
        (reqwest::Url::parse(&fake.base).unwrap(), fake)
    }

    fn client(url: reqwest::Url, protocol: Protocol) -> HttpModel {
        let config = Config::from_settings(|key| {
            Ok(match key {
                "AGENT_MODEL_PROVIDER" => Some(match protocol {
                    Protocol::OpenAi => "openai".into(),
                    Protocol::Anthropic => "anthropic".into(),
                }),
                "AGENT_MODEL_URL" | "EMBEDDINGS_URL" => Some(url.to_string()),
                "AGENT_MODEL" | "EMBEDDINGS_MODEL" => Some("test-model".into()),
                "AGENT_MODEL_API_KEY" | "EMBEDDINGS_API_KEY" => Some("test-key".into()),
                "AGENT_MAX_TOKENS" => Some("123".into()),
                _ => None,
            })
        })
        .unwrap()
        .unwrap();
        HttpModel::new(config).unwrap()
    }

    #[tokio::test]
    async fn compatible_streams_send_caps_and_require_a_real_finish() {
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\ndata:\n\n\
            data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n\
            data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\n";
        let (url, request) = endpoint_reply("200 OK", "text/event-stream", body).await;
        let (progress, shown) = watch::channel(String::new());
        assert_eq!(
            client(url, Protocol::OpenAi)
                .answer("System", &[], progress)
                .await
                .unwrap()
                .text,
            "Hello"
        );
        assert_eq!(*shown.borrow(), "Hello", "every delta reaches the turn");
        let request = request.only();
        assert_eq!(
            (request.method.as_str(), request.route()),
            ("POST", "/chat/completions")
        );
        assert_eq!(request.json()["max_tokens"], 123);
        assert_eq!(request.header("authorization"), Some("Bearer test-key"));
        assert!(request.json().get("reasoning_effort").is_none());
        let (url, request) = endpoint_reply(
            "200 OK",
            "text/event-stream",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Partial\"}}]}\n\n",
        )
        .await;
        let (progress, _) = watch::channel(String::new());
        assert!(
            client(url, Protocol::OpenAi)
                .answer("System", &[], progress)
                .await
                .is_err()
        );
        request.only();
    }

    /// A stream is known by its media type's name, in any case, before any parameter.
    #[tokio::test]
    async fn a_stream_is_known_by_its_media_type_in_any_case() {
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"},\
            \"finish_reason\":\"stop\"}]}\n\n";
        for (content_type, streams) in [
            ("Text/Event-Stream; charset=utf-8", true),
            ("text/event-streamed", false),
        ] {
            let (url, request) = endpoint_reply("200 OK", content_type, body).await;
            let (progress, _) = watch::channel(String::new());
            let answered = client(url, Protocol::OpenAi)
                .answer("System", &[], progress)
                .await;
            assert_eq!(answered.is_ok(), streams, "{content_type}");
            request.only();
        }
    }

    /// A model on this machine is reached past any proxy the environment names.
    #[test]
    fn a_local_model_goes_past_the_environments_proxy() {
        const CHILD: &str = "TELMONI_AGENT_PROXY_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"},\
                    \"finish_reason\":\"stop\"}]}\n\n";
                let (url, request) = endpoint_reply("200 OK", "text/event-stream", body).await;
                let (progress, _) = watch::channel(String::new());
                let answered = client(url, Protocol::OpenAi)
                    .answer("System", &[], progress)
                    .await;
                assert!(answered.is_ok());
                request.only();
            });
            return;
        }
        // Nothing listens on the discard port: a proxied request would fail.
        let dead = "http://127.0.0.1:9";
        passed(
            rerun("model::tests::a_local_model_goes_past_the_environments_proxy")
                .env(CHILD, "1")
                .envs([
                    ("HTTP_PROXY", dead),
                    ("http_proxy", dead),
                    ("ALL_PROXY", dead),
                ])
                .env_remove("NO_PROXY")
                .env_remove("no_proxy"),
        );
    }

    #[tokio::test]
    async fn configured_effort_and_embedding_dimensions_reach_the_wire() {
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Answer\"},\
            \"finish_reason\":\"stop\"}]}\n\n";
        let (url, request) = endpoint_reply("200 OK", "text/event-stream", body).await;
        let mut model = client(url, Protocol::OpenAi);
        model.config.reasoning_effort = Some(crate::config::ReasoningEffort::Minimal);
        let (progress, _) = watch::channel(String::new());
        model.answer("System", &[], progress).await.unwrap();
        let body = request.only().json();
        assert_eq!(body["reasoning_effort"], "minimal");
        assert_eq!(body["max_tokens"], 123);

        let body = json!({"data":[{"index":0,"embedding":vec![1.0;DIMENSIONS]}]}).to_string();
        let (url, request) = endpoint_reply("200 OK", "application/json", &body).await;
        let mut model = client(url, Protocol::OpenAi);
        model.config.request_dimensions = true;
        assert_eq!(
            model.embed(&["Question".into()]).await.unwrap(),
            [embedding(1.0)]
        );
        let request = request.only();
        assert_eq!(request.header("authorization"), Some("Bearer test-key"));
        assert_eq!(
            (request.method.as_str(), request.route()),
            ("POST", "/embeddings")
        );
        let body = request.json();
        assert_eq!(body["dimensions"], 768);
    }

    #[tokio::test]
    async fn a_left_out_zero_index_is_the_first_vector_but_only_once() {
        let texts = ["First".to_owned(), "Second".to_owned()];
        let body = json!({"data":[
            {"embedding":vec![1.0;DIMENSIONS]},
            {"index":1,"embedding":vec![2.0;DIMENSIONS]},
        ]})
        .to_string();
        let (url, request) = endpoint_reply("200 OK", "application/json", &body).await;
        assert_eq!(
            client(url, Protocol::OpenAi).embed(&texts).await.unwrap(),
            [embedding(1.0), embedding(2.0)]
        );
        request.only();
        let body = json!({"data":[
            {"embedding":vec![1.0;DIMENSIONS]},
            {"embedding":vec![2.0;DIMENSIONS]},
        ]})
        .to_string();
        let (url, request) = endpoint_reply("200 OK", "application/json", &body).await;
        assert!(client(url, Protocol::OpenAi).embed(&texts).await.is_err());
        request.only();
    }

    #[tokio::test]
    async fn alternate_protocol_streams_text_without_revealing_thinking() {
        let body = "data: {\"type\":\"content_block_delta\",\
            \"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"private\"}}\n\n\
            data: {\"type\":\"content_block_delta\",\
            \"delta\":{\"type\":\"text_delta\",\"text\":\"Answer\"}}\n\n\
            data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n";
        let (url, request) = endpoint_reply("200 OK", "text/event-stream", body).await;
        let (progress, _) = watch::channel(String::new());
        assert_eq!(
            client(url, Protocol::Anthropic)
                .answer("System", &[], progress)
                .await
                .unwrap()
                .text,
            "Answer"
        );
        let request = request.only();
        assert_eq!(
            (request.method.as_str(), request.route()),
            ("POST", "/v1/messages")
        );
        assert_eq!(request.header("anthropic-version"), Some("2023-06-01"));
        assert_eq!(request.header("x-api-key"), Some("test-key"));
    }

    /// Debug output of either protocol's request never shows its key.
    #[test]
    fn keys_are_sensitive_headers() {
        let url = reqwest::Url::parse("http://localhost:11434/v1").unwrap();
        for protocol in [Protocol::OpenAi, Protocol::Anthropic] {
            let request = client(url.clone(), protocol)
                .chat("System", &[])
                .unwrap()
                .build()
                .unwrap();
            let shown = format!("{:?}", request.headers());
            assert!(!shown.contains("test-key"), "{shown}");
            assert!(shown.contains("Sensitive"), "{shown}");
        }
    }

    #[tokio::test]
    async fn provider_error_bodies_never_reach_public_errors() {
        let (url, request) = endpoint_reply(
            "401 Unauthorized",
            "application/json",
            "{\"error\":\"secret@example.com bearer-secret\"}",
        )
        .await;
        let (progress, _) = watch::channel(String::new());
        let error = client(url, Protocol::OpenAi)
            .answer("System", &[], progress)
            .await
            .err()
            .unwrap()
            .to_string();
        assert!(!error.contains("secret"));
        request.only();
    }

    /// Both wire formats keep a valid prefix and expose only a generic failure.
    #[tokio::test]
    async fn null_errors_stream_but_provider_failures_remain_private() {
        let capture = telmoni_log::test_support::Capture::start();
        let marker = "private-provider-detail";
        for protocol in [Protocol::OpenAi, Protocol::Anthropic] {
            let text = |value: &str| match protocol {
                Protocol::OpenAi => json!({"error":null,"choices":[{"delta":{"content":value}}]}),
                Protocol::Anthropic => {
                    json!({"error":null,"type":"content_block_delta","delta":{"type":"text_delta","text":value}})
                }
            };
            let done = match protocol {
                Protocol::OpenAi => json!({"error":null,"choices":[{"finish_reason":"stop"}]}),
                Protocol::Anthropic => {
                    json!({"error":null,"type":"message_delta","delta":{"stop_reason":"end_turn"}})
                }
            };
            for (last, succeeds) in [
                (done, true),
                (json!({"error":{"message":marker}}), false),
                (json!({"type":"error","error":null,"message":marker}), false),
                (text("private-provider-detail\0"), false),
            ] {
                let body = format!("data: {}\n\ndata: {last}\n\n", text("Prefix"));
                let (url, fake) = endpoint_reply("200 OK", "text/event-stream", &body).await;
                let (progress, shown) = watch::channel(String::new());
                let answer = client(url, protocol).answer("System", &[], progress).await;
                if succeeds {
                    assert_eq!(answer.unwrap().text, "Prefix");
                } else {
                    assert_eq!(answer.err().unwrap(), unavailable());
                }
                assert_eq!(*shown.borrow(), "Prefix");
                fake.only();
            }
        }
        let logs = capture.text();
        assert!(logs.contains("the stream reported an error"));
        assert!(!logs.contains(marker));
    }

    /// Stream, answer and embedding limits are enforced by the provider client.
    #[tokio::test]
    async fn provider_responses_stay_within_their_byte_limits() {
        let answer = |len| {
            format!(
                "data: {}\n\n",
                json!({
                    "choices":[{"delta":{"content":"x".repeat(len)},"finish_reason":"stop"}]
                })
            )
        };
        let short = answer(1);
        let padding = ":\n\n".repeat((MAX_STREAM_BYTES - short.len()) / 3 + 1);
        for (body, accepted) in [
            (answer(MAX_ANSWER_BYTES), true),
            (answer(MAX_ANSWER_BYTES + 1), false),
            (padding + &short, false),
        ] {
            let (url, fake) = endpoint_reply("200 OK", "text/event-stream", &body).await;
            let (progress, _) = watch::channel(String::new());
            assert_eq!(
                client(url, Protocol::OpenAi)
                    .answer("System", &[], progress)
                    .await
                    .is_ok(),
                accepted
            );
            fake.only();
        }
        let (url, fake) = endpoint_reply(
            "200 OK",
            "application/json",
            &" ".repeat(MAX_EMBEDDING_BYTES + 1),
        )
        .await;
        let capture = telmoni_log::test_support::Capture::start();
        let http = client(url, Protocol::OpenAi);
        assert_eq!(http.embed(&[]).await.unwrap_err(), unavailable());
        assert_eq!(
            http.embed(&vec!["test".into(); EMBED_BATCH + 1])
                .await
                .unwrap_err(),
            unavailable()
        );
        assert_eq!(
            http.embed(&["test".into()]).await.unwrap_err(),
            unavailable()
        );
        assert!(capture.text().contains("the reply ran past its size limit"));
        fake.only();
        let (url, fake) = endpoint_reply(
            "200 OK",
            "application/json",
            r#"{"data":[{"embedding":[1]}]}"#,
        )
        .await;
        let http = client(url, Protocol::OpenAi);
        assert_eq!(
            http.embed(&["test".into()]).await.unwrap_err(),
            unavailable()
        );
        assert!(
            capture
                .text()
                .contains("a vector had the wrong width or values")
        );
        fake.only();
    }

    #[test]
    fn framing_survives_utf8_and_crlf_split_across_reads() {
        for newline in ["\r\n", "\n", "\r"] {
            let mut reader = Events::default();
            let wire = ["\u{feff}: keepalive", "data: héllo", "data: world", "", ""].join(newline);
            let events: Vec<_> = wire
                .bytes()
                .filter_map(|byte| reader.feed(byte).unwrap())
                .collect();
            assert_eq!(events, ["héllo\nworld"]);
        }
        let mut reader = Events::default();
        let events: Vec<_> = "\u{feff}data: first\n\n"
            .bytes()
            .filter_map(|byte| reader.feed(byte).unwrap())
            .collect();
        assert_eq!(events, ["first"]);
    }

    #[test]
    fn an_unterminated_event_cannot_grow_without_bound() {
        for field in ["x", ": ignored\n"] {
            let mut reader = Events::default();
            for byte in field.bytes().cycle().take(MAX_EVENT_BYTES) {
                assert_eq!(reader.feed(byte).unwrap(), None);
            }
            assert!(reader.feed(b'x').is_err());
        }
    }

    #[test]
    fn wrong_width_nonfinite_and_zero_embeddings_are_rejected() {
        assert!(Embedding::new(vec![1.0]).is_none());
        assert!(Embedding::new(vec![0.0; DIMENSIONS]).is_none());
        assert!(Embedding::new(vec![f32::NAN; DIMENSIONS]).is_none());
        let mut values = vec![0.0; DIMENSIONS];
        values[0] = 0.5;
        let literal = Embedding::new(values).unwrap().literal();
        assert!(literal.starts_with("[0.5,0,0,") && literal.ends_with(",0]"));
    }

    #[test]
    fn refusals_and_unrequested_tools_do_not_become_success() {
        assert!(
            delta(
                Protocol::OpenAi,
                &json!({"choices":[{"finish_reason":"tool_calls"}]})
            )
            .is_err()
        );
        assert!(
            delta(
                Protocol::Anthropic,
                &json!({"type":"error","error":{"message":"secret"}})
            )
            .is_err()
        );
        assert_eq!(
            delta(
                Protocol::OpenAi,
                &json!({"choices":[{"finish_reason":"length"}]})
            )
            .unwrap()
            .1,
            Some(true)
        );
        assert!(
            delta(
                Protocol::OpenAi,
                &json!({"error":{"message":"secret"},"choices":[]})
            )
            .is_err()
        );
        assert_eq!(
            delta(
                Protocol::OpenAi,
                &json!({"error":null,"choices":[{"delta":{"content":"Hi"}}]})
            )
            .unwrap(),
            (Some("Hi"), None),
            "a null error is no error"
        );
    }
}
