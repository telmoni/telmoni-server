//! `/settings`: what is the person's own rather than a workspace's. Its
//! layer marks the console's place, so the rail shows these pages.

pub mod account;
pub mod billing;
pub mod notifications;
pub mod preferences;
pub mod privacy;
pub mod workspaces;

use topcoat::{
    Result,
    context::Cx,
    router::{Body, Next, error::SeeOther, error::see_other, layer, response::Response, route},
};

use crate::{components::Place, links};

#[layer(with(Place::Settings))]
async fn standing(cx: &Cx, body: Body, next: Next<'_>) -> Result<Response> {
    next.run(cx, body).await
}

/// `/settings` opens on Account.
#[route(GET)]
pub async fn open(cx: &Cx) -> Result<SeeOther> {
    Ok(see_other(links::settings_account(cx)))
}
