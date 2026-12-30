//! `/settings/notifications`: what is waiting for the person. Invitations
//! sent to their address, and unread role changes.
//! The account menu shows the count and the five most recent items.

use serde::Deserialize;
use telmoni_types::{InviteId, RoleChangeId};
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
        BUTTON, CARD, EMPTY, LIST_ROWS, QUIET, ROW_WRAP, confirm, expires_in, isolate, page_header,
        role_badge, utc_time,
    },
    guard::{auth, form_error, page_error, require_me},
    links,
    notice::{flash, form_notice},
};

#[page(with(Metadata::new().title("Notifications · Settings · Telmoni")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let auth = auth(cx);
    let inbox = auth.inbox(me.id).await.map_err(page_error)?;
    let empty = inbox.is_empty();
    let telmoni_auth::service::Inbox { invites, changes } = inbox;
    Ok(view! {
        page_header(title: "Notifications")
        form_notice()
        if empty {
            <p class=(class!(CARD, EMPTY))>
                "Nothing waiting. Invitations and changes to your role show up here."
            </p>
        }
        if !changes.is_empty() {
            <section class="flex flex-col gap-gutter">
                <h2 class="text-section">"Role changes"</h2>
                <ul class=(class!(CARD, LIST_ROWS))>
                    #[key(change.id.0.as_bytes())]
                    for change in &changes {
                        <li class=(ROW_WRAP)>
                            <div class="flex min-w-0 flex-col gap-1">
                                <span>
                                    "Your role in "
                                    <strong class="font-medium">
                                        <bdi>(&change.workspace_name)</bdi>
                                    </strong>
                                    " changed from "
                                    role_badge(role: change.old_role)
                                    " to "
                                    role_badge(role: change.new_role)
                                    "."
                                </span>
                                <span class="text-meta text-muted-foreground">
                                    utc_time(at: &change.changed_at, date_only: false)
                                </span>
                            </div>
                            <form method="post">
                                <input
                                    type="hidden"
                                    name="intent"
                                    value="dismiss_role_change"
                                >
                                <input
                                    type="hidden"
                                    name="change"
                                    value=(change.id.to_string())
                                >
                                <button type="submit" class=(QUIET)>"Dismiss"</button>
                            </form>
                        </li>
                    }
                </ul>
            </section>
        }
        if !invites.is_empty() {
            <section class="flex flex-col gap-gutter">
                <h2 class="text-section">"Invitations"</h2>
                <ul class=(class!(CARD, LIST_ROWS))>
                    #[key(i.id.0.as_bytes())]
                    for i in &invites {
                        let id = i.id.to_string();
                        <li class=(ROW_WRAP)>
                            <div class="flex min-w-0 flex-col gap-1">
                                <span>
                                    "Join "
                                    <strong class="font-medium">
                                        <bdi>(&i.workspace_name)</bdi>
                                    </strong>
                                    " as "
                                    role_badge(role: i.role)
                                </span>
                                <span class="text-meta text-muted-foreground">
                                    "From "
                                    <bdi>(&i.invited_by)</bdi>
                                    " · "
                                    (expires_in(i.hours_left))
                                </span>
                            </div>
                            <div class="flex items-center gap-gutter">
                                confirm(
                                    label: "Decline",
                                    question: format!(
                                        "Decline the invitation to {}? It can't be accepted afterwards.",
                                        isolate(&i.workspace_name),
                                    ),
                                    <input type="hidden" name="intent" value="decline_invite">
                                    <input type="hidden" name="invite" value=(&id)>
                                )
                                <form method="post">
                                    <input type="hidden" name="intent" value="accept_invite">
                                    <input type="hidden" name="invite" value=(&id)>
                                    <button type="submit" class=(BUTTON)>"Accept"</button>
                                </form>
                            </div>
                        </li>
                    }
                </ul>
            </section>
        }
    })
}

#[derive(Deserialize)]
#[serde(tag = "intent", rename_all = "snake_case")]
enum Answer {
    DismissRoleChange { change: RoleChangeId },
    AcceptInvite { invite: InviteId },
    DeclineInvite { invite: InviteId },
}

#[route(POST)]
async fn answer(cx: &Cx, Form(answer): Form<Answer>) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    let auth = auth(cx);
    let refused = |e| form_error(cx, e, &[]);
    match answer {
        Answer::DismissRoleChange { change } => {
            auth.dismiss_role_change(me.id, change)
                .await
                .map_err(refused)?;
            flash(cx, "Notification dismissed.");
            Ok(see_other(links::settings_notifications(cx)))
        }
        Answer::AcceptInvite { invite } => {
            let workspace = auth
                .accept_my_invite(me.id, invite)
                .await
                .map_err(refused)?;
            flash(cx, "You joined the workspace.");
            Ok(see_other(links::workspace(cx, workspace)))
        }
        Answer::DeclineInvite { invite } => {
            auth.decline_my_invite(me.id, invite)
                .await
                .map_err(refused)?;
            flash(cx, "Invitation declined.");
            Ok(see_other(links::settings_notifications(cx)))
        }
    }
}
