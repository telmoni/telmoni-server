//! `/workspaces/{workspace}/evaluations`: how models did on the workspace's
//! work. Not built yet.

use topcoat::{
    Result,
    context::Cx,
    router::page,
    view::{View, view},
};

use super::not_built;
use crate::{components::Section, load};

#[page(with(Section("Evaluations")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    // Any member's; a stranger's is a 404.
    load::workspace(cx).await?;
    Ok(view! {
        not_built(
            holds: "This page will hold evaluations' results side by side, and the record of which model was kept for which kind of work."
        )
    })
}
