//! The console's side panel, its rows and fields, and the create panels
//! that open in it (`?create=…`).

use telmoni_types::{Action, Role, can, dto::WorkspaceSummary};
use topcoat::{
    Result,
    context::Cx,
    icon::{IconData, icon},
    view::{Child, StaticClass, View, attributes, class, component, view},
};

use super::{
    classes::{BUTTON, INPUT, MUTED_ICON, SECONDARY_BUTTON, SELECT},
    console::{Here, Place},
    icons::{BUILDING, USERS, X},
    text::name_maxlength,
    widgets::{copy_button, request_field},
};
use crate::{
    guard::auth,
    links::{self, Create},
    notice::{Delivery, Notice, notice, refusal, typed},
};

const PANEL_LABEL: StaticClass =
    class!("text-sm text-muted-foreground sm:flex sm:h-control sm:items-center");
const PANEL_ROW: StaticClass = class!(
    "grid gap-1.5 border-t border-border py-gutter first:border-t-0 sm:grid-cols-[minmax(0,9rem)_minmax(0,1fr)] sm:gap-gutter"
);
const PANEL_VALUE: StaticClass = class!(
    "grid min-w-0 content-start items-center gap-1.5 text-sm sm:grid-rows-[minmax(var(--spacing-control),auto)]"
);

#[component]
async fn create_workspace_panel(cx: &Cx) -> Result<impl View> {
    // On `/new` the panel is the page, so closing it goes home.
    let close = if links::is_new_workspace(cx) {
        links::home(cx)
    } else {
        links::here_without_panel(cx)
    };
    Ok(view! {
        side_panel(
            icon_data: BUILDING,
            title: "New workspace",
            summary: "A workspace holds what a team shares, and the people it is shared with.",
            action: links::new_workspace(cx),
            submit: "Create workspace",
            close: close,
            if let Some(note) = auth(cx).workspace_creation_note() {
                <p class="px-gutter py-gutter text-sm text-muted-foreground">(note)</p>
            }
            request_field()
            panel_name(
                id: "workspace-name",
                label: "Name",
                placeholder: "Acme",
                hint: "What everyone in it sees."
            )
            panel_row(label: "Your role", <span>"Owner, with every right in it."</span>)
        )
    })
}

/// The confirmation replaces the fields so the one-time link stays visible.
#[component]
async fn invite_panel(cx: &Cx, workspace: &WorkspaceSummary) -> Result<impl View> {
    let made = match notice(cx) {
        Some(Notice::InviteMade { link, to }) => Some((link, to)),
        _ => None,
    };
    let refused = refusal(cx, "email");
    let lasting = telmoni_mail::lasting(telmoni_auth::service::INVITE_TTL_HOURS);
    let summary = if made.is_some() {
        format!("The invitation works once, for {lasting}.")
    } else {
        format!(
            "Send an invitation to an address, or leave it blank for a link to pass on. Either works once, for {lasting}."
        )
    };
    Ok(view! {
        side_panel(
            icon_data: USERS,
            title: if made.is_some() { "Invitation created" } else { "Invite member" },
            summary: &summary,
            action: links::create_invite(cx, workspace.id),
            submit: "Invite",
            close: links::here_without_panel(cx),
            complete: made.is_some(),
            if let Some((link, to)) = made {
                panel_row(
                    label: "Invitation link",
                    id: Some("invite-link"),
                    <textarea
                        id="invite-link"
                        readonly=""
                        rows="3"
                        data-invite-link=""
                        class="w-full max-w-md resize-none break-all rounded-md border border-input bg-secondary px-3 py-2 font-mono text-xs"
                    >
                        (link)
                    </textarea>
                    <div class="flex flex-wrap items-center gap-gutter">
                        copy_button(value: link.as_str(), label: "Copy link")
                        <p class="text-muted-foreground">
                            match to {
                                Some((to, Delivery::Sent)) => {
                                    "Sent to "
                                    (to)
                                    ". The link is also here, shown only once."
                                }
                                Some((to, Delivery::NoTransport)) => {
                                    "Mail isn't set up here: send this link to "
                                    (to)
                                    " yourself. It is shown only once."
                                }
                                Some((to, Delivery::Failed)) => {
                                    "The mail didn't go: send this link to "
                                    (to)
                                    " yourself. It is shown only once."
                                }
                                Some((to, Delivery::Uncertain)) => {
                                    "The mail to "
                                    (to)
                                    " may not have gone: if it doesn't arrive, send this link yourself. It is shown only once."
                                }
                                None => {
                                    "Copy this link now; it is shown only once."
                                }
                            }
                        </p>
                    </div>
                )
            } else {
                <input type="hidden" name="intent" value="invite">
                request_field()
                panel_row(
                    label: "Email",
                    id: Some("invite-email"),
                    <input
                        id="invite-email"
                        type="email"
                        name="email"
                        value=(typed(cx, "email"))
                        autocomplete="off"
                        autofocus=""
                        placeholder="name@example.com"
                        aria-invalid=(refused.is_some().then_some("true"))
                        class=(class!(INPUT, "max-w-md"))
                    >
                    field_hint(
                        refused: refused,
                        hint: "Optional. Mailed to them when mail is set up."
                    )
                )
                panel_row(
                    label: "Role",
                    id: Some("invite-role"),
                    <select
                        id="invite-role"
                        name="role"
                        class=(class!(SELECT, "max-w-md"))
                    >
                        #[key(role.as_str())]
                        for role in Role::ASSIGNABLE {
                            <option
                                value=(role.as_str())
                                selected=(role.as_str()
                                    == typed(cx, "role").unwrap_or(Role::Member.as_str()))
                            >
                                (role.as_str())
                            </option>
                        }
                    </select>
                )
            }
        )
    })
}

