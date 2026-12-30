//! `/workspaces/{workspace}/members`: who belongs, their roles, and
//! invitations.
//! The list is cut to its first people, and searched (`?q=`) for the rest.
//! Every change is a small form posting back here; its `intent` field picks
//! the variant of [`Change`], so an unknown action fails to parse.

use serde::Deserialize;
use telmoni_auth::service::Members;
use telmoni_mail::{Invitation, MailError};
use telmoni_types::{Action, InviteId, PersonId, RequestId, Role, can, millis};
use topcoat::{
    Result,
    context::Cx,
    router::{
        Body, Next,
        content::Form,
        error::{SeeOther, see_other},
        layer, page,
        response::Response,
        route,
    },
    view::{View, class, view},
};

use super::workspace;
use crate::{
    components::{
        BUTTON, CARD, EMPTY, LIST_ROWS, LIST_SHOWN, QUIET, ROW, SELECT, Section, TABLE_HEAD,
        confirm, cut_short, expires_in, isolate, leave_question, list_search, page_header,
        role_badge, utc_time,
    },
    guard::{
        auth, back, field_error_with, form_error, mailer, page_error, private_headers, require_me,
    },
    links,
    notice::{Delivery, Notice, field_notice, flash, form_notice},
};

/// A new invitation's link is shown here once, after its form: a bearer
/// credential, kept out of caches and referrers.
#[layer]
async fn private(cx: &Cx, body: Body, next: Next<'_>) -> Result<Response> {
    private_headers(cx);
    next.run(cx, body).await
}

/// What each role may do, as the roster explains it.
const ROLES: &[(Role, &str)] = &[
    (
        Role::Owner,
        "Everything, deleting it included, but the workspace made with an account goes only with it. The person who founded it, one per workspace.",
    ),
    (
        Role::Admin,
        "Runs the workspace: its people, its API keys, its settings and the audit log.",
    ),
    (Role::Member, "Reads its members."),
];

