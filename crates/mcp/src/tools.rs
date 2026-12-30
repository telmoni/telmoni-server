//! The MCP server behind a workspace's endpoint (`endpoint.rs`): rmcp's
//! protocol over stateless Streamable HTTP. Requests get JSON replies and
//! accepted notifications get an empty 202 response.
//! Who is calling is settled before a request reaches it: the route hands
//! rmcp the caller ([`telmoni_auth::service::McpCaller`]) in the request's
//! extensions, where a tool finds it.

use std::sync::Arc;

use rmcp::{
    ErrorData, Json, RoleServer, ServerHandler,
    handler::server::tool::{IntoCallToolResult, parse_json_object, schema_for_type},
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
        Tool, ToolAnnotations,
    },
    schemars::{self, JsonSchema},
    service::RequestContext,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
    },
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use telmoni_auth::{Auth, service::McpCaller};
use telmoni_types::dto::WorkspaceSummary;
use topcoat::router::request::Request;

/// The most a request to the endpoint may hold.
const MAX_REQUEST_BYTES: usize = 256 * 1024;

/// For a tool that takes nothing: an argument sent anyway is refused.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Nothing {}

/// The connected workspace, as the person who connected the client sees it.
#[derive(Serialize, JsonSchema)]
struct Connected {
    id: String,
    name: String,
    /// What the person is in it: owner, admin or member.
    role: String,
}

impl From<WorkspaceSummary> for Connected {
    fn from(workspace: WorkspaceSummary) -> Self {
        Self {
            id: workspace.id.to_string(),
            name: workspace.name,
            role: workspace.role.as_str().to_owned(),
        }
    }
}

const GET_WORKSPACE: &str = "get_workspace";

fn tools() -> [Tool; 1] {
    [Tool::new(
        GET_WORKSPACE,
        "Read the connected workspace: its ID, its name and your role in it.",
        schema_for_type::<Nothing>(),
    )
    .with_annotations(
        ToolAnnotations::new()
            .read_only(true)
            .destructive(false)
            .open_world(false),
    )]
}

fn arguments<T: DeserializeOwned>(args: JsonObject) -> Result<T, ErrorData> {
    parse_json_object(args)
        .map_err(|error| ErrorData::invalid_params(refusal(&error.message), None))
}

/// What was wrong with a tool's arguments, naming the argument but never
/// repeating a value: serde quotes a value, and puts a field in backticks.
fn refusal(message: &str) -> String {
    let field = |rest: &str| {
        rest.strip_prefix('`')
            .and_then(|rest| rest.split_once('`'))
            .map(|(field, _)| field.to_owned())
    };
    let detail = message
        .strip_prefix("failed to deserialize parameters: ")
        .unwrap_or(message);
    if let Some(name) = detail.strip_prefix("unknown field ").and_then(field) {
        format!("Unknown argument `{name}`; see the tool's input schema.")
    } else {
        "An argument has the wrong type or value; see the tool's input schema.".to_owned()
    }
}

/// One workspace, as its member's client sees it.
#[derive(Clone, Copy)]
pub(crate) struct Workspace;

impl ServerHandler for Workspace {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("telmoni", env!("CARGO_PKG_VERSION")))
            .with_instructions("Read the connected workspace. Tool calls are audited.")
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(tools().into()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        tools().into_iter().find(|tool| tool.name == name)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        mut context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        // rmcp carries the HTTP parts in the request context. Only the route
        // can supply a caller, never the client's arguments or metadata.
        let missing = || ErrorData::internal_error("Missing MCP caller.", None);
        let parts = context.extensions.remove().ok_or_else(missing)?;
        let (auth, caller) = Request::from_parts(parts, ())
            .extensions_mut()
            .remove::<(Auth, McpCaller)>()
            .ok_or_else(missing)?;
        let args = request.arguments.unwrap_or_default();
        let result = match request.name.as_ref() {
            GET_WORKSPACE => {
                let Nothing {} = arguments(args)?;
                auth.mcp_workspace(caller).await.map(Connected::from)
            }
            _ => return Err(ErrorData::invalid_params("Unknown workspace tool.", None)),
        };
        match result {
            Ok(output) => Json(output).into_call_tool_result(),
            Err(error) => {
                Ok(CallToolResult::error(vec![ContentBlock::text(error.to_string())]).into())
            }
        }
    }
}

/// The endpoint's service, put on the router at startup.
#[derive(Clone)]
pub(crate) struct Endpoint(pub(crate) StreamableHttpService<Workspace, NeverSessionManager>);

impl Endpoint {
    /// The service for the site at `authority` (its host, and port when the
    /// address names one): a request naming another host is refused, so a
    /// rebound DNS name cannot reach it. Origins are left to the router,
    /// which refuses a browser's cross-site posts before they get here.
    #[must_use]
    pub(crate) fn new(authority: &str) -> Self {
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
