//! MCP tools, their HTTP endpoint, discovery and machine-side OAuth.
mod endpoint;
mod links;
mod metadata;
mod oauth;
mod tools;

pub use links::{mcp_absolute, mcp_workspace};
use topcoat::{context::Cx, router::RouterBuilder};

/// MCP's one scope here: whatever the workspace offers its member's client.
const SCOPE: &str = "mcp";

/// The application issuer and interactive consent page share the browser origin.
pub struct ConsentLinks {
    pub issuer: fn(&Cx) -> String,
    pub authorize: fn(&Cx) -> String,
    pub documentation: fn(&Cx) -> Option<String>,
}

pub fn install(router: RouterBuilder, authority: &str, consent: ConsentLinks) -> RouterBuilder {
    router.with(consent).with(tools::Endpoint::new(authority))
}
