//! The resource and OAuth URLs for machine clients.
use telmoni_types::WorkspaceId;
use topcoat::{context::Cx, router::href};

use crate::{endpoint, metadata, oauth};

/// A workspace's MCP endpoint, as a full URL: the resource its tokens are
/// issued for.
pub fn mcp_absolute(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(endpoint::serve, endpoint::workspace: workspace)
        .absolute()
        .resolve(cx)
}

/// The workspace whose endpoint `resource` names, as a client sends it back
/// (RFC 8707): exactly [`mcp_absolute`]'s URL, or that with a trailing slash.
pub fn mcp_workspace(cx: &Cx, resource: &str) -> Option<WorkspaceId> {
    let resource = resource.strip_suffix('/').unwrap_or(resource);
    let id = resource.rsplit('/').next()?;
    let workspace = id.parse::<WorkspaceId>().ok()?;
    (mcp_absolute(cx, workspace) == resource).then_some(workspace)
}

/// Where a client learns how to sign in to a workspace's endpoint (RFC 9728).
pub(crate) fn protected_resource_absolute(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(metadata::protected_resource, metadata::workspace: workspace)
        .absolute()
        .resolve(cx)
}

pub(crate) fn oauth_token_absolute(cx: &Cx) -> String {
    href!(oauth::token).absolute().resolve(cx)
}

pub(crate) fn oauth_register_absolute(cx: &Cx) -> String {
    href!(oauth::register).absolute().resolve(cx)
}
