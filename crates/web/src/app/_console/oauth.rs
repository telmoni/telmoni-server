//! `/oauth`: how an MCP client signs in to a workspace's endpoint
//! (`/mcp/{workspace}`), as the MCP specification's authorization asks. A
//! client registers itself (RFC 7591), sends its person to the consent page
//! (`authorize`, signed in like every console page) with a PKCE challenge,
//! and trades the code it gets back for tokens (RFC 6749 §4.1, RFC 7636).
//! Registering and trading are machine routes: no cookie counts, and every
//! answer is JSON that is never cached. Every client is public, holding no
//! secret, and a grant reaches only the one workspace the person chose.

pub mod authorize;

use serde::{Deserialize, Serialize};
use telmoni_auth::service::{MCP_REDIRECT_URIS, McpTokens};
use telmoni_types::{Error, McpClientId};
use topcoat::{
    Result,
    context::Cx,
    router::{
        Body, HeaderValue, StatusCode,
        content::Json,
        header,
        response::{IntoResponse, Response},
        route, to_bytes,
    },
};

use super::super::mcp::SCOPE;
use crate::{
    guard::{auth, json_object, machine_headers},
    links,
};

/// The most a registration's body may hold.
const REGISTRATION_LIMIT: usize = 16 * 1024;
/// The most a token request's form may hold.
const TOKEN_LIMIT: usize = 8 * 1024;
/// What a public client authenticates with at the token endpoint: nothing.
const PUBLIC: &str = "none";

/// `body` as JSON with `status`, never cached.
fn answer(cx: &Cx, status: StatusCode, body: impl Serialize) -> Result<Response> {
    let mut response = (status, Json(body)).into_response(cx)?;
    machine_headers(&mut response);
    Ok(response)
}

#[derive(Serialize)]
struct Refusal<'a> {
    error: &'a str,
    error_description: &'a str,
}

/// An OAuth error: its code and what it means, in fixed words.
fn refuse(cx: &Cx, status: StatusCode, error: &str, error_description: &str) -> Result<Response> {
    answer(
        cx,
        status,
        Refusal {
            error,
            error_description,
        },
    )
}

/// Whether a client may send people back to `uri` (RFC 8252 §7): an HTTPS
/// address, HTTP on this machine only, or an app's own scheme. Never one
/// that runs or reads something in the browser, and never with a fragment
/// or credentials.
pub fn redirect_allowed(uri: &str) -> bool {
    let Ok(url) = url::Url::parse(uri) else {
        return false;
    };
    if url.fragment().is_some() || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.scheme() {
        "https" => url.host().is_some(),
        "http" => matches!(
            url.host(),
            Some(url::Host::Domain("localhost"))
                | Some(url::Host::Ipv4(std::net::Ipv4Addr::LOCALHOST))
                | Some(url::Host::Ipv6(std::net::Ipv6Addr::LOCALHOST))
        ),
        "javascript" | "data" | "vbscript" | "file" | "blob" | "about" | "ftp" | "ws" | "wss" => {
            false
        }
        // An app's private scheme: Telmoni cannot tell whose it is, so the
        // consent page names where the person will be sent.
        _ => true,
    }
}

#[derive(Deserialize)]
struct Registration {
    #[serde(default)]
    redirect_uris: Vec<String>,
    client_name: Option<String>,
    token_endpoint_auth_method: Option<String>,
    grant_types: Option<Vec<String>>,
    response_types: Option<Vec<String>>,
}

