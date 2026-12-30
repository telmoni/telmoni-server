//! Sign-in through the deployment's provider, and sign-out. `Auth` talks to
//! the provider through its `SignIn`; Topcoat's session module mints and
//! carries the session cookie.

pub mod callback;
pub mod logout;
pub mod refused;
pub mod sign_in;

use topcoat::{
    Result,
    context::Cx,
    cookie::{Cookie, Cookies, time::Duration},
    metadata::Metadata,
    router::{
        HeaderValue, StatusCode, content::Json, error::redirect, header, page, request,
        response::Response, route,
    },
    view::{View, class, component, view},
};

use telmoni_api::request::single_header;
use telmoni_auth::session::safe_return_to;

use crate::{
    components::{BUTTON, SECONDARY_BUTTON, card_page, message_page},
    guard::{auth, cookie_jar, me_now, page_error},
    links,
    notice::take_flash,
    pages::website,
};

pub(super) fn metadata() -> Metadata {
    Metadata::new().title("Sign in · Telmoni")
}

async fn open_workspace(cx: &Cx) -> Result<()> {
    if let Some(person) = *crate::guard::console_person(cx).await? {
        let landing = auth(cx)
            .landing_workspace(person)
            .await
            .map_err(page_error)?;
        let to = match landing {
            Some(workspace) => links::workspace(cx, workspace),
            None => links::settings_notifications(cx),
        };
        return Err(redirect(to).into());
    }
    Ok(())
}

/// A console link goes straight to the provider unless a sign-out left a notice.
#[page(with(metadata()))]
pub async fn home(cx: &Cx) -> Result<impl View> {
    open_workspace(cx).await?;
    let Some(message) = take_flash(cx) else {
        return Err(redirect(links::login_plain(cx)).into());
    };
    Ok(view! {
        message_page(
            title: "Signed out",
            text: message,
            <p><a href=(links::login_plain(cx)) class=(BUTTON)>"Sign in"</a></p>
        )
    })
}

/// A dedicated console origin has no splash page at its root.
#[component]
pub(super) async fn dedicated_home(cx: &Cx) -> Result<impl View> {
    open_workspace(cx).await?;
    Ok(view! {
        card_page(
            title: "Sign in to Telmoni",
            text: "Use the web console to invite teammates and manage access to your workspace.",
            flashed: take_flash(cx),
            <p class="auth-actions mt-6 flex flex-col gap-gutter">
                <a href=(links::login_plain(cx)) class=(class!(BUTTON, "w-full"))>
                    "Sign in"
                </a>
                if let Some(signup) = links::signup(cx) {
                    <a href=(signup) class=(class!(SECONDARY_BUTTON, "w-full"))>
                        "Sign up"
                    </a>
                }
            </p>
        )
    })
}

/// The static site's header needs only a yes or no. A background check
/// must not count as activity in the console.
#[route(GET "./status")]
pub async fn status(cx: &Cx) -> Result<Response> {
    let allowed = website(cx)
        .and_then(|site| url::Url::parse(&site.home).ok())
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .map(|url| url.origin().ascii_serialization());
    let origin = single_header(request::headers(cx), header::ORIGIN)
        .filter(|value| allowed.as_deref().is_some_and(|site| *value == site));
    let Some(origin) = origin else {
        return sign_in::no_store(cx, StatusCode::NOT_FOUND);
    };
    let mut response = sign_in::no_store(cx, Json(me_now(cx).await?.is_some()))?;
    let headers = response.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.clone());
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        HeaderValue::from_static("true"),
    );
    headers.append(header::VARY, HeaderValue::from_static("Origin"));
    Ok(response)
}

/// Ties a sign-in to the browser that began it. Without it, an attacker could
/// start a sign-in as themselves and get a victim to finish it (login CSRF).
const ATTEMPT_COOKIE: &str = "telmoni_login";

/// Remember the OAuth attempt `state` this browser began, as long as the
/// attempt lasts, sent only to the folder where its callback lives.
pub(crate) fn remember_attempt(cx: &Cx, state: String) {
    cookie_jar(cx).add(
        Cookie::build((ATTEMPT_COOKIE, state))
            .path(links::auth_folder(cx))
            .max_age(Duration::minutes(
                telmoni_auth::service::SIGN_IN_ATTEMPT_MINUTES,
            )),
    );
}

/// The sign-in this browser began, as its cookie holds it: the attempt's
/// `state`, for `Auth` to compare, and where the person was going. The
/// destination stays in the browser, since it can hold an invitation's token.
pub(crate) struct Began {
    pub state: String,
    destination: Option<String>,
}

impl Began {
    /// The cookie's value. A `state` is base64url, so it holds no colon.
    pub(crate) fn value(state: &str, destination: Option<&str>) -> String {
        match destination.and_then(safe_return_to) {
            Some(destination) => format!("{state}:{destination}"),
            None => state.to_owned(),
        }
    }

    fn read(value: &str) -> Self {
        let (state, destination) = match value.split_once(':') {
            Some((state, destination)) => (state, safe_return_to(destination)),
            None => (value, None),
        };
        Self {
            state: state.to_owned(),
            destination,
        }
    }

    /// Where to send the person, once `Auth` has taken the callback's
    /// `state` as this attempt's: another attempt's cookie names nowhere.
    pub(crate) fn destination(self, state: &str) -> Option<String> {
        self.destination.filter(|_| self.state == state)
    }
}

/// The sign-in attempt this browser's cookie holds, spent as it is read.
pub(crate) fn take_attempt(cx: &Cx) -> Option<Began> {
    let jar = cookie_jar(cx);
    let began = Began::read(jar.get(ATTEMPT_COOKIE)?.value());
    jar.remove(Cookie::build((ATTEMPT_COOKIE, "")).path(links::auth_folder(cx)));
    Some(began)
}
