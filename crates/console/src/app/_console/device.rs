//! `/device`: where a signed-in person approves the sign-in their own
//! client shows a code for, as themselves, or cancels it. A link only fills
//! the code in: this site's own form looks it up. A client on the person's own
//! computer needs no code typed ([`browser`]).

pub mod browser;

use serde::Deserialize;
use telmoni_auth::{
    service::{DEVICE_CLAIM_WINDOW, DeviceRequest},
    session::{show_user_code, user_code},
};
use topcoat::{
    Result,
    context::Cx,
    metadata::Metadata,
    router::{
        Body, Next, content::Form, error::SeeOther, layer, page, query_params, response::Response,
        route,
    },
    view::{View, class, view},
};

use crate::{
    components::{
        BUTTON, CARD, INPUT, SECONDARY_BUTTON, ago, cli_name, name_maxlength, page_header,
        section_card,
    },
    guard::{auth, back, form_error, private_headers, require_me, this_session, unframed},
    links,
    notice::{Notice, form_notice, notice, typed},
};

/// The warning every code is shown with.
const OWN_CLIENT: &str = "Only approve a code shown by a client you started.";

#[query_params(error = bad_request)]
struct Asked {
    code: Option<String>,
}

/// What the page shows.
enum Shown {
    /// A sign-in just approved, as this address, or cancelled.
    Answered(Option<String>),
    /// The sign-in the code sent names, to answer.
    Waiting(DeviceRequest),
    /// The field for a code, filled in with this.
    Asking(String),
}

#[page(with(Metadata::new().title("Sign in this device · Telmoni")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    require_me(cx).await?;
    let linked = query_params::<Asked>(cx)?
        .code
        .as_deref()
        .and_then(user_code)
        .map(|code| show_user_code(&code));
    let refused = matches!(notice(cx), Some(Notice::Rejected { field: None, .. }));
    let shown = match notice(cx) {
        Some(Notice::DeviceApproved(email)) => Shown::Answered(Some(email.clone())),
        Some(Notice::DeviceDenied) => Shown::Answered(None),
        Some(Notice::DeviceWaiting(request)) => Shown::Waiting(request.clone()),
        // Typed before a refusal, or a link's: looked up only once sent.
        _ => Shown::Asking(
            typed(cx, "code")
                .map(str::to_owned)
                .or(linked)
                .unwrap_or_default(),
        ),
    };
    Ok(view! {
        page_header(title: "Sign in this device")
        match shown {
            Shown::Answered(Some(email)) => {
                <p role="status" class=(class!(CARD, "p-gutter text-sm"))>
                    "Approved: the device signs in as "
                    <bdi>(email)</bdi>
                    " within "
                    (DEVICE_CLAIM_WINDOW)
                    ". You can close this tab."
                </p>
            }
            Shown::Answered(None) => {
                <p role="status" class=(class!(CARD, "p-gutter text-sm"))>
                    "The device was not signed in. You can close this tab."
                </p>
            }
            Shown::Waiting(request) => {
                section_card(
                    title: "Is this the code your client shows?",
                    description: OWN_CLIENT,
                    <p class="font-mono text-2xl tracking-widest" data-user-code="">
                        (show_user_code(&request.code))
                    </p>
                    <p class="text-muted-foreground">
                        "Asked "
                        (ago(request.seconds_ago))
                        " by "
                        (cli_name(request.user_agent.as_deref()).unwrap_or_else(
                            || "an unknown client".to_owned(),
                        ))
                        "."
                    </p>
                    <form
                        method="post"
                        action=(links::device(cx))
                        class="flex flex-wrap gap-gutter"
                    >
                        <input type="hidden" name="code" value=(&request.code)>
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
                        <button
                            type="submit"
                            name="intent"
                            value="approve"
                            class=(BUTTON)
                        >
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
                )
            }
            Shown::Asking(prefill) => {
                section_card(
                    title: "Enter the code your client shows",
                    description: OWN_CLIENT,
                    <form
                        method="post"
                        action=(links::device(cx))
                        class="flex flex-col gap-gutter sm:flex-row"
                    >
                        <input type="hidden" name="intent" value="look">
                        <input
                            type="text"
                            name="code"
                            value=(&prefill)
                            required=""
                            autocomplete="off"
                            autocapitalize="characters"
                            spellcheck="false"
                            placeholder="BCDF-GHJK"
                            aria-label="Code"
                            aria-invalid=(refused.then_some("true"))
                            class=(class!(INPUT, "font-mono sm:max-w-xs"))
                        >
                        <button type="submit" class=(BUTTON)>"Continue"</button>
                    </form>
                    form_notice()
                )
            }
        }
    })
}

/// Every answer here and in [`browser`], the redirect to sign in included,
/// refuses frames, and keeps a code its address may hold out of caches and
/// referrers.
#[layer]
async fn framed_out(cx: &Cx, body: Body, next: Next<'_>) -> Result<Response> {
    unframed(cx);
    private_headers(cx);
    next.run(cx, body).await
}

#[derive(Deserialize)]
#[serde(tag = "intent", rename_all = "snake_case")]
enum Step {
    Look {
        code: String,
    },
    Approve {
        code: String,
        device: Option<String>,
    },
    Deny {
        code: String,
    },
}

/// Looks a code up and shows its sign-in, or answers it as the person signed
/// in here; a code no sign-in waits on comes back to the field.
#[route(POST)]
async fn step(cx: &Cx, Form(step): Form<Step>) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    let browser = this_session(cx).await?;
    let shown = match step {
        Step::Look { code } => auth(cx)
            .device_request(me.id, &code)
            .await
            .map(Notice::DeviceWaiting)
            .map_err(|e| form_error(cx, e, &[("code", &code)]))?,
        Step::Approve { code, device } => {
            auth(cx)
                .answer_device_request(me.id, browser, &code, true, device.as_deref())
                .await
                .map_err(|e| form_error(cx, e, &[]))?;
            Notice::DeviceApproved(me.email.clone().unwrap_or_else(|| me.label.clone()))
        }
        Step::Deny { code } => {
            auth(cx)
                .answer_device_request(me.id, browser, &code, false, None)
                .await
                .map_err(|e| form_error(cx, e, &[]))?;
            Notice::DeviceDenied
        }
    };
    Err(back(cx, shown))
}
