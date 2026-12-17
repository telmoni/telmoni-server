//! `/mcp/{workspace}`: a workspace over MCP's streamable HTTP, for a client a
//! member connected (`/oauth`). The bearer must be an access token issued for
//! this workspace, and its person still a member when the call is made;
//! neither a browser's cookie nor a CLI's token counts here. Without one, the
//! answer names where to find how to get one (RFC 9728).

use telmoni_types::{Error, WorkspaceId};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        Body, HeaderValue, StatusCode,
        content::Json,
        header, path_param,
        request::{parts, uri},
        response::{IntoResponse, Response},
        route,
    },
};
use tower_service::Service;

use crate::{
    guard::{auth, bearer, machine_headers},
    links,
    mcp::Endpoint,
};

// The workspace the endpoint serves, by its id as printed.
path_param!(pub workspace: WorkspaceId);

/// MCP's one scope here: whatever the workspace offers its member's client.
pub const SCOPE: &str = "mcp";

/// Hands the call to the MCP server as the grant's person, once the token,
/// the workspace it was issued for and the membership all hold.
#[route(POST "./{workspace}")]
pub async fn serve(cx: &Cx, body: Body) -> Result<Response> {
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
    let mut request = http_request(cx, body);
    request.extensions_mut().insert(caller);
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

#[derive(serde::Serialize)]
struct Refusal<'a> {
    error: &'a str,
}

/// An OAuth error as JSON, the bearer's challenge with it when given.
fn refuse(cx: &Cx, status: StatusCode, error: &str, challenge: Option<String>) -> Result<Response> {
    let mut response = (status, Json(Refusal { error })).into_response(cx)?;
    machine_headers(&mut response);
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
