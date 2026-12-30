//! `/settings/privacy`: every browser and CLI the person is signed in on, to
//! sign out of, the MCP clients they connected to their workspaces, to
//! revoke, and deleting their account.

use std::collections::HashMap;

use serde::Deserialize;
use telmoni_auth::service::{DELETION_CODE_MINUTES, DELETION_WORD, DeletionCheck, deletion_phrase};
use telmoni_mail::{DeletionCode, MailError};
use telmoni_types::{Error, PersonId, WorkspaceId, dto::SessionHolder};
use topcoat::{
    Result,
    context::Cx,
    metadata::Metadata,
    router::{
        content::Form,
        error::{SeeOther, see_other},
        page, route,
    },
    session,
    view::{View, class, view},
};

use crate::{
    components::{
        BADGE, DANGER, ELLIPSIS, INPUT, SECONDARY_BUTTON, TABLE_HEAD, TH, ago, browser_name,
        confirm, device_label, page_header, section_card, table_card, utc_time,
    },
    guard::{
        auth, form_error, mailer, page_error, require_me, signed_out, signed_out_with_notice,
        this_session,
    },
    links,
    notice::{flash, form_notice, typed},
};

/// Who is in a workspace the reader owns, the reader being one of them.
fn who_is_in(members: i64) -> String {
    match members - 1 {
        ..=0 => "only you".to_owned(),
        1 => "you and 1 other member".to_owned(),
        others => format!("you and {others} other members"),
    }
}

