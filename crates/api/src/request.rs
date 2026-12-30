//! Shared HTTP request helpers and `/v1` authentication and parsing.
use serde::de::DeserializeOwned;
use telmoni_auth::{Auth, service::CliSession, session::SignInStep};
use telmoni_types::{Error, WorkspaceId, prefix};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        Body, HeaderMap, HeaderName, HeaderValue, content::Json, error::bad_request, header,
        path_param, query_params, request, to_bytes,
    },
};

/// The proxies in front: how many `X-Forwarded-For` entries to believe, and
/// the headers they put a place name in (`LOCATION_HEADERS`).
#[derive(Clone, Default)]
pub struct Proxies {
    pub hops: u8,
    pub location_headers: Vec<HeaderName>,
}

/// Where a session begins, from the headers a trusted proxy sets; none when
/// no proxy is trusted, since then anyone could send them.
#[derive(Clone, Default)]
pub(crate) struct Locations(Vec<HeaderName>);

impl Locations {
    pub(crate) fn trusted(proxies: Proxies) -> Self {
        Self(if proxies.hops == 0 {
            Vec::new()
        } else {
            proxies.location_headers
        })
    }

    /// The headers' nonblank place names, in order, joined. One sent
    /// twice is none: which copy the proxy set is not ours to guess.
    fn place(&self, headers: &HeaderMap) -> Option<String> {
        let parts: Vec<_> = self
            .0
            .iter()
            .filter_map(|name| single_header(headers, name))
            .filter_map(|value| std::str::from_utf8(value.as_bytes()).ok())
            .filter_map(telmoni_auth::session::location)
            .collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

/// The auth service, put on the router at startup.
pub fn auth(cx: &Cx) -> &Auth {
    context::<Auth>(cx)
}

/// Where this request comes from, as a trusted proxy names the place; none
/// when no proxy is trusted.
pub fn location(cx: &Cx) -> Option<String> {
    context::<Locations>(cx).place(request::headers(cx))
}

/// A header's one value; none when it is missing or sent more than once,
/// since which copy counts is not ours to guess.
pub fn single_header(headers: &HeaderMap, name: impl header::AsHeaderName) -> Option<&HeaderValue> {
    let mut values = headers.get_all(name).iter();
    values.next().filter(|_| values.next().is_none())
}

/// The one bearer credential the request carries; none when it carries
/// another scheme, or more than one `Authorization` header.
pub fn bearer(cx: &Cx) -> Option<&str> {
    single_header(request::headers(cx), header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer"))
        .map(|(_, secret)| secret)
}

/// A machine's JSON object, within its lane's body limit.
pub async fn json_object<T: DeserializeOwned>(body: Body, limit: usize) -> Result<T> {
    let bytes = to_bytes(body, limit).await?;
    // Serde also accepts a struct's fields as a positional JSON array.
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(bad_request("Expected a JSON object.").into());
    }
    Json::<T>::from_bytes(&bytes).map(|Json(value)| value)
}

/// The name the client gives itself, if it sent one as text.
pub fn user_agent(cx: &Cx) -> Option<&str> {
    request::headers(cx)
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
}

pub async fn retry_after(cx: &Cx, step: SignInStep) -> std::result::Result<Option<u64>, Error> {
    auth(cx)
        .sign_in_retry_after(step, request::client_ip(cx))
        .await
}

path_param!(workspace: WorkspaceId);

// Reject alternate encodings of the same resource address.
pub(crate) fn workspace_id(cx: &Cx) -> std::result::Result<WorkspaceId, Error> {
    if request::uri(cx).path().contains('%') {
        return Err(Error::NotFound);
    }
    workspace(cx).copied().map_err(|_| Error::NotFound)
}

pub(crate) async fn require_session(cx: &Cx) -> std::result::Result<CliSession, Error> {
    let session = match bearer(cx) {
        Some(secret) => auth(cx).cli_session(secret).await?,
        None => None,
    };
    session.ok_or(Error::Unauthenticated)
}

// Authenticate before revealing whether the workspace ID is valid.
pub(crate) async fn workspace_session(
    cx: &Cx,
) -> std::result::Result<(CliSession, WorkspaceId), Error> {
    let session = require_session(cx).await?;
    Ok((session, workspace_id(cx)?))
}

/// The one workspace API key the request carries, before the address is read.
pub(crate) fn workspace_key(cx: &Cx) -> std::result::Result<&str, Error> {
    bearer(cx)
        .filter(|secret| secret.starts_with(prefix::WORKSPACE_KEY))
        .ok_or(Error::Unauthenticated)
}

#[query_params]
struct PageQuery {
    after: Option<String>,
}

pub(crate) fn page_after<T: std::str::FromStr>(cx: &Cx) -> std::result::Result<Option<T>, Error> {
    let invalid = || Error::Invalid("Pass the value returned as next.".into());
    query_params::<PageQuery>(cx)
        .map_err(|_| invalid())?
        .after
        .as_deref()
        .map(str::parse)
        .transpose()
        .map_err(|_| invalid())
}

// A parser error could quote submitted text. Return the limit and expected format.
pub(crate) async fn json_payload<T: DeserializeOwned>(body: Body) -> std::result::Result<T, Error> {
    const LIMIT_KIB: usize = 64;
    json_object(body, LIMIT_KIB * 1024).await.map_err(|_| {
        Error::Invalid(format!(
            "Expected a JSON object of at most {LIMIT_KIB} KiB, of the documented fields and no others."
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::{HeaderMap, HeaderName, Locations, Proxies};

    #[test]
    fn only_a_trusted_proxy_can_supply_a_location() {
        let names = vec![
            HeaderName::from_static("x-city"),
            HeaderName::from_static("x-country"),
        ];
        let mut headers = HeaderMap::new();
        headers.insert("x-city", " Lisbon ".parse().unwrap());
        headers.insert("x-country", "PT".parse().unwrap());
        let read = |hops, headers: &HeaderMap| {
            Locations::trusted(Proxies {
                hops,
                location_headers: names.clone(),
            })
            .place(headers)
        };
        assert_eq!(read(1, &headers).as_deref(), Some("Lisbon, PT"));
        assert_eq!(read(0, &headers), None, "anyone could send them");
        headers.append("x-city", "Porto".parse().unwrap());
        assert_eq!(
            read(1, &headers).as_deref(),
            Some("PT"),
            "a header sent twice is none"
        );
        headers.insert("x-city", "\u{200d}".parse().unwrap());
        assert_eq!(read(1, &headers).as_deref(), Some("PT"));
        headers.insert("x-country", "\u{3164}".parse().unwrap());
        assert_eq!(read(1, &headers), None);
    }
}
