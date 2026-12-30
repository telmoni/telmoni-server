//! `/mcp/{workspace}`: a workspace over MCP's streamable HTTP, for a client a
//! member connected (`/oauth`). The bearer must be an access token issued for
//! this workspace, and its person still a member when the call is made;
//! neither a browser's cookie nor a CLI's token counts here. Without one, the
//! answer names where to find how to get one (RFC 9728). A tool call the
//! deployment refuses gets a 429 saying why, as the call's JSON-RPC error.

use rmcp::model::JsonObject;
use telmoni_auth::CallRefusal;
use telmoni_types::{Error, WorkspaceId};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        Body, HeaderValue, StatusCode, header, path_param,
        request::{Bytes, parts, uri},
        response::Response,
        route,
    },
};
use tower_service::Service;

use crate::{SCOPE, links, tools::Endpoint};
use telmoni_api::{
    request::{auth, bearer},
    response::{machine_headers, machine_json},
};

// The workspace the endpoint serves, by its id as printed.
path_param!(pub workspace: WorkspaceId);

/// Hands the call to the MCP server as the grant's person, once the token,
/// the workspace it was issued for and the membership all hold.
#[route(POST "/mcp/{workspace}")]
pub async fn serve(cx: &Cx, body: Bytes) -> Result<Response> {
    // An escaped id could name the same workspace another way.
    let Some(workspace) = workspace(cx)
        .ok()
        .copied()
        .filter(|_| !uri(cx).path().contains('%'))
    else {
        return refuse(cx, StatusCode::NOT_FOUND, "not_found", None);
    };
    let Some(token) = bearer(cx) else {
        return unauthorized(cx, workspace, None);
    };
    let caller = match auth(cx).mcp_caller(token).await {
        Ok(Some(caller)) if caller.workspace == workspace => caller,
        Ok(_) => return unauthorized(cx, workspace, Some("invalid_token")),
        Err(_) => return refuse(cx, StatusCode::INTERNAL_SERVER_ERROR, "server_error", None),
    };
    // Membership, through row-level security, on every call.
    match auth(cx).workspace(caller.person, workspace).await {
        Ok(_) => {}
        Err(Error::NotFound) => return unauthorized(cx, workspace, Some("invalid_token")),
        Err(_) => return refuse(cx, StatusCode::INTERNAL_SERVER_ERROR, "server_error", None),
    }
    if let Some(call) = tool_call(&body) {
        match auth(cx).mcp_call_restriction(&caller).await {
            Ok(None) => {}
            Ok(Some(refusal)) => return too_many(cx, call, &refusal),
            Err(_) => return refuse(cx, StatusCode::INTERNAL_SERVER_ERROR, "server_error", None),
        }
    }
    let mut request = http_request(cx, Body::from(body));
    request.extensions_mut().insert((auth(cx).clone(), caller));
    let Endpoint(service) = context::<Endpoint>(cx);
    let Ok(response) = service.clone().call(request).await;
    let mut response = response.map(Body::new);
    machine_headers(&mut response);
    Ok(response)
}

/// The request as the router received it, for the MCP server to read whole.
fn http_request(cx: &Cx, body: Body) -> topcoat::router::request::Request {
    topcoat::router::request::Request::from_parts(parts(cx).clone(), body)
}

/// The message, if it is a `tools/call` request; `None` for any other, which
/// rmcp answers or refuses itself.
fn tool_call(body: &[u8]) -> Option<JsonObject> {
    let message: JsonObject = std::str::from_utf8(body).ok()?.parse().ok()?;
    (message.get("method").and_then(|method| method.as_str()) == Some("tools/call"))
        .then_some(message)
}

/// A refused tool call: the deployment's reason as the request's JSON-RPC
/// error, and when to try again.
fn too_many(cx: &Cx, mut call: JsonObject, refusal: &CallRefusal) -> Result<Response> {
    let mut error = JsonObject::new();
    error.insert("code".into(), (-32000).into());
    error.insert("message".into(), refusal.reason.clone().into());
    let mut answer = JsonObject::new();
    answer.insert("jsonrpc".into(), "2.0".into());
    answer.insert("id".into(), call.remove("id").unwrap_or_default());
    answer.insert("error".into(), error.into());
    let mut response = machine_json(cx, StatusCode::TOO_MANY_REQUESTS, answer)?;
    response.headers_mut().insert(
        header::RETRY_AFTER,
        HeaderValue::from(refusal.retry_after.as_secs().max(1)),
    );
    Ok(response)
}

#[derive(serde::Serialize)]
struct Refusal<'a> {
    error: &'a str,
}

/// An OAuth error as JSON, the bearer's challenge with it when given.
fn refuse(cx: &Cx, status: StatusCode, error: &str, challenge: Option<String>) -> Result<Response> {
    let mut response = machine_json(cx, status, Refusal { error })?;
    if let Some(challenge) = challenge.and_then(|value| HeaderValue::from_str(&value).ok()) {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, challenge);
    }
    Ok(response)
}

/// A 401 that tells a client where to learn how to sign in (RFC 9728 §5.1),
/// and why the token it sent, if any, was refused (RFC 6750 §3).
fn unauthorized(cx: &Cx, workspace: WorkspaceId, error: Option<&str>) -> Result<Response> {
    let mut challenge = format!(
        "Bearer resource_metadata=\"{}\", scope=\"{SCOPE}\"",
        links::protected_resource_absolute(cx, workspace)
    );
    if let Some(error) = error {
        challenge.push_str(&format!(", error=\"{error}\""));
    }
    refuse(
        cx,
        StatusCode::UNAUTHORIZED,
        error.unwrap_or("unauthorized"),
        Some(challenge),
    )
}