#[page(with(Metadata::new().title("Privacy · Settings · Telmoni")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let current = this_session(cx).await?;
    let sessions = auth(cx)
        .sessions(me.id, current)
        .await
        .map_err(page_error)?;
    let clients = auth(cx)
        .connected_clients(me.id)
        .await
        .map_err(page_error)?;
    let owned = auth(cx).owned_workspaces(me.id).await.map_err(page_error)?;
    let check = auth(cx).deletion_check(me.id).await.map_err(page_error)?;
    // The phrases are typed once a code is on its way, when one is asked for.
    let ready = matches!(
        check,
        DeletionCheck::Phrase | DeletionCheck::Code { sent: true, .. }
    );
    let cell = "px-gutter py-gutter align-middle";
    Ok(view! {
        page_header(title: "Privacy")
        form_notice()
        <section class="flex flex-col gap-gutter">
            <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-1.5">
                <h2 class="text-section">"Where you're signed in"</h2>
                confirm(
                    label: "Sign out of all devices",
                    question: "Sign out everywhere, this browser included? Each will need to sign in again. Connected MCP clients stay connected until you revoke them below.",
                    <input type="hidden" name="intent" value="end_all">
                )
            </div>
            table_card(
                access: true,
                <thead class=(class!(TABLE_HEAD, "border-b border-border"))>
                    <tr>
                        <th class=(TH)>"Device"</th>
                        <th class=(TH)>"Location"</th>
                        <th class=(TH)>"Signed in"</th>
                        <th class=(TH)>"Last active"</th>
                        <th class=(TH)><span class="sr-only">"Actions"</span></th>
                    </tr>
                </thead>
                <tbody class="divide-y divide-border">
                    #[key(s.id.to_string())]
                    for s in &sessions {
                        let id = s.id.to_string();
                        let here = s.holder == SessionHolder::ThisBrowser;
                        let device = match &s.holder {
                            SessionHolder::Cli(device) => Some(device),
                            _ => None,
                        };
                        <tr
                            id=(device.map(|m| m.id.to_string()))
                            class=(class!(
                                "scroll-mt-20 target:bg-accent/50",
                                "unknown-location" if s.location.is_none(),
                            ))
                        >
                            <td class=(cell)>
                                if let Some(device) = device {
                                    device_label(
                                        device: device,
                                        user_agent: s.user_agent.as_deref()
                                    )
                                } else {
                                    <span class="font-medium">
                                        (browser_name(s.user_agent.as_deref()))
                                    </span>
                                }
                                if here {
                                    <span class=(class!(BADGE, "ml-2"))>"Current"</span>
                                }
                            </td>
                            <td class=(cell)>
                                if let Some(location) = &s.location {
                                    <span class="access-label" aria-hidden="true">
                                        "Location"
                                    </span>
                                    (location)
                                } else {
                                    "—"
                                }
                            </td>
                            <td class=(class!(cell, "whitespace-nowrap"))>
                                <span class="access-label" aria-hidden="true">
                                    "Signed in"
                                </span>
                                utc_time(at: &s.signed_in_at)
                            </td>
                            <td class=(class!(cell, "whitespace-nowrap tabular-nums"))>
                                <span class="access-label" aria-hidden="true">
                                    "Last active"
                                </span>
                                (ago(s.idle_seconds))
                            </td>
                            <td class=(class!(cell, "access-action text-right"))>
                                if here {
                                    confirm(
                                        label: "Sign out",
                                        glyph: Some(ELLIPSIS),
                                        action: Some(links::logout(cx)),
                                        question: "Sign out of this browser?"
                                    )
                                } else {
                                    confirm(
                                        label: "Sign out",
                                        glyph: Some(ELLIPSIS),
                                        question: if device.is_some() {
                                            "Sign this device out? It will need to sign in again."
                                        } else {
                                            "Sign this browser out? It will need to sign in again."
                                        },
                                        <input type="hidden" name="intent" value="end">
                                        <input type="hidden" name="session" value=(&id)>
                                    )
                                }
                            </td>
                        </tr>
                    }
                </tbody>
            )
        </section>
        <section class="flex flex-col gap-gutter" aria-labelledby="connected-clients">
            <h2 id="connected-clients" class="text-section">"Connected MCP clients"</h2>
            if clients.is_empty() {
                <p class="text-sm text-muted-foreground">
                    "No MCP client is connected to your workspaces."
                </p>
            } else {
                table_card(
                    access: true,
                    <thead class=(class!(TABLE_HEAD, "border-b border-border"))>
                        <tr>
                            <th class=(TH)>"Client"</th>
                            <th class=(TH)>"Workspace"</th>
                            <th class=(TH)>"Connected"</th>
                            <th class=(TH)>"Last used"</th>
                            <th class=(TH)><span class="sr-only">"Actions"</span></th>
                        </tr>
                    </thead>
                    <tbody class="divide-y divide-border">
                        #[key(c.grant.to_string())]
                        for c in &clients {
                            <tr data-grant=(c.grant.to_string())>
                                <td class=(cell)>
                                    <bdi class="font-medium wrap-anywhere">(&c.client)</bdi>
                                </td>
                                <td class=(cell)>
                                    <span class="access-label" aria-hidden="true">
                                        "Workspace"
                                    </span>
                                    <bdi class="wrap-anywhere">(&c.workspace_name)</bdi>
                                </td>
                                <td class=(class!(cell, "whitespace-nowrap"))>
                                    <span class="access-label" aria-hidden="true">
                                        "Connected"
                                    </span>
                                    utc_time(at: &c.connected_at)
                                </td>
                                <td class=(class!(cell, "whitespace-nowrap"))>
                                    <span class="access-label" aria-hidden="true">
                                        "Last used"
                                    </span>
                                    utc_time(at: &c.last_used_at)
                                </td>
                                <td class=(class!(cell, "access-action text-right"))>
                                    confirm(
                                        label: "Revoke",
                                        glyph: Some(ELLIPSIS),
                                        question: "Revoke this client? It will need to be connected again.",
                                        <input type="hidden" name="intent" value="revoke">
                                        <input
                                            type="hidden"
                                            name="grant"
                                            value=(c.grant.to_string())
                                        >
                                    )
                                </td>
                            </tr>
                        }
                    </tbody>
                )
            }
        </section>
        section_card(
            title: "Delete your account",
            danger: true,
            description: "Your memberships, sessions and settings go with it, and it cannot be undone.",
            if check == DeletionCheck::Unavailable {
                <p class="text-sm">
                    "Your account has no verified email address to send a code to, so it cannot be deleted here. Ask this deployment's operator to delete it."
                </p>
            }
            if let DeletionCheck::Code { email, sent } = &check {
                <form
                    method="post"
                    class="flex flex-wrap items-center justify-between gap-x-4 gap-y-1.5"
                >
                    <input type="hidden" name="intent" value="send_code">
                    <p class="text-sm">
                        "To confirm it's you, we email a code to "
                        <strong class="font-medium"><bdi>(email)</bdi></strong>
                        "."
                    </p>
                    <button type="submit" class=(SECONDARY_BUTTON)>
                        if *sent {
                            "Send a new code"
                        } else {
                            "Email me a code"
                        }
                    </button>
                </form>
            }
            if ready {
                <form
                    method="post"
                    class="flex min-w-0 max-w-[68ch] flex-col gap-4 wrap-anywhere"
                >
                    <input type="hidden" name="intent" value="delete">
                    if owned.is_empty() {
                        <input
                            type="text"
                            name="confirm"
                            value=(typed(cx, "confirm").unwrap_or_default())
                            required=""
                            autocomplete="off"
                            placeholder=(DELETION_WORD)
                            aria-label=(format!("Type {DELETION_WORD} to confirm"))
                            class=(class!(INPUT, "sm:max-w-xs"))
                        >
                    } else {
                        <p class="text-sm">
                            "You own these workspaces, so they are deleted too: their invitations and audit log go with them, and their other members lose access. To confirm, type "
                            (DELETION_WORD)
                            " and each one's name, as it is shown."
                        </p>
                        #[key(o.id.to_string())]
                        for o in &owned {
                            let field = format!("confirm-{}", o.id);
                            let phrase = deletion_phrase(&o.name);
                            <label class="flex max-w-md flex-col gap-1.5 text-sm">
                                <span
                                    class="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1"
                                >
                                    <span>
                                        "Type "
                                        <code>
                                            (DELETION_WORD)
                                            " "
                                            <bdi>(&o.name)</bdi>
                                        </code>
                                    </span>
                                    <span class="text-meta text-muted-foreground">
                                        (who_is_in(o.members))
                                    </span>
                                </span>
                                <input
                                    type="text"
                                    name=(&field)
                                    value=(typed(cx, &field).unwrap_or_default())
                                    required=""
                                    autocomplete="off"
                                    data-phrase=(&phrase)
                                    class=(INPUT)
                                >
                            </label>
                        }
                    }
                    if matches!(check, DeletionCheck::Code { .. }) {
                        <label class="flex max-w-md flex-col gap-1.5 text-sm">
                            "The 6-digit code we emailed you"
                            <input
                                type="text"
                                name="code"
                                required=""
                                inputmode="numeric"
                                autocomplete="one-time-code"
                                maxlength="9"
                                class=(class!(INPUT, "sm:max-w-xs"))
                            >
                        </label>
                    }
                    <div>
                        <button type="submit" class=(DANGER)>"Delete account"</button>
                    </div>
                </form>
            }
        )
    })
}

