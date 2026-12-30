//! `/workspaces/{workspace}/settings`: to rename the workspace or delete it.

use serde::Deserialize;
use telmoni_auth::service::{DELETION_WORD, deletion_phrase};
use telmoni_types::{Action, can};
use topcoat::{
    Result,
    context::Cx,
    router::{
        content::Form,
        error::{SeeOther, not_found, see_other},
        page, route,
    },
    view::{View, class, view},
};

use super::workspace;
use crate::{
    components::{
        DANGER, INPUT, SECONDARY_BUTTON, Section, id_card, page_header, rename_card, section_card,
    },
    guard::{auth, back, field_error, require_me},
    links, load,
    notice::{Notice, field_notice, flash, typed},
};

const DEFAULT_STAYS: &str = "This is the workspace made with your account. It is deleted with your account, on the Privacy page.";

#[page(with(Section("Settings")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let workspace = load::workspace(cx).await?;
    // Its owner's and admins' alone: a member is not told it is here.
    if !can(workspace.role, Action::UpdateWorkspace) {
        return Err(not_found().into());
    }
    let delete_confirmation = typed(cx, "confirm");
    let phrase = deletion_phrase(&workspace.name);
    Ok(view! {
        page_header(title: "Settings")
        rename_card(
            label: "Workspace name",
            description: "How the workspace is shown.",
            name: &workspace.name
        )
        id_card(
            title: "Workspace ID",
            copy: "Copy workspace ID",
            id: workspace.id.to_string()
        )
        if can(workspace.role, Action::DeleteWorkspace) {
            if workspace.is_default {
                section_card(
                    setting: true,
                    title: "Danger zone",
                    danger: true,
                    description: DEFAULT_STAYS,
                    <a
                        (links::nav(cx, links::settings_privacy(cx)))
                        class=(class!(SECONDARY_BUTTON, "justify-self-start"))
                    >
                        "Open Privacy"
                    </a>
                )
            } else {
                section_card(
                    setting: true,
                    title: "Danger zone",
                    danger: true,
                    description: "Delete this workspace and everything it holds. This cannot be undone.",
                    <button
                        type="button"
                        commandfor="delete-workspace-dialog"
                        command="show-modal"
                        class=(class!(DANGER, "justify-self-start"))
                    >
                        "Delete workspace"
                    </button>
                    <dialog
                        id="delete-workspace-dialog"
                        aria-labelledby="delete-workspace-title"
                        aria-describedby="delete-workspace-description"
                        open=(delete_confirmation.is_some())
                        data-reopen-modal=(delete_confirmation.is_some())
                        class="fixed inset-0 m-auto max-h-[calc(100svh-2rem)] w-[min(28rem,calc(100vw-2rem))] overflow-y-auto overscroll-contain rounded-sm border-0 bg-popover p-0 text-popover-foreground shadow-surface backdrop:overflow-hidden backdrop:overscroll-contain backdrop:bg-black/50"
                    >
                        <form method="post" class="px-gutter">
                            <input type="hidden" name="intent" value="delete">
                            <div class="border-b border-border py-gutter">
                                <h2 id="delete-workspace-title" class="text-panel">
                                    "Delete workspace?"
                                </h2>
                            </div>
                            <div
                                class="grid min-w-0 gap-gutter py-gutter wrap-anywhere"
                            >
                                <p
                                    id="delete-workspace-description"
                                    class="text-sm text-muted-foreground"
                                >
                                    "Delete "
                                    <strong class="font-medium text-foreground">
                                        <bdi>(&workspace.name)</bdi>
                                    </strong>
                                    ", with its members' access and its audit log? This cannot be undone."
                                </p>
                                <label for="delete-workspace-confirm" class="text-sm">
                                    "Type "
                                    <code>
                                        (DELETION_WORD)
                                        " "
                                        <bdi>(&workspace.name)</bdi>
                                    </code>
                                    " to confirm."
                                </label>
                                <input
                                    id="delete-workspace-confirm"
                                    type="text"
                                    name="confirm"
                                    value=(delete_confirmation.unwrap_or_default())
                                    required=""
                                    autocomplete="off"
                                    autofocus=""
                                    spellcheck="false"
                                    data-phrase=(&phrase)
                                    class=(INPUT)
                                >
                                field_notice(field: "confirm")
                            </div>
                            <div
                                class="flex justify-end gap-gutter border-t border-border py-gutter"
                            >
                                <button
                                    type="button"
                                    commandfor="delete-workspace-dialog"
                                    command="close"
                                    class=(SECONDARY_BUTTON)
                                >
                                    "Cancel"
                                </button>
                                <button type="submit" class=(DANGER)>
                                    "Delete workspace"
                                </button>
                            </div>
                        </form>
                    </dialog>
                )
            }
        } else {
            field_notice(field: "confirm")
        }
    })
}

#[derive(Deserialize)]
#[serde(tag = "intent", rename_all = "lowercase")]
enum Change {
    Rename { name: String },
    Delete { confirm: String },
}

#[route(POST)]
async fn change(cx: &Cx, Form(change): Form<Change>) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    let workspace = *workspace(cx)?;
    match change {
        Change::Rename { name } => {
            auth(cx)
                .rename_workspace(me.id, workspace, &name)
                .await
                .map_err(|e| field_error(cx, e, "name", &name))?;
            Err(back(cx, Notice::Saved))
        }
        Change::Delete { confirm } => {
            auth(cx)
                .delete_workspace(me.id, workspace, &confirm)
                .await
                .map_err(|e| field_error(cx, e, "confirm", &confirm))?;
            flash(cx, "Workspace deleted.");
            Ok(see_other(links::home(cx)))
        }
    }
}
