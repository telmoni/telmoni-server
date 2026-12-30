//! Workspace API keys. Show each secret once, in the issuance panel.

use serde::Deserialize;
use telmoni_types::{CredentialId, Error};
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
        BUTTON, CARD, EMPTY, LIST_ROWS, ROW, SECONDARY_BUTTON, Section, confirm, id_card,
        page_header,
    },
    guard::{auth, back, field_error, form_error, page_error, private_headers, require_me},
    links,
    notice::{Notice, flash, form_notice},
};

/// Marks the page whose panel may issue a key.
pub struct IssuesKeys;

/// Keep issued secrets out of caches and referrers.
#[layer]
async fn private(cx: &Cx, body: Body, next: Next<'_>) -> Result<Response> {
    private_headers(cx);
    next.run(cx, body).await
}

#[page(with(Section("API keys")), with(IssuesKeys))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let workspace = *workspace(cx)?;
    let after = links::keys_after(cx)?;
    let keys = auth(cx)
        .credentials(me.id, workspace, after)
        .await
        .map_err(page_error)?;
    Ok(view! {
        page_header(
            title: "API keys",
            <a (links::nav(cx, links::create_key(cx, workspace))) class=(BUTTON)>
                "Issue key"
            </a>
        )
        form_notice()
        id_card(
            title: "Workspace ID",
            copy: "Copy workspace ID",
            id: workspace.to_string()
        )
        <section class="flex flex-col gap-gutter">
            <h2 class="text-section">"Keys"</h2>
            if keys.items.is_empty() {
                <p class=(class!(CARD, EMPTY))>
                    (if after.is_some() {
                        "No more live keys."
                    } else {
                        "No live keys."
                    })
                </p>
            } else {
                <ul class=(class!(CARD, LIST_ROWS))>
                    #[key(key.id.0.as_bytes())]
                    for key in &keys.items {
                        let id = key.id.to_string();
                        <li data-key-id=(&id) class=(ROW)>
                            <code class="min-w-0 wrap-anywhere">(&id)</code>
                            confirm(
                                label: "Revoke",
                                question: "Revoke this key? An application using it stops at once.",
                                danger: true,
                                <input type="hidden" name="intent" value="revoke">
                                <input type="hidden" name="key" value=(&id)>
                            )
                        </li>
                    }
                </ul>
            }
            if after.is_some() {
                <a
                    (links::nav(cx, links::api_keys(cx, workspace)))
                    class=(class!(SECONDARY_BUTTON, "self-start"))
                >
                    "First page of keys"
                </a>
            }
            if let Some(next) = keys.next {
                <a
                    (links::nav(cx, links::more_keys(cx, workspace, next)))
                    class=(class!(SECONDARY_BUTTON, "self-start"))
                >
                    "More keys"
                </a>
            }
        </section>
    })
}

/// What a form on this page asks for, by its `intent` field.
#[derive(Deserialize)]
#[serde(tag = "intent", rename_all = "lowercase")]
enum Change {
    /// The key's ID is minted with the form: sent twice, it issues one key.
    Issue {
        key: CredentialId,
    },
    Revoke {
        key: CredentialId,
    },
}

#[route(POST)]
async fn change(cx: &Cx, Form(change): Form<Change>) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    let workspace = *workspace(cx)?;
    match change {
        Change::Issue { key } => {
            let issued = auth(cx)
                .issue_credential(me.id, workspace, key)
                .await
                .map_err(|e| {
                    let e = match e {
                        Error::Conflict(_) => Error::Conflict(format!(
                            "Key {key} has already been issued or revoked. The secret is shown only once. If you didn’t save it, revoke that ID and issue another key.",
                        )),
                        other => other,
                    };
                    field_error(cx, e, "key", "")
                })?;
            // Shown once, on this page, and never stored in a URL.
            Err(back(
                cx,
                Notice::KeyMade {
                    id: issued.id,
                    secret: issued.secret,
                },
            ))
        }
        Change::Revoke { key } => {
            auth(cx)
                .revoke_credential(me.id, workspace, key)
                .await
                .map_err(|e| form_error(cx, e, &[]))?;
            flash(cx, "Key revoked.");
            Ok(see_other(links::api_keys(cx, workspace)))
        }
    }
}
