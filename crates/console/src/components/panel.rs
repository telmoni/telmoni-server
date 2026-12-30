//! The console's side panel, its rows and fields, and the create panels
//! that open in it (`?create=…`).

use telmoni_types::{Action, CredentialId, Role, WorkspaceId, can, dto::WorkspaceSummary};
use topcoat::{
    Result,
    context::{Cx, try_context},
    icon::{IconData, icon},
    view::{Child, StaticClass, View, attributes, class, component, view},
};

use super::{
    classes::{BUTTON, INPUT, MUTED_ICON, SECONDARY_BUTTON, SELECT},
    console::{Here, Place},
    icons::{BUILDING, FOLDER_KEY, USERS, X},
    text::name_maxlength,
    widgets::{copy_button, request_field},
};
use crate::{
    app::_console::workspaces::workspace::_sections::api_keys::IssuesKeys,
    guard::auth,
    links::{self, Create},
    notice::{Delivery, Notice, notice, refusal, typed},
};

const PANEL_LABEL: StaticClass = class!(
    "text-sm font-medium @min-[36rem]:flex @min-[36rem]:h-control @min-[36rem]:items-center"
);
const PANEL_ROW: StaticClass = class!(
    "grid gap-1.5 border-t border-border py-inset first-of-type:border-t-0 @min-[36rem]:grid-cols-[9rem_minmax(0,1fr)] @min-[36rem]:gap-inset"
);
const PANEL_VALUE: StaticClass = class!(
    "grid min-w-0 content-start items-center gap-1.5 text-sm @min-[36rem]:grid-rows-[minmax(var(--spacing-control),auto)]"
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
                <p class="pt-inset text-sm text-muted-foreground">(note)</p>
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
                        class="w-full max-w-md resize-none break-all rounded-sm border border-input bg-secondary px-3 py-2 font-mono text-meta"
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

/// The confirmation replaces the form so the one-time secret stays visible,
/// with a first request that proves it.
#[component]
async fn key_panel(cx: &Cx, workspace: &WorkspaceSummary) -> Result<impl View> {
    let made = match notice(cx) {
        Some(Notice::KeyMade { id, secret }) => Some((
            id.to_string(),
            secret,
            first_request(cx, workspace.id, secret),
        )),
        _ => None,
    };
    let refused = refusal(cx, "key");
    Ok(view! {
        side_panel(
            icon_data: FOLDER_KEY,
            title: if made.is_some() { "Key issued" } else { "Issue key" },
            summary: if made.is_some() {
                "Save the key ID and secret on your server now. The secret is shown only once."
            } else {
                "Your application’s server sends this key with each request. It opens this workspace alone."
            },
            action: links::create_key(cx, workspace.id),
            submit: "Issue key",
            close: links::here_without_panel(cx),
            complete: made.is_some(),
            if let Some((id, secret, request)) = &made {
                panel_row(
                    label: "Key ID",
                    id: Some("key-id"),
                    <input
                        id="key-id"
                        readonly=""
                        value=(id)
                        class=(class!(INPUT, "w-full max-w-md font-mono text-meta"))
                    >
                    <div class="flex">
                        copy_button(value: id.as_str(), label: "Copy key ID")
                    </div>
                )
                panel_row(
                    label: "Secret",
                    id: Some("key-secret"),
                    <textarea
                        id="key-secret"
                        readonly=""
                        rows="2"
                        class="w-full max-w-md resize-none break-all rounded-sm border border-input bg-secondary px-3 py-2 font-mono text-meta"
                    >
                        (secret)
                    </textarea>
                    <div class="flex">
                        copy_button(value: secret.as_str(), label: "Copy secret")
                    </div>
                )
                panel_row(
                    label: "First request",
                    id: Some("key-request"),
                    <textarea
                        id="key-request"
                        readonly=""
                        rows="4"
                        class="w-full max-w-2xl resize-none break-all rounded-sm border border-input bg-secondary px-3 py-2 font-mono text-meta"
                    >
                        (request)
                    </textarea>
                    <div class="flex flex-wrap items-center gap-gutter">
                        copy_button(value: request.as_str(), label: "Copy request")
                        <p class="text-muted-foreground">
                            "Reads this workspace’s name, which shows the key works."
                        </p>
                    </div>
                )
            } else {
                <input type="hidden" name="intent" value="issue">
                <input
                    type="hidden"
                    name="key"
                    value=(CredentialId::generate().to_string())
                >
                panel_row(
                    label: "Ends when",
                    <span>
                        "You revoke it, or you leave the workspace or stop being an owner or admin."
                    </span>
                    if let Some(message) = refused {
                        <p role="alert" class="text-destructive">(message)</p>
                    }
                )
            }
        )
    })
}

/// A request the new key can make as it is.
fn first_request(cx: &Cx, workspace: WorkspaceId, secret: &str) -> String {
    format!(
        "curl {}v1/workspaces/{workspace} \\\n  -H 'Authorization: Bearer {secret}'",
        links::server_url(cx),
    )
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
            <p class="text-meta text-muted-foreground">(hint)</p>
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
/// labels beside fields; its foot holds the buttons.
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
                <div class="shrink-0 px-edge">
                    <div class="grid gap-2 pt-head pb-inset">
                        <div
                            class="panel-heading flex min-h-control min-w-0 items-center gap-gutter"
                        >
                            icon(
                                data: icon_data,
                                attrs: attributes! { class=(class!(MUTED_ICON, "@max-[24rem]:hidden")) }
                            )
                            <h2
                                id="side-panel-title"
                                class="min-w-0 text-panel wrap-anywhere"
                            >
                                (title)
                            </h2>
                            <a
                                id="side-panel-close"
                                (links::nav(cx, close.clone()))
                                aria-label="Close"
                                title="Close"
                                class="ml-auto flex size-control shrink-0 items-center justify-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground"
                            >
                                icon(data: X, attrs: attributes! { class="size-icon" })
                            </a>
                        </div>
                        <p
                            class="max-w-[68ch] text-reading text-pretty wrap-anywhere text-muted-foreground"
                        >
                            (summary)
                        </p>
                    </div>
                </div>
                // The rows fade out under the head, as pages do (top-row.css).
                <div
                    class="min-h-0 flex-1 scroll-pt-(--header-fade) overflow-y-auto px-edge before:row-fade before:sticky before:top-0 before:z-10 before:block"
                >
                    (child)
                </div>
                <div
                    class="flex shrink-0 items-center justify-end gap-gutter border-t border-border px-edge py-gutter"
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
/// console page, `?create=invite` in a workspace one may invite people to,
/// `?create=key` on the API keys page.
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
        Some(Create::Key)
            if workspace.is_some_and(|o| can(o.role, Action::ManageApiKeys))
                && try_context::<IssuesKeys>(cx).is_some() =>
        {
            Some(Create::Key)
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
            Some(Create::Key) => {
                if let Some(workspace) = &here.workspace {
                    key_panel(workspace: workspace)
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
