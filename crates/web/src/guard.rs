//! Who is asking, and turning the service's answers into responses.

use serde::de::DeserializeOwned;
use telmoni_auth::{Auth, service::SignedIn};
use telmoni_types::{Error, PersonId, TokenHash, dto::Me};
use topcoat::{
    Result,
    context::{Cx, context, memoize},
    cookie::{Cookies, SameSite, cookies},
    router::{
        Body, HeaderMap, HeaderValue, Method,
        content::Json,
        error::{
            SeeOther, bad_request, internal_server_error, not_found, redirect, rewrite, see_other,
        },
        header, request,
        response::{Response, response_headers},
        to_bytes,
    },
    session,
};

use crate::{links, notice::Notice};

/// The auth service, put on the router at startup.
pub fn auth(cx: &Cx) -> &Auth {
    context::<Auth>(cx)
}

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

/// Where this request comes from, as a trusted proxy names the place; none
/// when no proxy is trusted.
pub fn location(cx: &Cx) -> Option<String> {
    context::<crate::Locations>(cx).place(request::headers(cx))
}

/// A header's one value; none when it is missing or sent more than once,
/// since which copy counts is not ours to guess.
pub fn single_header(headers: &HeaderMap, name: impl header::AsHeaderName) -> Option<&HeaderValue> {
    let mut values = headers.get_all(name).iter();
    values.next().filter(|_| values.next().is_none())
}

/// The one bearer credential the request carries; none when it carries
/// another scheme, or more than one `Authorization` header.
pub fn bearer(cx: &Cx) -> Option<&str> {
    single_header(request::headers(cx), header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer"))
        .map(|(_, secret)| secret)
}

/// What every answer to a machine carries: never cached, sniffed or indexed.
pub fn machine_headers(response: &mut Response) {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(NO_STORE));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
}

/// A machine's JSON object, within its lane's body limit.
pub async fn json_object<T: DeserializeOwned>(body: Body, limit: usize) -> Result<T> {
    let bytes = to_bytes(body, limit).await?;
    // Serde also accepts a struct's fields as a positional JSON array.
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(bad_request("Expected a JSON object.").into());
    }
    Json::<T>::from_bytes(&bytes).map(|Json(value)| value)
}

/// The name the client gives itself, if it sent one as text.
pub fn user_agent(cx: &Cx) -> Option<&str> {
    request::headers(cx)
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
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

/// Home after signing out, through the provider's sign-out when this browser
/// stood on one of its sessions, so the next sign-in asks again.
pub fn signed_out(cx: &Cx, provider_session: Option<String>) -> SeeOther {
    let through =
        provider_session.and_then(|s| auth(cx).provider_logout_url(&s, &links::home_absolute(cx)));
    see_other(through.unwrap_or_else(|| links::home(cx)))
}

/// How a response that must never be kept is cached: not at all.
pub const NO_STORE: &str = "no-store, max-age=0";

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
        Error::NotFound | Error::Forbidden(_) => not_found().into(),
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
pub fn back_to(path: String, notice: Notice) -> topcoat::Error {
    rewrite(path, Body::empty())
        .method(Method::GET)
        .with(notice)
        .into()
}