/// A side panel's row: `label`, then its value, `child`. The label names the
/// field `id` when the value is one.
#[component]
async fn panel_row(
    cx: &Cx,
    label: &'static str,
    #[default] id: Option<&'static str>,
    child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        <div class=(PANEL_ROW)>
            if let Some(id) = id {
                <label for=(id) class=(PANEL_LABEL)>(label)</label>
            } else {
                <span class=(PANEL_LABEL)>(label)</span>
            }
            <div class=(PANEL_VALUE)>(child)</div>
        </div>
    })
}

/// Under a panel's field: why it was refused, or else `hint`.
#[component]
async fn field_hint(cx: &Cx, refused: Option<&str>, hint: &'static str) -> Result<impl View> {
    Ok(view! {
        if let Some(message) = refused {
            <p role="alert" class="text-destructive">(message)</p>
        } else {
            <p class="text-muted-foreground">(hint)</p>
        }
    })
}

/// Shared name validation keeps creation panels consistent.
#[component]
async fn panel_name(
    cx: &Cx,
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    hint: &'static str,
) -> Result<impl View> {
    let refused = refusal(cx, "name");
    Ok(view! {
        panel_row(
            label: label,
            id: Some(id),
            <input
                id=(id)
                type="text"
                name="name"
                value=(typed(cx, "name"))
                required=""
                maxlength=(name_maxlength())
                autocomplete="off"
                autofocus=""
                placeholder=(placeholder)
                aria-invalid=(refused.is_some().then_some("true"))
                class=(class!(INPUT, "max-w-md"))
            >
            field_hint(refused: refused, hint: hint)
        )
    })
}

/// The console's side panel: over the content area, beside the rail, sliding
/// in. Its head names it beside its glyph and ends on Close; its rows are
/// labels beside fields; its foot holds the buttons, as tall as the header.
/// Escape closes it, as Close does (console.js): a link back to the page
/// without it.
#[component]
async fn side_panel(
    cx: &Cx,
    icon_data: IconData,
    title: &'static str,
    summary: &str,
    action: String,
    submit: &'static str,
    close: String,
    #[default] complete: bool,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        <div
            role="dialog"
            aria-modal="false"
            aria-labelledby="side-panel-title"
            data-slot="side-panel"
            class="absolute inset-0 z-30 flex flex-col overflow-hidden bg-background outline-none animate-panel-in"
        >
            <form method="post" action=(action) class="flex min-h-0 flex-1 flex-col">
                <div class="shrink-0 px-gutter">
                    <div class="grid gap-1.5 border-b border-border py-gutter">
                        <div class="flex min-h-control min-w-0 items-center gap-gutter">
                            icon(
                                data: icon_data,
                                attrs: attributes! { class=(MUTED_ICON) }
                            )
                            <h2
                                id="side-panel-title"
                                class="min-w-0 truncate text-base font-medium"
                            >
                                (title)
                            </h2>
                            <a
                                id="side-panel-close"
                                (links::nav(cx, close.clone()))
                                aria-label="Close"
                                title="Close"
                                class="ml-auto flex size-control shrink-0 items-center justify-center rounded-full text-muted-foreground hover:bg-accent hover:text-foreground"
                            >
                                icon(data: X, attrs: attributes! { class="size-icon" })
                            </a>
                        </div>
                        <p class="text-sm text-muted-foreground">(summary)</p>
                    </div>
                </div>
                <div class="min-h-0 flex-1 overflow-y-auto px-gutter">(child)</div>
                <div
                    class="flex h-console-header shrink-0 items-center justify-end gap-gutter border-t border-border px-gutter"
                >
                    if complete {
                        <a (links::nav(cx, close)) class=(BUTTON)>"Done"</a>
                    } else {
                        <button type="submit" class=(BUTTON)>(submit)</button>
                        <a (links::nav(cx, close)) class=(SECONDARY_BUTTON)>"Cancel"</a>
                    }
                </div>
            </form>
        </div>
    })
}

/// Which create panel stands over the page: `?create=workspace` on any
/// console page, `?create=invite` in a workspace one may invite people to.
pub(super) fn creating(cx: &Cx, here: &Here) -> Option<Create> {
    let asked = links::console(cx).and_then(|query| query.create);
    // A panel of a workspace's opens only on that workspace's own page.
    let workspace = here
        .workspace
        .as_ref()
        .filter(|_| here.place == Some(Place::Workspace));
    match asked {
        Some(Create::Invite) if workspace.is_some_and(|o| can(o.role, Action::ManageMembers)) => {
            Some(Create::Invite)
        }
        Some(Create::Workspace) => Some(Create::Workspace),
        _ if links::is_new_workspace(cx) => Some(Create::Workspace),
        _ => None,
    }
}

/// The create panel `creating` names, over the page.
#[component]
pub(super) async fn create_panel(
    cx: &Cx,
    creating: Option<Create>,
    here: &Here,
) -> Result<impl View> {
    Ok(view! {
        match creating {
            Some(Create::Invite) => {
                if let Some(workspace) = &here.workspace {
                    invite_panel(workspace: workspace)
                }
            }
            Some(Create::Workspace) => {
                create_workspace_panel()
            }
            None => {

            }
        }
    })
}
