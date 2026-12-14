//! The client policy every outbound call shares: rustls with the web's
//! roots, HTTP/1.1, and no redirect followed; and a bounded read of a reply.
//! Each caller adds its own deadlines, and what its destination allows.

use hyper_rustls::ConfigBuilderExt as _;
use reqwest::{ClientBuilder, Response, Url, redirect::Policy};

/// A client that follows no redirect: every call carries a key, a code or a
/// secret, and a redirect would hand it to wherever the answer points.
pub fn client() -> ClientBuilder {
    let mut tls = rustls::ClientConfig::builder()
        .with_webpki_roots()
        .with_no_client_auth();
    tls.alpn_protocols.push(b"http/1.1".to_vec());
    ClientBuilder::new()
        .tls_backend_preconfigured(tls)
        .redirect(Policy::none())
}

/// [`client`] for calls to `url`. Plain HTTP is allowed only to this
/// machine, so it goes past any proxy the environment names, which would
/// carry the secret off it in the clear; any other destination takes HTTPS
/// alone.
pub fn client_for(url: &Url) -> ClientBuilder {
    if url.scheme() == "http" {
        client().no_proxy()
    } else {
        client().https_only(true)
    }
}

/// Why an endpoint's URL is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsafeEndpoint {
    /// Neither HTTPS nor, where allowed, plain HTTP to this machine.
    Scheme,
    /// No host, or credentials or a fragment in it.
    Parts,
}

/// Whether the server may call `url`: HTTPS, or plain HTTP to this machine
/// when `loopback` allows it, naming a host, with no credentials or
/// fragment. One rule for every endpoint a setting or provider names.
///
/// # Errors
/// What makes it unsafe to call.
pub fn check_endpoint(url: &Url, loopback: bool) -> Result<(), UnsafeEndpoint> {
    let local = loopback && url.host_str().is_some_and(telmoni_types::is_loopback_host);
    if !(url.scheme() == "https" || (url.scheme() == "http" && local)) {
        return Err(UnsafeEndpoint::Scheme);
    }
    if url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(UnsafeEndpoint::Parts);
    }
    Ok(())
}

/// Why a reply's body was not read whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyError {
    /// It ran past the caller's limit.
    TooLarge,
    /// The connection failed or timed out partway.
    Interrupted { timeout: bool },
}

/// Reads `response`'s body onto `body`, refused once it would hold more than
/// `max` bytes, counted as they arrive. A buffer with room for `max` is never
/// reallocated, so a secret read into it is never left behind in a copy.
pub async fn read_bounded(
    mut response: Response,
    max: usize,
    body: &mut Vec<u8>,
) -> Result<(), BodyError> {
    while let Some(chunk) = response.chunk().await.map_err(|e| BodyError::Interrupted {
        timeout: e.is_timeout(),
    })? {
        if chunk.len() > max.saturating_sub(body.len()) {
            return Err(BodyError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(())
}
