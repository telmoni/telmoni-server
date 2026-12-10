//! `/workspaces/{workspace}/memory`: what the workspace's agents are told. Not
//! built yet.

use topcoat::{
    Result,
    context::Cx,
    router::page,
    view::{View, view},
};

use super::not_built;
use crate::{components::Section, load};

#[page(with(Section("Memory")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    // Any member's; a stranger's is a 404.
    load::workspace(cx).await?;
    Ok(view! {
        not_built(
            holds: "This page will hold what this workspace's agents are told: each memory, active, proposed, stale or in conflict, where it came from and when it was last used."
        )
    })
}
