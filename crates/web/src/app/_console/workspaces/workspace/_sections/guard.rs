//! `/workspaces/{workspace}/guard`: what the secret guard kept back. Not built
//! yet.

use topcoat::{
    Result,
    context::Cx,
    router::page,
    view::{View, view},
};

use super::not_built;
use crate::{components::Section, load};

#[page(with(Section("Guard")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    // Any member's; a stranger's is a 404.
    load::workspace(cx).await?;
    Ok(view! {
        not_built(
            holds: "This page will hold what the secret guard kept out of model calls, and what left each machine per session, never the content itself."
        )
    })
}
