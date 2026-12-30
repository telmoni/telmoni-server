//! `/.well-known/…`: what an MCP client reads to learn how to sign in to a
//! workspace's endpoint. The endpoint's protected resource metadata (RFC
//! 9728) names this site as its authorization server, whose own metadata
//! (RFC 8414) lists the OAuth routes (`/oauth`). Both are the same for every
//! workspace id, so neither says whether one exists.

use serde::Serialize;
use telmoni_types::WorkspaceId;
use topcoat::{
    Result,
    context::{Cx, context},
    router::{StatusCode, error::not_found, path_param, response::Response, route},
};

use crate::links;
use crate::{ConsentLinks, SCOPE};
use telmoni_api::response::machine_json;

// The workspace whose endpoint is described.
path_param!(pub workspace: WorkspaceId);

#[derive(Serialize)]
struct ProtectedResource {
    resource: String,
    authorization_servers: [String; 1],
    scopes_supported: [&'static str; 1],
    bearer_methods_supported: [&'static str; 1],
    resource_name: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    resource_documentation: Option<String>,
}

/// A workspace's endpoint, as RFC 9728 describes a protected resource.
#[route(GET "/.well-known/oauth-protected-resource/mcp/{workspace}")]
pub async fn protected_resource(cx: &Cx) -> Result<Response> {
    let Ok(&workspace) = workspace(cx) else {
        return Err(not_found().into());
    };
    machine_json(
        cx,
        StatusCode::OK,
        ProtectedResource {
            resource: links::mcp_absolute(cx, workspace),
            authorization_servers: [(context::<ConsentLinks>(cx).issuer)(cx)],
            scopes_supported: [SCOPE],
            bearer_methods_supported: ["header"],
            resource_name: "Telmoni workspace",
            resource_documentation: (context::<ConsentLinks>(cx).documentation)(cx),
        },
    )
}

#[derive(Serialize)]
struct AuthorizationServer {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: String,
    scopes_supported: [&'static str; 1],
    response_types_supported: [&'static str; 1],
    grant_types_supported: [&'static str; 2],
    token_endpoint_auth_methods_supported: [&'static str; 1],
    code_challenge_methods_supported: [&'static str; 1],
    authorization_response_iss_parameter_supported: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_documentation: Option<String>,
}

/// This site as an OAuth authorization server (RFC 8414): public clients
/// only, each registering itself (RFC 7591) and proving its code with PKCE.
#[route(GET "/.well-known/oauth-authorization-server")]
pub async fn authorization_server(cx: &Cx) -> Result<Response> {
    machine_json(
        cx,
        StatusCode::OK,
        AuthorizationServer {
            issuer: (context::<ConsentLinks>(cx).issuer)(cx),
            authorization_endpoint: (context::<ConsentLinks>(cx).authorize)(cx),
            token_endpoint: links::oauth_token_absolute(cx),
            registration_endpoint: links::oauth_register_absolute(cx),
            scopes_supported: [SCOPE],
            response_types_supported: ["code"],
            grant_types_supported: ["authorization_code", "refresh_token"],
            token_endpoint_auth_methods_supported: ["none"],
            code_challenge_methods_supported: ["S256"],
            authorization_response_iss_parameter_supported: true,
            service_documentation: (context::<ConsentLinks>(cx).documentation)(cx),
        },
    )
}
