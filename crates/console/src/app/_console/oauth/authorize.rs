//! `/oauth/authorize`: where a member lets an MCP client into one of their
//! workspaces, as themselves, or turns it away (RFC 6749 §4.1). The client
//! sends them here with its id, the address to send them back to, a PKCE
//! challenge and the endpoint it wants (`resource`, RFC 8707), which names
//! the workspace. A request naming no registered client, or an address that
//! client never registered, is answered here and never followed: whoever
//! sent it could be anyone (§4.1.2.1). Any other fault goes back to the
//! client in OAuth's words, with this site as issuer (RFC 9207).

use serde::{Deserialize, Serialize};
use telmoni_auth::service::McpClient;
use telmoni_auth_provider::is_pkce_challenge;
use telmoni_types::{Error, McpClientId, WorkspaceId};
use topcoat::{
    Result,
    context::{Cx, context},
    metadata::Metadata,
    router::{
        Body, Next,
        content::Form,
        error::{SeeOther, see_other},
        layer, page,
        request::uri,
        response::Response,
        route,
    },
    view::{View, class, view},
};

use crate::{
    components::{BUTTON, CARD, SECONDARY_BUTTON, page_header, section_card},
    guard::{auth, form_error_to, private_headers, require_me, this_session, unframed},
    links,
    notice::form_notice,
};

/// The warning every consent is shown with.
const OWN_CLIENT: &str = "Only connect a client you set up yourself, just now.";

/// What a client sends its person here with, as the query and the consent
/// form both carry it.
#[derive(Default, Deserialize, Serialize)]
struct Asked {
    response_type: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    resource: Option<String>,
    scope: Option<String>,
}

/// A request checked: what the page shows, and the consent form sends.
enum Checked {
    /// Shown here and never sent back: the client is unknown, or the address
    /// is missing or not one it registered.
    Unanswerable(&'static str),
    /// The person is not a member of the workspace asked for.
    NotMember,
    /// Sent back to the client as this OAuth error.
    Refused { to: String },
    /// Ready for the person to answer.
    Ready(Consent),
}

struct Consent {
    client: McpClientId,
    name: String,
    redirect_uri: String,
    challenge: String,
    workspace: WorkspaceId,
    workspace_name: String,
}

/// The address `redirect_uri` with `pairs`, the client's `state` and this
/// site as issuer added to its query.
fn back_to_client(
    cx: &Cx,
    redirect_uri: &str,
    pairs: &[(&str, &str)],
    state: Option<&str>,
) -> String {
    // Registration parsed every address it kept.
    let Ok(mut url) = url::Url::parse(redirect_uri) else {
        return links::home(cx);
    };
    {
        let mut query = url.query_pairs_mut();
        for (name, value) in pairs {
            query.append_pair(name, value);
        }
        if let Some(state) = state {
            query.append_pair("state", state);
        }
        query.append_pair("iss", &links::oauth_issuer(cx));
    }
    url.into()
}

/// Checks a request as `person` would answer it: the client and address
/// first, then what may go back to the client, then the workspace.
async fn check(cx: &Cx, person: telmoni_types::PersonId, asked: &Asked) -> Result<Checked> {
    let client = asked
        .client_id
        .as_deref()
        .and_then(|id| id.parse::<McpClientId>().ok());
    let found = match client {
        Some(client) => auth(cx)
            .mcp_client(client)
            .await
            .map_err(crate::guard::page_error)?
            .map(|found| (client, found)),
        None => None,
    };
    let Some((
        client,
        McpClient {
            name,
            redirect_uris,
        },
    )) = found
    else {
        return Ok(Checked::Unanswerable(
            "This client is not registered here, or was forgotten. Connect it again from the client.",
        ));
    };
    let redirect_uri = match asked.redirect_uri.as_deref() {
        // Always named, as the token endpoint then asks for it (RFC 6749 §4.1.3).
        Some(uri) if redirect_uris.iter().any(|known| known == uri) => uri.to_owned(),
        _ => {
            return Ok(Checked::Unanswerable(
                "The client named no address it registered to send you back to, so it was not followed.",
            ));
        }
    };
    let state = asked.state.as_deref();
    let refused = |error: &str| Checked::Refused {
        to: back_to_client(cx, &redirect_uri, &[("error", error)], state),
    };
    if asked.response_type.as_deref() != Some("code") {
        return Ok(refused("unsupported_response_type"));
    }
    let challenge = match (
        asked.code_challenge.as_deref(),
        asked.code_challenge_method.as_deref(),
    ) {
        (Some(challenge), Some("S256")) if is_pkce_challenge(challenge) => challenge.to_owned(),
        _ => return Ok(refused("invalid_request")),
    };
    let Some(workspace) = asked
        .resource
        .as_deref()
        .and_then(|resource| (context::<crate::ResourceLinks>(cx).workspace)(cx, resource))
    else {
        return Ok(refused("invalid_target"));
    };
    let workspace_name = match auth(cx).workspace(person, workspace).await {
        Ok(found) => found.name,
        Err(Error::NotFound) => return Ok(Checked::NotMember),
        Err(e) => return Err(crate::guard::page_error(e)),
    };
    Ok(Checked::Ready(Consent {
        client,
        name,
        redirect_uri,
        challenge,
        workspace,
        workspace_name,
    }))
}

/// Where the person goes back to, as they can judge it: a web address's
/// origin, or an app's own scheme.
fn destination(redirect_uri: &str) -> String {
    match url::Url::parse(redirect_uri) {
        Ok(url) if matches!(url.scheme(), "https" | "http") => url.origin().ascii_serialization(),
        Ok(url) => format!("the app at {}:", url.scheme()),
        Err(_) => redirect_uri.to_owned(),
    }
}

#[page(with(Metadata::new().title("Connect a client · Telmoni")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let asked: Asked =
        serde_urlencoded::from_str(uri(cx).query().unwrap_or_default()).unwrap_or_default();
    let checked = check(cx, me.id, &asked).await?;
    Ok(view! {
        page_header(title: "Connect a client")
        match checked {
            Checked::Unanswerable(why) => {
                <p role="alert" class=(class!(CARD, "p-gutter text-sm"))>(why)</p>
            }
            Checked::NotMember => {
                <p role="alert" class=(class!(CARD, "p-gutter text-sm"))>
                    "The client asked for a workspace you are not a member of. Connect it to one of yours instead."
                </p>
            }
            Checked::Refused { to } => {
                <p role="alert" class=(class!(CARD, "p-gutter text-sm"))>
                    "The client's request is incomplete. "
                    <a href=(to) class="underline">"Return to the client"</a>
                    " to tell it."
                </p>
            }
            Checked::Ready(consent) => {
                section_card(
                    title: "Connect this client?",
                    description: OWN_CLIENT,
                    <p>
                        "A client calling itself "
                        <strong><bdi data-client="">(&consent.name)</bdi></strong>
                        " asks to reach the workspace "
                        <strong>
                            <bdi data-workspace="">(&consent.workspace_name)</bdi>
                        </strong>
                        " as you over MCP for up to 90 days. It can read the workspace’s name and your role in it. The workspace audit log records each successful tool call and the client that made it."
                    </p>
                    <p>
                        "Access ends if you leave the workspace. You can revoke it sooner in Settings → Privacy."
                    </p>
                    <p class="text-muted-foreground">
                        "Afterwards you go back to "
                        <bdi data-destination="">
                            (destination(&consent.redirect_uri))
                        </bdi>
                        "."
                    </p>
                    <form
                        method="post"
                        action=(links::oauth_authorize(cx))
                        class="flex flex-wrap gap-gutter"
                    >
                        <input
                            type="hidden"
                            name="client_id"
                            value=(consent.client.to_string())
                        >
                        <input
                            type="hidden"
                            name="redirect_uri"
                            value=(&consent.redirect_uri)
                        >
                        <input type="hidden" name="response_type" value="code">
                        <input
                            type="hidden"
                            name="code_challenge"
                            value=(&consent.challenge)
                        >
                        <input type="hidden" name="code_challenge_method" value="S256">
                        <input
                            type="hidden"
                            name="resource"
                            value=((context::<crate::ResourceLinks>(cx).absolute)(
                                cx,
                                consent.workspace,
                            ))
                        >
                        if let Some(state) = &asked.state {
                            <input type="hidden" name="state" value=(state)>
                        }
                        <button
                            type="submit"
                            name="intent"
                            value="allow"
                            class=(BUTTON)
                        >
                            "Connect"
                        </button>
                        <button
                            type="submit"
                            name="intent"
                            value="deny"
                            class=(SECONDARY_BUTTON)
                        >
                            "Cancel"
                        </button>
                    </form>
                    form_notice()
                )
            }
        }
    })
}

