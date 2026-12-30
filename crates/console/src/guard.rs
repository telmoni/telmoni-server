//! Who is asking, and turning the service's answers into responses.

use std::{pin::Pin, time::Duration};

use telmoni_auth::service::SignedIn;
use telmoni_types::{Error, PersonId, TokenHash, dto::Me};
use topcoat::{
    Result,
    context::{Cx, context, memoize},
    cookie::{Cookies, SameSite, cookies},
    router::{
        Body, HeaderValue, Method,
        error::{SeeOther, internal_server_error, not_found, redirect, rewrite, see_other},
        header, request,
        response::response_headers,
    },
    session,
};

use crate::{links, notice::Notice};

pub use telmoni_api::request::auth;
use telmoni_api::response::NO_STORE;

/// The jar this app's own cookies are written through and removed from:
/// for the whole site, `SameSite=Lax`, `Secure` where the site is served over
/// HTTPS, and kept from scripts, unless a cookie says otherwise.
pub fn cookie_jar(cx: &Cx) -> impl Cookies + '_ {
    cookies(cx)
        .default_path("/")
        .default_http_only(true)
        .default_secure(links::https(cx))
        .default_same_site(SameSite::Lax)
}

/// The installed mail transport, if any.
pub fn mailer(cx: &Cx) -> Option<&telmoni_mail::Mailer> {
    context::<crate::Mail>(cx).0.as_ref()
}

/// The asking browser's session token hash, if it holds one: names the
/// current session in the list of them.
pub async fn current_session(cx: &Cx) -> Result<Option<TokenHash>> {
    Ok(session::token_hash(cx)
        .await?
        .map(|hash| TokenHash::from(*hash)))
}

/// The live session this browser holds, looked up once per request: who
/// holds it, and how long it has left.
#[memoize(as_ref)]
pub async fn signed_in(cx: &Cx) -> Result<Option<SignedIn>> {
    Ok(auth(cx)
        .session(current_session(cx).await?)
        .await
        .map_err(internal_server_error)?)
}

/// The signed-in person, if any.
pub async fn me(cx: &Cx) -> Result<Option<&Me>> {
    Ok(signed_in(cx).await?.as_ref().map(|s| &s.me))
}

/// The same, looked up afresh: for a live loop that outlives the request's
/// first look, so a session signed out or expired since stops counting. It
/// does not mark the session active: an open tab is not a person there.
pub async fn me_now(cx: &Cx) -> Result<Option<Me>> {
    Ok(auth(cx)
        .person(current_session(cx).await?)
        .await
        .map_err(internal_server_error)?)
}

/// Whether whoever reads a public page is signed in. The page shows the ways
/// in when that takes over a second to tell, so it outlasts the database.
/// Reading one is no activity in the console.
pub fn reader(cx: &Cx) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
    Box::pin(async move {
        let look = tokio::time::timeout(Duration::from_secs(1), me_now(cx)).await;
        matches!(look, Ok(Ok(Some(_))))
    })
}

/// Entering the console may recover a workspace; account pages must not.
#[memoize(as_ref)]
pub async fn console_person(cx: &Cx) -> Result<Option<PersonId>> {
    let person = me(cx).await?.map(|me| me.id);
    if request::method(cx) == Method::GET
        && let Some(id) = person
    {
        auth(cx).initialize_person(id).await.map_err(page_error)?;
    }
    Ok(person)
}

/// Sign-in, coming back to the page being asked for.
pub fn login_here(cx: &Cx) -> String {
    links::login(cx, &links::here(cx))
}

/// Off to sign in. A form posted after its session ended goes on with a
/// `GET` (303): the sign-in page takes no post. A page keeps its 307.
pub fn to_sign_in(cx: &Cx) -> topcoat::Error {
    let to = login_here(cx);
    match *request::original_method(cx) {
        Method::GET | Method::HEAD => redirect(to).into(),
        _ => see_other(to).into(),
    }
}

/// The signed-in person, or a redirect to sign in.
pub async fn require_me(cx: &Cx) -> Result<&Me> {
    me(cx).await?.ok_or_else(|| to_sign_in(cx))
}

/// This browser's session: signed in, it holds one.
pub async fn this_session(cx: &Cx) -> Result<TokenHash> {
    current_session(cx).await?.ok_or_else(|| to_sign_in(cx))
}

/// The public site's home after signing out, or this app's when the
/// deployment has no site, through the provider's sign-out when this browser
/// stood on one of its sessions, so the next sign-in asks again.
pub fn signed_out(cx: &Cx, provider_session: Option<String>) -> SeeOther {
    let site = crate::pages::website(cx);
    let through = provider_session.and_then(|session| {
        let back = site.map_or_else(|| links::server_url(cx), |site| site.home.clone());
        auth(cx).provider_logout_url(&session, &back)
    });
    see_other(
        through.unwrap_or_else(|| site.map_or_else(|| links::root(cx), |site| site.home.clone())),
    )
}