#[page(with(Section("Members")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let Members {
        workspace,
        members,
        invites,
    } = auth(cx)
        .members(me.id, *workspace(cx)?, links::search(cx)?, LIST_SHOWN)
        .await
        .map_err(page_error)?;
    let manages = can(workspace.role, Action::ManageMembers);
    Ok(view! {
        page_header(
            title: "Members",
            if manages {
                <a
                    (links::nav(cx, links::create_invite(cx, workspace.id)))
                    class=(BUTTON)
                >
                    "Invite member"
                </a>
            }
        )
        <ul
            class=(class!(
                CARD,
                "grid gap-4 p-inset text-sm @min-[44rem]:grid-cols-3 @min-[44rem]:gap-6",
            ))
        >
            #[key(role.as_str())]
            for &(role, what) in ROLES {
                <li class="flex flex-col items-start gap-1.5">
                    role_badge(role: role)
                    <span class="text-muted-foreground">(what)</span>
                </li>
            }
        </ul>
        <section class="flex flex-col gap-gutter">
            list_search(
                action: links::members(cx, workspace.id),
                label: "Search members"
            )
            if members.shown.is_empty() {
                <p class=(class!(CARD, EMPTY))>"No one matches your search."</p>
            } else {
                <ul class=(class!(CARD, LIST_ROWS))>
                    <li
                        aria-hidden="true"
                        class=(class!(
                            TABLE_HEAD,
                            "hidden grid-cols-[minmax(0,1fr)_10rem_7rem_5rem] gap-gutter py-3 font-medium @min-[44rem]:grid",
                        ))
                    >
                        <span>"Person"</span>
                        <span>"Role"</span>
                        <span>"Added"</span>
                        <span></span>
                    </li>
                    #[key(m.person.0.as_bytes())]
                    for m in &members.shown {
                        let is_me = m.person == me.id;
                        let is_owner = m.role == Role::Owner;
                        let name = m.label.as_str();
                        let person = m.person.to_string();
                        // `data-email` finds a person's row for the browser suite.
                        <li
                            data-email=(m.email.as_deref())
                            class="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-gutter gap-y-2 py-4 text-sm @min-[44rem]:grid-cols-[minmax(0,1fr)_10rem_7rem_5rem]"
                        >
                            <div
                                class="flex min-w-0 flex-col gap-0.5 @max-[44rem]:col-span-full"
                            >
                                <span class="truncate font-medium">
                                    <bdi>(name)</bdi>
                                    if is_me {
                                        " (you)"
                                    }
                                </span>
                                if let Some(email) = m
                                    .email
                                    .as_deref()
                                    .filter(|_| m.has_name) {
                                    <span class="truncate text-meta text-muted-foreground">
                                        (email)
                                    </span>
                                }
                            </div>
                            <div>
                                if manages && !is_owner && !is_me {
                                    <form method="post" class="flex items-center gap-gutter">
                                        <input type="hidden" name="intent" value="role">
                                        <input type="hidden" name="person" value=(&person)>
                                        <select name="role" aria-label="Role" class=(SELECT)>
                                            #[key(role.as_str())]
                                            for role in Role::ASSIGNABLE {
                                                <option value=(role.as_str()) selected=(m.role == role)>
                                                    (role.as_str())
                                                </option>
                                            }
                                        </select>
                                        <button type="submit" class=(QUIET)>"Save"</button>
                                    </form>
                                } else {
                                    role_badge(role: m.role)
                                }
                            </div>
                            <span
                                class="text-muted-foreground @max-[44rem]:col-start-2 @max-[44rem]:row-start-2 @max-[44rem]:text-meta"
                            >
                                utc_time(at: &m.added_at, date_only: true)
                            </span>
                            <div
                                class="flex flex-wrap items-center gap-gutter @max-[44rem]:col-span-full @max-[44rem]:empty:hidden"
                            >
                                if manages && !is_owner && !is_me {
                                    confirm(
                                        label: "Remove",
                                        question: format!(
                                            "Remove {}? They lose access to the workspace and everything in it.",
                                            isolate(name),
                                        ),
                                        danger: true,
                                        <input type="hidden" name="intent" value="remove">
                                        <input type="hidden" name="person" value=(&person)>
                                    )
                                }
                                if is_me && !is_owner {
                                    confirm(
                                        label: "Leave",
                                        question: leave_question(&workspace.name),
                                        danger: true,
                                        <input type="hidden" name="intent" value="remove">
                                        <input type="hidden" name="person" value=(&person)>
                                    )
                                }
                            </div>
                        </li>
                    }
                </ul>
            }
            cut_short(shown: members.shown.len(), total: members.total)
            form_notice()
            // An invitation refused is told in the panel it came from, which
            // opens only for those who may invite.
            if !manages {
                field_notice(field: "email")
            }
        </section>
        if manages && !invites.is_empty() {
            <section class="flex flex-col gap-gutter">
                <h2 class="text-section">"Pending invitations"</h2>
                <ul class=(class!(CARD, LIST_ROWS))>
                    #[key(i.id.0.as_bytes())]
                    for i in &invites {
                        let id = i.id.to_string();
                        <li class=(ROW)>
                            <span class="min-w-0 truncate">
                                match &i.email {
                                    Some(email) => {
                                        "Invitation to "
                                        (email)
                                    }
                                    None => {
                                        "Open invitation"
                                    }
                                }
                                ", as "
                                (i.role.as_str())
                                <span class="text-muted-foreground">
                                    " · "
                                    (expires_in(i.hours_left))
                                </span>
                            </span>
                            confirm(
                                label: "Revoke",
                                question: "Revoke this invitation? Its link stops working.",
                                <input type="hidden" name="intent" value="revoke">
                                <input type="hidden" name="invite" value=(&id)>
                            )
                        </li>
                    }
                </ul>
            </section>
        }
    })
}

/// What a form on this page asks for, by its `intent` field.
#[derive(Deserialize)]
#[serde(tag = "intent", rename_all = "lowercase")]
enum Change {
    Invite {
        request: RequestId,
        role: Role,
        #[serde(default)]
        email: String,
    },
    Revoke {
        invite: InviteId,
    },
    Role {
        person: PersonId,
        role: Role,
    },
    Remove {
        person: PersonId,
    },
}

