//! `/webhooks/v1/…`: what other services post to this one. Each path is a
//! contract the sender keeps, so it carries its version; a breaking change
//! is a `v2` beside it. Any site may post here; a notice's signature is
//! checked before it is believed.
//!
//! - `billing`: notices from whoever takes the payments, when this build
//!   takes any.

use telmoni_types::Error;
use topcoat::{
    Result,
    context::Cx,
    router::{
        OriginPolicy, StatusCode,
        error::{bad_request, internal_server_error, not_found, unauthorized},
        request::headers,
        route,
    },
};

use crate::guard::{auth, single_header};

/// Notices are small (their lists come truncated), and any site may post
/// here: the cap bounds what billing reads before it checks a signature.
#[route(
    POST "./v1/billing",
    with(OriginPolicy::dangerous_disable()),
    with(topcoat::router::BodyLimit::max(262_144))
)]
async fn billing(cx: &Cx, body: String) -> Result<StatusCode> {
    // A header sent twice is left out, as on every other lane: which copy
    // counts is not ours to guess.
    let sent = headers(cx);
    let headers: Vec<(String, String)> = sent
        .keys()
        .filter_map(|name| {
            let value = single_header(sent, name)?.to_str().ok()?;
            Some((name.as_str().to_owned(), value.to_owned()))
        })
        .collect();
    match auth(cx).billing_notice(&headers, &body).await {
        Ok(()) => Ok(StatusCode::OK),
        Err(Error::NotFound) => Err(not_found().into()),
        Err(Error::Unauthenticated) => Err(unauthorized().into()),
        Err(Error::Internal) => Err(internal_server_error(Error::Internal).into()),
        Err(refusal) => Err(bad_request(refusal.to_string()).into()),
    }
}