/// A notice must return to the console where it can be read.
pub fn signed_out_with_notice(cx: &Cx, provider_session: Option<String>) -> SeeOther {
    let through =
        provider_session.and_then(|s| auth(cx).provider_logout_url(&s, &links::home_absolute(cx)));
    see_other(through.unwrap_or_else(|| links::home(cx)))
}

/// Keeps this response out of every cache, and its address out of the next
/// page's `Referer`: for a page that shows a one-time secret.
pub fn private_headers(cx: &Cx) {
    let headers = response_headers(cx);
    headers.append(header::CACHE_CONTROL, HeaderValue::from_static(NO_STORE));
    headers.append(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
}

/// Keeps this response out of every frame, so no other site can lay its own
/// page over what this one asks a person to approve.
pub fn unframed(cx: &Cx) {
    let headers = response_headers(cx);
    headers.append(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("frame-ancestors 'none'"),
    );
    headers.append(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
}

/// A page's lookup failed: "not found" is a 404 page, and so is a page the
/// person may not open (an audit log to a member), which the rail does not
/// offer them; anything else a 500.
pub fn page_error(e: Error) -> topcoat::Error {
    tracing::debug!(kind = e.kind(), "a page's lookup was refused");
    match e {
        Error::NotFound | Error::ResourceNotFound | Error::Forbidden(_) | Error::Restricted(_) => {
            not_found().into()
        }
        other => internal_server_error(other).into(),
    }
}

/// Raw handlers have no layout. Dispatch their workspace refusal through the site's error page.
pub fn missing_workspace(cx: &Cx) -> topcoat::Error {
    rewrite(links::missing_workspace(cx), Body::empty())
        .method(Method::GET)
        .into()
}

/// Settings forms can name a workspace in the body as well as in the path.
pub fn workspace_form_error(cx: &Cx, error: Error) -> topcoat::Error {
    match error {
        Error::NotFound => missing_workspace(cx),
        other => form_error(cx, other, &[]),
    }
}

/// A form's action failed. A refusal the person can act on goes back to the
/// page, at the same URL, with the message and what they typed, shown with
/// the form as a whole; a stranger gets a 404; anything else is a 500.
pub fn form_error(cx: &Cx, e: Error, typed: &[(&str, &str)]) -> topcoat::Error {
    refused(cx, e, links::here(cx), None, typed)
}

/// As [`form_error`], answered at `path`: the page of what the form named,
/// wherever it was posted from. When that is not there, the page says so, as
/// it does to anyone who opens it.
pub fn form_error_to(cx: &Cx, e: Error, path: String, typed: &[(&str, &str)]) -> topcoat::Error {
    if e != Error::NotFound {
        return refused(cx, e, path, None, typed);
    }
    tracing::debug!(kind = e.kind(), "a form was refused");
    rewrite(path, Body::empty()).method(Method::GET).into()
}

/// As [`form_error`], for a refusal about one `field`, shown under it.
pub fn field_error(cx: &Cx, e: Error, field: &'static str, value: &str) -> topcoat::Error {
    field_error_to(cx, e, links::here(cx), field, value)
}

/// [`field_error`], keeping the rest of what was typed (`typed` holds the
/// field's own value too).
pub fn field_error_with(
    cx: &Cx,
    e: Error,
    field: &'static str,
    typed: &[(&str, &str)],
) -> topcoat::Error {
    refused(cx, e, links::here(cx), Some(field), typed)
}

/// A field on a page whose form posts elsewhere, such as the assistant's question.
pub fn field_error_to(
    cx: &Cx,
    e: Error,
    path: String,
    field: &'static str,
    value: &str,
) -> topcoat::Error {
    refused(cx, e, path, Some(field), &[(field, value)])
}

fn refused(
    cx: &Cx,
    e: Error,
    path: String,
    field: Option<&'static str>,
    typed: &[(&str, &str)],
) -> topcoat::Error {
    // The kind only: a refusal's message may quote a name.
    tracing::debug!(kind = e.kind(), "a form was refused");
    match e {
        Error::NotFound => not_found().into(),
        Error::Internal => internal_server_error(e).into(),
        Error::Unauthenticated => to_sign_in(cx),
        refusal => back_to(
            path,
            Notice::Rejected {
                message: refusal.to_string(),
                field,
                typed: typed
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect(),
            },
        ),
    }
}

/// Show the page this form was posted from again, with `notice`, without a
/// round trip: the POST is re-dispatched as a GET to the same URL, its query
/// included, so a panel the form was in (`?create=…`) is open again.
pub fn back(cx: &Cx, notice: Notice) -> topcoat::Error {
    back_to(links::here(cx), notice)
}

/// As [`back`], to another page: one whose form posts elsewhere (the
/// assistant's window, on any page).
fn back_to(path: String, notice: Notice) -> topcoat::Error {
    rewrite(path, Body::empty())
        .method(Method::GET)
        .with(notice)
        .into()
}