#[route(POST)]
async fn change(cx: &Cx, Form(change): Form<Change>) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    let workspace = *workspace(cx)?;
    let auth = auth(cx);
    let refused = |e| form_error(cx, e, &[]);
    // A change made from a search comes back to it.
    let here = links::searched(&links::members(cx, workspace), links::search(cx)?);
    match change {
        Change::Invite {
            request,
            role,
            email,
        } => {
            // Auth trims it, and reads a blank one as a link to share.
            let made = auth
                .create_invite_once(me.id, workspace, role, Some(&email), request)
                .await
                .map_err(|e| {
                    let typed = [("email", email.trim()), ("role", role.as_str())];
                    field_error_with(cx, e, "email", &typed)
                })?;
            let link = links::invite_absolute(cx, &made.token);
            // The address auth stored and counted, never the text as typed.
            let to = match (made.email, mailer(cx)) {
                (None, _) => None,
                (Some(to), None) => Some((to, Delivery::NoTransport)),
                (Some(to), Some(mailer)) => {
                    // Named by the invitation's own answer: no read after its
                    // commit stands between it and its one-time link.
                    let invitation = Invitation {
                        to: &to,
                        workspace: &made.workspace_name,
                        invited_by: &me.label,
                        role,
                        link: &link,
                        valid_hours: telmoni_auth::service::INVITE_TTL_HOURS,
                    };
                    let started = std::time::Instant::now();
                    let delivery = match mailer.send_invitation(&invitation).await {
                        Ok(()) => {
                            tracing::info!(
                                event = "invite.mailed",
                                workspace_id = %workspace,
                                duration_ms = millis(started.elapsed()),
                                "invitation mailed"
                            );
                            Delivery::Sent
                        }
                        Err(e @ MailError::Refused { .. }) => {
                            tracing::warn!(
                                event = "invite.mail_failed",
                                workspace_id = %workspace,
                                outcome = "refused",
                                code = e.code(),
                                error = %e,
                                "an invitation was not mailed; its link is shown to pass on"
                            );
                            Delivery::Failed
                        }
                        Err(e @ MailError::Uncertain { .. }) => {
                            tracing::warn!(
                                event = "invite.mail_failed",
                                workspace_id = %workspace,
                                outcome = "uncertain",
                                error = %e,
                                "an invitation may not have been mailed; its link is shown to pass on"
                            );
                            Delivery::Uncertain
                        }
                        Err(e @ MailError::Misconfigured { .. }) => {
                            // Every invitation fails this way until an operator acts.
                            tracing::error!(
                                event = "invite.mail_failed",
                                workspace_id = %workspace,
                                outcome = "misconfigured",
                                code = e.code(),
                                error = %e,
                                "the mail transport's settings are refused; no invitation is mailed until they are fixed"
                            );
                            Delivery::Failed
                        }
                    };
                    Some((to, delivery))
                }
            };
            // Shown once, on this page, and never stored in a URL.
            Err(back(cx, Notice::InviteMade { link, to }))
        }
        Change::Revoke { invite } => {
            auth.revoke_invite(me.id, workspace, invite)
                .await
                .map_err(refused)?;
            flash(cx, "Invitation revoked.");
            Ok(see_other(here))
        }
        Change::Role { person, role } => {
            auth.change_role(me.id, workspace, person, role)
                .await
                .map_err(refused)?;
            flash(cx, "Role changed.");
            Ok(see_other(here))
        }
        Change::Remove { person } => {
            auth.remove_member(me.id, workspace, person)
                .await
                .map_err(refused)?;
            // Leaving takes you home; removing someone keeps you here.
            if person == me.id {
                flash(cx, "You left the workspace.");
                Ok(see_other(links::home(cx)))
            } else {
                flash(cx, "Removed.");
                Ok(see_other(here))
            }
        }
    }
}
