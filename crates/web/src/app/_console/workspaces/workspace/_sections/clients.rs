//! `/workspaces/{workspace}/clients`: the agent clients in use. Not built yet.

use topcoat::{
    Result,
    context::Cx,
    router::page,
    view::{View, view},
};

use super::not_built;
use crate::{components::Section, load};

#[page(with(Section("Clients")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    // Any member's; a stranger's is a 404.
    load::workspace(cx).await?;
    Ok(view! {
        not_built(
            holds: "This page will hold each agent client in use, how far Telmoni supports it, and whether its calls come through Telmoni."
        )
    })
}
