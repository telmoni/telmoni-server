//! `/workspaces/{workspace}/audit-log`: what was done in the workspace, by
//! whom, and when, for its owner and admins; and the whole of it as CSV.
//! Where the deployment does not include reading it, the page says so.

use topcoat::{
    Result,
    context::Cx,
    router::{page, route},
    view::{View, view},
};

use super::workspace;
use crate::{
    audit::{Csv, audit_page, export},
    components::Section,
};

#[page(with(Section("Audit log")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let workspace = *workspace(cx)?;
    Ok(view! { audit_page(workspace: workspace) })
}

#[route(GET "./export.csv")]
pub async fn csv(cx: &Cx) -> Result<Csv> {
    export(cx, *workspace(cx)?).await
}