#[derive(Deserialize)]
#[serde(tag = "intent", rename_all = "snake_case")]
enum Change {
    End {
        session: String,
    },
    EndAll,
    Revoke {
        grant: String,
    },
    SendCode,
    /// `confirm`, or `confirm-<workspace id>` for each one owned, and `code`
    /// when one was mailed.
    Delete {
        #[serde(flatten)]
        typed: HashMap<String, String>,
    },
}

#[route(POST)]
async fn change(cx: &Cx, Form(change): Form<Change>) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    let current = this_session(cx).await?;
    let auth = auth(cx);
    match change {
        Change::End { session } => {
            let refused = |e| form_error(cx, e, &[]);
            let session = session.parse().map_err(refused)?;
            auth.end_session(me.id, session, current)
                .await
                .map_err(refused)?;
            flash(cx, "That Telmoni session ended.");
        }
        Change::EndAll => {
            let ended = auth
                .end_all_sessions(me.id, current)
                .await
                .map_err(|e| form_error(cx, e, &[]))?;
            session::stop(cx).await?;
            // Signed out as Sign out does: through the provider's sign-out.
            // A notice the provider leaves needs this app's home to be read.
            if let Some(reason) = &ended.unconfirmed {
                flash(cx, reason);
                return Ok(signed_out_with_notice(cx, ended.provider_session));
            }
            return Ok(signed_out(cx, ended.provider_session));
        }
        Change::Revoke { grant } => {
            let refused = |e| form_error(cx, e, &[]);
            let grant = grant.parse().map_err(|_| refused(Error::NotFound))?;
            auth.revoke_connected_client(me.id, grant)
                .await
                .map_err(refused)?;
            flash(cx, "That client's access ended.");
        }
        Change::SendCode => send_code(cx, me.id).await?,
        Change::Delete { typed } => {
            // The code is never written back into a page.
            let refill: Vec<(&str, &str)> = typed
                .iter()
                .filter(|(field, _)| *field != "code")
                .map(|(field, text)| (field.as_str(), text.as_str()))
                .collect();
            let refused = |e| form_error(cx, e, &refill);
            let plain = typed.get("confirm").map_or("", String::as_str);
            let phrases: HashMap<WorkspaceId, String> = typed
                .iter()
                .filter_map(|(field, text)| {
                    let id = field.strip_prefix("confirm-")?.parse().ok()?;
                    Some((id, text.clone()))
                })
                .collect();
            let provider_logout = auth
                .account_logout_url(me.id, current, &links::home_absolute(cx))
                .await
                .map_err(refused)?;
            let code = typed.get("code").map_or("", String::as_str);
            auth.delete_account(me.id, code, plain, &phrases)
                .await
                .map_err(refused)?;
            // The account is gone; so is this browser's cookie.
            session::stop(cx).await?;
            flash(cx, "Your account was deleted.");
            return Ok(see_other(
                provider_logout.unwrap_or_else(|| links::home(cx)),
            ));
        }
    }
    Ok(see_other(links::settings_privacy(cx)))
}

