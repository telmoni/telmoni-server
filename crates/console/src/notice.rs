//! What a form's action left for its page to say: carried through a rewrite
//! ([`Notice`]), or across a redirect in a one-time cookie ([`flash`]), which
//! the next page shows as a toast.

use topcoat::{
    Result,
    context::{Cx, try_context},
    cookie::{Cookie, Cookies, time::Duration},
    view::{View, component, view},
};

use crate::guard::cookie_jar;

const FLASH_COOKIE: &str = "telmoni_flash";

/// Say `message` on the page a redirect lands on, once.
pub fn flash(cx: &Cx, message: &str) {
    cookie_jar(cx).add(flash_cookie(message));
}

fn flash_cookie(message: &str) -> Cookie<'static> {
    let message = &message[..message.floor_char_boundary(300)];
    Cookie::build((FLASH_COOKIE, message.to_owned()))
        .max_age(Duration::minutes(1))
        .build()
}

/// The message a redirect left, if any; read once. A page or a layout takes
/// it before building its view, and hands it to the shell that shows it.
pub fn take_flash(cx: &Cx) -> Option<String> {
    let jar = cookie_jar(cx);
    let cookie = jar.get(FLASH_COOKIE)?;
    jar.remove((FLASH_COOKIE, ""));
    let message = cookie.value();
    (!message.is_empty()).then(|| message.to_owned())
}

/// A message that comes and goes at the foot of the page: `role=status`, so
/// a screen reader says it. It fades on its own (`.toast` in main.css).
#[component]
pub async fn toast(cx: &Cx, message: String) -> Result<impl View> {
    Ok(view! {
        <div
            role="status"
            data-toast=""
            class="toast pointer-events-none fixed right-page bottom-page z-[70] max-w-sm rounded-sm border border-border bg-popover px-gutter py-2 text-sm text-popover-foreground shadow-menu"
        >
            (message)
        </div>
    })
}

/// No `Debug`: it carries one-time secrets and what was typed.
#[derive(Clone)]
pub enum Notice {
    /// A refusal in words, the field it is about (`None` for the form as a
    /// whole), and what was typed, to put back in the fields.
    Rejected {
        message: String,
        field: Option<&'static str>,
        typed: Vec<(String, String)>,
    },
    Saved,
    /// A new invitation: its full URL, shown once, and the address it was
    /// made for, with what became of its mail.
    InviteMade {
        link: String,
        to: Option<(String, Delivery)>,
    },
    /// The ID identifies the key to rotate after its one-time display.
    KeyMade {
        id: telmoni_types::CredentialId,
        secret: String,
    },
    /// The CLI sign-in a code typed on the device page names, to answer.
    DeviceWaiting(telmoni_auth::service::DeviceRequest),
    /// A CLI's sign-in approved on the device page, as this address.
    DeviceApproved(String),
    /// A CLI's sign-in cancelled on the device page.
    DeviceDenied,
}

/// What became of an invitation's mail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Sent,
    /// No mail transport is set up here.
    NoTransport,
    Failed,
    /// The transport may have taken it: its answer was lost.
    Uncertain,
}

pub fn notice(cx: &Cx) -> Option<&Notice> {
    try_context::<Notice>(cx)
}

/// What was typed into `field` before a refusal, to show it again.
pub fn typed<'a>(cx: &'a Cx, field: &str) -> Option<&'a str> {
    match notice(cx)? {
        Notice::Rejected { typed, .. } => typed
            .iter()
            .find(|(k, _)| k == field)
            .map(|(_, v)| v.as_str()),
        _ => None,
    }
}

/// The refusal about `field`, if that is what the form came back with.
pub fn refusal<'a>(cx: &'a Cx, field: &str) -> Option<&'a str> {
    match notice(cx)? {
        Notice::Rejected {
            message,
            field: Some(about),
            ..
        } if *about == field => Some(message),
        _ => None,
    }
}

/// A refusal, under the field it is about; the others on the page stay quiet.
#[component]
pub async fn field_notice(cx: &Cx, field: &'static str) -> Result<impl View> {
    let message = refusal(cx, field);
    Ok(view! {
        if let Some(message) = message {
            <p role="alert" class="text-sm text-destructive">(message)</p>
        }
    })
}

/// The error or confirmation a form left, if any: a refusal about one field
/// is that field's to show.
#[component]
pub async fn form_notice(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        match notice(cx) {
            Some(Notice::Rejected { message, field: None, .. }) => {
                <p role="alert" class="text-sm text-destructive">(message)</p>
            }
            Some(Notice::Saved) => {
                <p role="status" class="text-sm text-muted-foreground">"Saved."</p>
            }
            _ => {

            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{Cookie, flash_cookie};

    #[test]
    fn flash_text_survives_the_cookie() {
        for text in [
            "Workspace created.",
            "Saved: Acme & Co; “quoted”",
            "%20, 100%",
            "",
        ] {
            let encoded = flash_cookie(text).stripped().encoded().to_string();
            assert!(
                encoded
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && b != b';' && b != b',')
            );
            assert_eq!(Cookie::parse_encoded(encoded).unwrap().value(), text);
        }
        let prefix = "a".repeat(297);
        assert_eq!(
            flash_cookie(&format!("{prefix}€!")).value(),
            format!("{prefix}€")
        );
        assert_eq!(flash_cookie(&format!("{prefix}🦀")).value(), prefix);
    }
}
