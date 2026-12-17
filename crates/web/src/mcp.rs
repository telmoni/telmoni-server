//! The MCP server behind a workspace's endpoint (`app/mcp.rs`): rmcp's
//! protocol over stateless Streamable HTTP. Requests get JSON replies and
//! accepted notifications get an empty 202 response.
//! Who is calling is settled before a request reaches it: the route hands
//! rmcp the caller ([`telmoni_auth::service::McpCaller`]) in the request's
//! extensions, where a tool finds it.

use std::sync::Arc;

use rmcp::{
    ServerHandler,
    model::{Implementation, ServerCapabilities, ServerConfig},
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
    },
};

/// The most a request to the endpoint may hold.
const MAX_REQUEST_BYTES: usize = 256 * 1024;

/// One workspace, as its member's client sees it.
#[derive(Clone, Copy)]
pub struct Workspace;

impl ServerHandler for Workspace {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().build())
            .with_server_info(Implementation::new("telmoni", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "A Telmoni workspace, reached as the member who connected this client. It offers no tools yet.",
            )
    }
}

/// The endpoint's service, put on the router at startup.
#[derive(Clone)]
pub struct Endpoint(pub(crate) StreamableHttpService<Workspace, NeverSessionManager>);

impl Endpoint {
    /// The service for the site at `authority` (its host, and port when the
    /// address names one): a request naming another host is refused, so a
    /// rebound DNS name cannot reach it. Origins are not checked: a call
    /// carries its bearer token, never a cookie, so a page elsewhere gains
    /// nothing by sending one.
    #[must_use]
    pub fn new(authority: &str) -> Self {
        let config = StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .with_sse_keep_alive(None)
            .with_max_request_body_bytes(MAX_REQUEST_BYTES)
            .with_allowed_hosts([authority]);
        Self(StreamableHttpService::new(
            || Ok(Workspace),
            Arc::new(NeverSessionManager::default()),
            config,
        ))
    }
}
