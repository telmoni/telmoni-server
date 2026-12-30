//! `/workspaces/{workspace}` and everything under it. This module holds the
//! path parameter, the workspace's id, and marks the console's place; the
//! pages are in `_sections`.

pub mod _sections;

use telmoni_types::WorkspaceId;
use topcoat::{
    Result,
    context::Cx,
    router::{Body, Next, error::NotFoundError, layer, module_param, request, response::Response},
};

use crate::{components::Place, guard::missing_workspace, load};

// Anything but an id as it is printed names no workspace: "not found".
module_param!(pub workspace: WorkspaceId else not_found);

/// Check access before extracting a form or serving a download, which render without a layout.
#[layer(with(Place::Workspace))]
async fn standing(cx: &Cx, body: Body, next: Next<'_>) -> Result<Response> {
    load::workspace(cx).await.map_err(|error| {
        if error.downcast_ref::<NotFoundError>().is_some() {
            missing_workspace(cx)
        } else {
            error.clone()
        }
    })?;
    // All other segments are fixed or IDs. A percent escape gives an ID a second address.
    if request::uri(cx).path().contains('%') {
        return Err(missing_workspace(cx));
    }
    next.run(cx, body).await
}
