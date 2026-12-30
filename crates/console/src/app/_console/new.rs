//! `/new`: workspaces and invitations, with a creation panel where allowed.

use serde::Deserialize;
use telmoni_types::RequestId;
use topcoat::{
    Result,
    context::Cx,
    metadata::Metadata,
    router::{
        content::Form,
        error::{SeeOther, see_other},
        page, route,
    },
    view::{View, class, view},
};

use crate::{
    components::{CARD, EMPTY, LIST_ROWS, ROW_LINK, page_header, role_badge},
    guard::{auth, field_error, page_error, require_me},
    links, load,
    notice::flash,
};

#[page(with(Metadata::new().title("Create a workspace · Telmoni")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let existing = load::workspaces(cx).await?;
    let invites = auth(cx).my_invites(me.id).await.map_err(page_error)?;
    Ok(view! {
        page_header(title: "Workspaces")
        if !invites.is_empty() {
            <p class=(class!(CARD, "p-inset text-sm"))>
                if invites.len() == 1 {
                    "An invitation is waiting for you: "
                } else {
                    (invites.len())
                    " invitations are waiting for you: "
                }
                <a
                    (links::nav(cx, links::settings_notifications(cx)))
                    class="underline underline-offset-4"
                >
                    "see them"
                </a>
                "."
            </p>
        }
        if existing.is_empty() {
            <p class=(class!(CARD, EMPTY))>"You don't belong to a workspace yet."</p>
        } else {
            <ul class=(class!(CARD, LIST_ROWS))>
                #[key(o.id.0.as_bytes())]
                for o in existing.iter() {
                    <li>
                        <a
                            (links::nav(cx, links::workspace(cx, o.id)))
                            class=(ROW_LINK)
                        >
                            <span class="min-w-0 wrap-anywhere">(&o.name)</span>
                            role_badge(role: o.role)
                        </a>
                    </li>
                }
            </ul>
        }
    })
}

#[derive(Deserialize)]
struct NewWorkspace {
    name: String,
    /// The form's own: sent again, it founds nothing more.
    request: RequestId,
}

/// Found it, then go to it.
#[route(POST)]
async fn create(cx: &Cx, Form(form): Form<NewWorkspace>) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    let workspace = auth(cx)
        .create_workspace_once(me.id, &form.name, form.request)
        .await
        .map_err(|e| field_error(cx, e, "name", &form.name))?;
    flash(cx, "Workspace created.");
    Ok(see_other(links::workspace(cx, workspace.id)))
}