#[derive(Serialize)]
struct Registered {
    client_id: McpClientId,
    client_id_issued_at: u64,
    client_name: String,
    redirect_uris: Vec<String>,
    grant_types: [&'static str; 2],
    response_types: [&'static str; 1],
    token_endpoint_auth_method: &'static str,
}

/// Registers a public client (RFC 7591): one that proves each code with
/// PKCE, and sends people back only to the addresses it lists here.
#[route(POST "./register")]
pub async fn register(cx: &Cx, body: Body) -> Result<Response> {
    let Ok(asked) = json_object::<Registration>(body, REGISTRATION_LIMIT).await else {
        return refuse(
            cx,
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            "Expected a JSON object of client metadata.",
        );
    };
    if asked
        .token_endpoint_auth_method
        .as_deref()
        .is_some_and(|method| method != PUBLIC)
        || asked.grant_types.as_ref().is_some_and(|grants| {
            grants
                .iter()
                .any(|grant| !matches!(grant.as_str(), "authorization_code" | "refresh_token"))
        })
        || asked
            .response_types
            .as_ref()
            .is_some_and(|types| types.iter().any(|kind| kind != "code"))
    {
        return refuse(
            cx,
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            "Only public clients using the authorization code flow, with refresh tokens, register here.",
        );
    }
    if asked.redirect_uris.is_empty()
        || asked.redirect_uris.len() > MCP_REDIRECT_URIS
        || !asked.redirect_uris.iter().all(|uri| redirect_allowed(uri))
    {
        return refuse(
            cx,
            StatusCode::BAD_REQUEST,
            "invalid_redirect_uri",
            "Register one to five redirect URIs: HTTPS, HTTP on loopback, or an app's own scheme.",
        );
    }
    let (client, client_name) = match auth(cx)
        .register_mcp_client(asked.client_name.as_deref(), &asked.redirect_uris)
        .await
    {
        Ok(client) => client,
        Err(Error::Invalid(_)) => {
            return refuse(
                cx,
                StatusCode::BAD_REQUEST,
                "invalid_redirect_uri",
                "A redirect URI is too long.",
            );
        }
        Err(Error::Conflict(_)) => {
            return refuse(
                cx,
                StatusCode::SERVICE_UNAVAILABLE,
                "temporarily_unavailable",
                "Too many clients are registering. Try again tomorrow.",
            );
        }
        Err(_) => return server_error(cx),
    };
    let issued_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    answer(
        cx,
        StatusCode::CREATED,
        Registered {
            client_id: client,
            client_id_issued_at: issued_at,
            client_name,
            redirect_uris: asked.redirect_uris,
            grant_types: ["authorization_code", "refresh_token"],
            response_types: ["code"],
            token_endpoint_auth_method: PUBLIC,
        },
    )
}

fn server_error(cx: &Cx) -> Result<Response> {
    refuse(
        cx,
        StatusCode::INTERNAL_SERVER_ERROR,
        "server_error",
        "The request could not be completed.",
    )
}

/// A token request's form fields (RFC 6749 §4.1.3, §6), every one optional
/// so a missing one is refused in OAuth's words.
#[derive(Deserialize)]
struct TokenRequest {
    grant_type: Option<String>,
    code: Option<String>,
    redirect_uri: Option<String>,
    client_id: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
    resource: Option<String>,
}

#[derive(Serialize)]
struct Tokens {
    access_token: String,
    token_type: &'static str,
    expires_in: i64,
    refresh_token: String,
    scope: &'static str,
}

/// Trades a code, or a refresh token, for an access token to the one
/// workspace the person chose and a refresh token that replaces itself.
#[route(POST "./token")]
pub async fn token(cx: &Cx, body: Body) -> Result<Response> {
    let Ok(form) = to_bytes(body, TOKEN_LIMIT).await else {
        return invalid_request(cx);
    };
    let Ok(asked) = serde_urlencoded::from_bytes::<TokenRequest>(&form) else {
        return invalid_request(cx);
    };
    let Some(client) = asked
        .client_id
        .as_deref()
        .and_then(|id| id.parse::<McpClientId>().ok())
    else {
        return refuse(
            cx,
            StatusCode::UNAUTHORIZED,
            "invalid_client",
            "Name the client_id this site registered.",
        );
    };
    // A client names the workspace's endpoint it wants (RFC 8707).
    let target = match asked.resource.as_deref() {
        Some(resource) => match links::mcp_workspace(cx, resource) {
            Some(workspace) => Some(workspace),
            None => {
                return refuse(
                    cx,
                    StatusCode::BAD_REQUEST,
                    "invalid_target",
                    "The resource is not a workspace's MCP endpoint here.",
                );
            }
        },
        None => None,
    };
    let issued = match asked.grant_type.as_deref() {
        Some("authorization_code") => {
            let (Some(code), Some(redirect_uri), Some(verifier)) = (
                asked.code.as_deref(),
                asked.redirect_uri.as_deref(),
                asked.code_verifier.as_deref(),
            ) else {
                return invalid_request(cx);
            };
            auth(cx)
                .redeem_mcp_code(code, client, redirect_uri, verifier, target)
                .await
        }
        Some("refresh_token") => {
            let Some(refresh) = asked.refresh_token.as_deref() else {
                return invalid_request(cx);
            };
            auth(cx).refresh_mcp_grant(refresh, client, target).await
        }
        Some(_) => {
            return refuse(
                cx,
                StatusCode::BAD_REQUEST,
                "unsupported_grant_type",
                "Use authorization_code or refresh_token.",
            );
        }
        None => return invalid_request(cx),
    };
    match issued {
        Ok(Some(tokens)) => issue(cx, tokens),
        Ok(None) => refuse(
            cx,
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "The code or refresh token is spent, expired or revoked, or was issued for something else.",
        ),
        Err(_) => server_error(cx),
    }
}

fn invalid_request(cx: &Cx) -> Result<Response> {
    refuse(
        cx,
        StatusCode::BAD_REQUEST,
        "invalid_request",
        "Send a form with grant_type, client_id and that grant's fields.",
    )
}

fn issue(cx: &Cx, tokens: McpTokens) -> Result<Response> {
    let McpTokens {
        access,
        refresh,
        expires_in,
    } = tokens;
    let mut response = answer(
        cx,
        StatusCode::OK,
        Tokens {
            access_token: access,
            token_type: "Bearer",
            expires_in,
            refresh_token: refresh,
            scope: SCOPE,
        },
    )?;
    // RFC 6749 §5.1 requires both cache headers on token responses.
    response
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    Ok(response)
}