/// Every answer here, the redirect to sign in included, refuses frames, so
/// no page can lay a consent under its own clicks, and stays out of caches.
#[layer]
async fn framed_out(cx: &Cx, body: Body, next: Next<'_>) -> Result<Response> {
    unframed(cx);
    private_headers(cx);
    next.run(cx, body).await
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Intent {
    Allow,
    Deny,
}

#[derive(Deserialize)]
struct Answer {
    intent: Intent,
    #[serde(flatten)]
    asked: Asked,
}

/// Answers the consent as the person signed in here: a code for the client,
/// or its refusal, sent back to the address it registered.
#[route(POST)]
async fn answer(cx: &Cx, Form(answer): Form<Answer>) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    let browser = this_session(cx).await?;
    let state = answer.asked.state.as_deref();
    let here = links::oauth_authorize_with(cx, &answer.asked);
    let consent = match check(cx, me.id, &answer.asked).await? {
        Checked::Ready(consent) => consent,
        Checked::Refused { to } => return Ok(see_other(to)),
        Checked::Unanswerable(_) | Checked::NotMember => return Ok(see_other(here)),
    };
    let code = match answer.intent {
        Intent::Deny => {
            return Ok(see_other(back_to_client(
                cx,
                &consent.redirect_uri,
                &[("error", "access_denied")],
                state,
            )));
        }
        Intent::Allow => auth(cx)
            .issue_mcp_code(
                me.id,
                browser,
                consent.client,
                consent.workspace,
                &consent.redirect_uri,
                &consent.challenge,
            )
            .await
            .map_err(|e| form_error_to(cx, e, here, &[]))?,
    };
    Ok(see_other(back_to_client(
        cx,
        &consent.redirect_uri,
        &[("code", &code)],
        state,
    )))
}
