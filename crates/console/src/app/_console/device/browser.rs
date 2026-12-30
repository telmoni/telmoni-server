//! `/device/browser`: where a person lets the client on their own computer sign
//! in as them, or turns it away (RFC 8252). The answer goes to the port that
//! client listens on, on this computer alone, so a link sent by somebody else
//! signs in nothing of theirs; the code it takes works once, with the verifier
//! of the PKCE challenge asked with.

use serde::Deserialize;
use telmoni_auth::session::BrowserSignIn;
use topcoat::{
    Result,
    context::Cx,
    metadata::Metadata,
    router::{
        content::Form,
        error::{SeeOther, bad_request, see_other},
        page, query_params, route,
    },
    view::{View, class, view},
};

use crate::{
    components::{
        BUTTON, INPUT, SECONDARY_BUTTON, cli_name, name_maxlength, page_header, section_card,
    },
    guard::{auth, form_error, require_me, this_session},
    links,
    notice::form_notice,
};

/// The warning every sign-in is shown with.
const OWN_CLIENT: &str = "Only continue if you just started signing in on this computer.";

#[query_params(error = bad_request)]
struct Asked {
    port: u16,
    code_challenge: String,
    state: String,
    client: Option<String>,
}

fn asked(cx: &Cx) -> Result<(BrowserSignIn, Option<&str>)> {
    let asked = query_params::<Asked>(cx)?;
    let sign_in = BrowserSignIn::new(asked.port, &asked.code_challenge, &asked.state)
        .ok_or_else(|| bad_request("Start signing in again from your client."))?;
    Ok((sign_in, asked.client.as_deref()))
}

#[page(with(Metadata::new().title("Sign in this device · Telmoni")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let (_, client) = asked(cx)?;
    Ok(view! {
        page_header(title: "Sign in this device")
        section_card(
            title: "Sign in this device?",
            description: OWN_CLIENT,
            <p>
                <span data-client="">
                    (cli_name(client).unwrap_or_else(|| "An unknown client".to_owned()))
                </span>
                " asks to sign in as "
                <bdi>(me.email.as_deref().unwrap_or(&me.label))</bdi>
                " for up to 90 days."
            </p>
            <form
                method="post"
                action=(links::here(cx))
                class="flex flex-wrap gap-gutter"
            >
                <label class="flex w-full flex-col gap-1 text-sm">
                    "Device name (optional)"
                    <input
                        type="text"
                        name="device"
                        maxlength=(name_maxlength())
                        autocomplete="off"
                        placeholder="Work laptop"
                        class=(class!(INPUT, "sm:max-w-xs"))
                    >
                </label>
                <button type="submit" name="intent" value="approve" class=(BUTTON)>
                    "Sign in this device"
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
    })
}

#[derive(Deserialize)]
#[serde(tag = "intent", rename_all = "snake_case")]
enum Answer {
    Approve { device: Option<String> },
    Deny,
}

/// Answers as the person signed in here, by way of the client's own port.
#[route(POST)]
async fn answer(cx: &Cx, Form(answer): Form<Answer>) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    let browser = this_session(cx).await?;
    let (sign_in, _) = asked(cx)?;
    let to = match answer {
        Answer::Approve { device } => {
            let code = auth(cx)
                .issue_cli_code(me.id, browser, sign_in.challenge(), device.as_deref())
                .await
                .map_err(|e| form_error(cx, e, &[]))?;
            sign_in.answer("code", &code)
        }
        Answer::Deny => sign_in.answer("error", "access_denied"),
    };
    Ok(see_other(to))
}
