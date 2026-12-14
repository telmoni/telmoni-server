//! Sign-in through the deployment's provider, and sign-out. `Auth` talks to
//! the provider through its `SignIn`; Topcoat's session module mints and
//! carries the session cookie.

pub mod callback;
pub mod login;
pub mod logout;
pub mod refused;
pub mod signup;

use topcoat::{
    context::Cx,
    cookie::{Cookie, Cookies, time::Duration},
};

use telmoni_auth::session::safe_return_to;

use crate::{guard::cookie_jar, links};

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
