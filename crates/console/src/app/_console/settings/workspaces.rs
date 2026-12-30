//! `/settings/workspaces`: every workspace the person belongs to, with what
//! they may do in each: open it, set it up, leave it, or make another.

use serde::Deserialize;
use telmoni_types::{Action, Role, WorkspaceId, can};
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
    components::{
        BADGE, BUTTON, CARD, EMPTY, LIST_ROWS, QUIET, ROW_WRAP, confirm, copy_button, isolate,
        leave_question, page_header, role_badge,
    },
    guard::{auth, page_error, require_me, workspace_form_error},
    links, load,
    notice::{flash, form_notice},
};

#[page(with(Metadata::new().title("Workspaces · Settings · Telmoni")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let workspaces = load::workspaces(cx).await?;
    let home = auth(cx).home_workspace(me.id).await.map_err(page_error)?;
    Ok(view! {
        page_header(
            title: "Workspaces",
            description: "Every workspace you belong to, oldest membership first.",
            <a (links::nav(cx, links::create_workspace_here(cx))) class=(BUTTON)>
                "New workspace"
            </a>
        )
        form_notice()
        <ul class=(class!(CARD, LIST_ROWS))>
            if workspaces.is_empty() {
                <li class=(EMPTY)>"You don't belong to a workspace yet."</li>
            }
            #[key(o.id.0.as_bytes())]
            for o in workspaces.iter() {
                let id = o.id.to_string();
                <li class=(ROW_WRAP) data-workspace=(&id)>
                    <div class="flex min-w-0 flex-col">
                        <a
                            (links::nav(cx, links::workspace(cx, o.id)))
                            class="min-h-control content-center truncate font-medium hover:underline"
                        >
                            <bdi>(&o.name)</bdi>
                        </a>
                        // What the CLI takes, and what tells two of one name apart.
                        <div class="flex min-w-0 items-center gap-1">
                            <code class="min-w-0 wrap-anywhere text-muted-foreground">
                                (&id)
                            </code>
                            copy_button(value: &id, label: "Copy workspace ID")
                        </div>
                    </div>
                    <div class="flex flex-wrap items-center justify-end gap-gutter">
                        if o.is_own_default() {
                            <span
                                class=(BADGE)
                                title="Made with your account, and deleted only with it"
                            >
                                "default"
                            </span>
                        }
                        if home == Some(o.id) {
                            <span class=(BADGE) title="Signing in opens it">
                                "home"
                            </span>
                        }
                        role_badge(role: o.role)
                        if can(o.role, Action::UpdateWorkspace) {
                            <a
                                (links::nav(cx, links::settings(cx, o.id)))
                                class=(QUIET)
                            >
                                "Settings"
                            </a>
                        }
                        if o.role != Role::Owner {
                            confirm(
                                label: "Leave",
                                question: leave_question(&o.name),
                                danger: true,
                                <input type="hidden" name="intent" value="leave">
                                <input type="hidden" name="workspace" value=(&id)>
                            )
                        }
                    </div>
                </li>
            }
        </ul>
    })
}

#[derive(Deserialize)]
#[serde(tag = "intent", rename_all = "lowercase")]
enum Change {
    Leave { workspace: String },
}

#[route(POST)]
async fn change(cx: &Cx, Form(change): Form<Change>) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    let Change::Leave { workspace } = change;
    // Anything but an id is no workspace of anyone's.
    let workspace = workspace
        .parse::<WorkspaceId>()
        .map_err(|e| workspace_form_error(cx, e))?;
    let left = auth(cx)
        .workspace(me.id, workspace)
        .await
        .map_err(|e| workspace_form_error(cx, e))?;
    auth(cx)
        .remove_member(me.id, workspace, me.id)
        .await
        .map_err(|e| workspace_form_error(cx, e))?;
    flash(cx, &format!("You left {}.", isolate(&left.name)));
    Ok(see_other(links::settings_workspaces(cx)))
}
