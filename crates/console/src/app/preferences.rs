//! The theme, corner, rail and console choices, saved in cookies. The layout
//! renders the matching class, so there is no flash.
//!
//! Two ways in: the switches call [`remember_preference`] from the browser
//! and change the page in place, with no reload; without JavaScript they are
//! plain forms posting to [`save`], which comes back to the page.
//!
//! The public site and local sign-in page read the theme and corner cookies
//! before painting. The other preferences stay on the console host.

use std::str::FromStr;

use telmoni_auth::session::safe_return_to;
use topcoat::{
    Result,
    context::Cx,
    cookie::{Cookie, Cookies, time::Duration},
    router::{
        content::Form,
        error::{SeeOther, bad_request, see_other},
        route,
    },
    runtime::procedure,
};

use crate::{
    components::{Corners, LetterKeys, LocalTime, Nav, Theme},
    guard::cookie_jar,
    links,
    pages::website,
};

/// The cookie for `field`, if `value` is one of its choices.
fn cookie_for(field: &str, value: &str) -> Option<&'static str> {
    fn offered<P: FromStr>(value: &str, cookie: &'static str) -> Option<&'static str> {
        value.parse::<P>().ok().map(|_| cookie)
    }
    match field {
        Theme::FIELD => offered::<Theme>(value, Theme::COOKIE),
        Corners::FIELD => offered::<Corners>(value, Corners::COOKIE),
        Nav::FIELD => offered::<Nav>(value, Nav::COOKIE),
        LetterKeys::FIELD => offered::<LetterKeys>(value, LetterKeys::COOKIE),
        LocalTime::FIELD => offered::<LocalTime>(value, LocalTime::COOKIE),
        _ => None,
    }
}

// Ports on one host already share cookies. Only extend the scope when the
// configured HTTPS website is the console's parent domain.
fn appearance_domain(cx: &Cx) -> Option<String> {
    let site = url::Url::parse(&website(cx)?.home).ok()?;
    let console = url::Url::parse(&links::server_url(cx)).ok()?;
    let domain = site.domain()?;
    (site.scheme() == "https"
        && console.scheme() == "https"
        && console.domain()?.ends_with(&format!(".{domain}")))
    .then(|| domain.to_owned())
}

fn remember(cx: &Cx, name: &'static str, value: &str) {
    let mut cookie = Cookie::build((name, value.to_owned()))
        .http_only(false)
        .max_age(Duration::days(365));
    if matches!(name, Theme::COOKIE | Corners::COOKIE)
        && let Some(domain) = appearance_domain(cx)
    {
        cookie = cookie.domain(domain);
    }
    cookie_jar(cx).add(cookie);
}

/// The form a switch is without JavaScript: the choice, and the page to
/// come back to.
#[route(POST)]
pub async fn save(cx: &Cx, Form(form): Form<Vec<(String, String)>>) -> Result<SeeOther> {
    let mut saved = false;
    let mut return_to = None;
    for (field, value) in &form {
        if field == "return_to" {
            return_to = Some(value.as_str());
        } else if let Some(cookie) = cookie_for(field, value) {
            remember(cx, cookie, value);
            saved = true;
        }
    }
    if saved {
        crate::notice::flash(cx, "Saved.");
    }
    // The return path came from the browser: only a path on this site.
    let back = return_to
        .and_then(safe_return_to)
        .unwrap_or_else(|| links::home(cx));
    Ok(see_other(back))
}

/// Save one choice from the browser; the switch has already changed the page.
#[procedure("/preferences/remember")]
pub async fn remember_preference(cx: &Cx, field: String, value: String) -> Result<()> {
    let cookie = cookie_for(&field, &value).ok_or_else(|| bad_request("unknown preference"))?;
    remember(cx, cookie, &value);
    Ok(())
}
