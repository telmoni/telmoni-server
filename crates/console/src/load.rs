//! Lookups several handlers share in one request (a page, its layout, its
//! title), memoized so each runs once.

use std::sync::Arc;

use telmoni_types::dto::WorkspaceSummary;
use topcoat::{Result, context::Cx, context::memoize};

use crate::{
    app::_console::workspaces::workspace,
    guard::{auth, page_error, require_me},
};

/// The workspace switcher and the person's pages share this list for the request.
#[memoize(as_ref)]
pub async fn workspaces(cx: &Cx) -> Result<Arc<[WorkspaceSummary]>> {
    auth(cx)
        .workspaces(require_me(cx).await?.id)
        .await
        .map(Arc::from)
        .map_err(page_error)
}

/// The workspace in the path, as the signed-in person sees it.
#[memoize(as_ref)]
pub async fn workspace(cx: &Cx) -> Result<WorkspaceSummary> {
    let me = require_me(cx).await?;
    let workspace = *workspace::workspace(cx)?;
    auth(cx)
        .workspace(me.id, workspace)
        .await
        .map_err(page_error)
}