/// Mails a new deletion code; the page then asks for it.
async fn send_code(cx: &Cx, person: PersonId) -> Result<()> {
    let refused = |e| form_error(cx, e, &[]);
    // Auth asks for codes only where mail goes, from the same parts.
    let mailer = mailer(cx).ok_or_else(|| refused(Error::Internal))?;
    let made = auth(cx).new_deletion_code(person).await.map_err(refused)?;
    let mail = DeletionCode {
        to: &made.to,
        code: &made.code,
        valid_minutes: DELETION_CODE_MINUTES,
    };
    let outcome = match mailer.send_deletion_code(&mail).await {
        Ok(()) => {
            tracing::info!(
                event = "account.deletion_code_mailed",
                person_id = %person,
                "an account deletion code was mailed"
            );
            flash(
                cx,
                &format!("We emailed you a code. It works for {DELETION_CODE_MINUTES} minutes."),
            );
            return Ok(());
        }
        Err(MailError::Refused { .. }) => "refused",
        Err(MailError::Uncertain { .. }) => "uncertain",
        Err(MailError::Misconfigured { .. }) => "misconfigured",
    };
    tracing::warn!(
        event = "account.deletion_code_mail_failed",
        person_id = %person,
        outcome,
        "an account deletion code may not have been mailed"
    );
    Err(refused(Error::Conflict(
        "We could not confirm the code was sent. If it doesn't arrive, send a new one in a minute."
            .to_owned(),
    )))
}

#[cfg(test)]
mod tests {
    use super::who_is_in;

    /// The owner is counted in `members`, and never named as one of "others".
    #[test]
    fn a_workspace_is_described_by_who_else_is_in_it() {
        assert_eq!(who_is_in(1), "only you");
        assert_eq!(who_is_in(2), "you and 1 other member");
        assert_eq!(who_is_in(4), "you and 3 other members");
    }
}
