//! `/cli/v1`: the `telmoni` command's lane. The CLI signs in by RFC 8628's
//! device flow, approved on the device page, then acts as its person with
//! the session's bearer token alone: no cookie counts here.

use std::time::Instant;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use telmoni_auth::{
    service::{DevicePoll, SignedIn},
    session::show_user_code,
};
use telmoni_types::{Error, PersonId, WorkspaceId};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        Body, HeaderValue, StatusCode,
        content::Json,
        error::bad_request,
        header,
        request::{client_ip, headers},
        response::{IntoResponse, Response},
        route, to_bytes,
    },
};

use super::auth::login::{SignInLimits, Step};
use crate::{
    guard::{NO_STORE, auth, location, single_header, user_agent},
    links,
};

/// The most a poll's body may hold: a device code, escaped.
const POLL_LIMIT: usize = 1024;
/// A workspace that is not there, and one the person is not in, alike.
const NO_SUCH_WORKSPACE: &str = "No such workspace, or you are not a member of it.";

#[derive(Serialize)]
struct Refusal<'a> {
    error: &'a str,
}

/// The one bearer credential the request carries; none when it carries
/// another scheme, or more than one `Authorization` header.
fn bearer(cx: &Cx) -> Option<&str> {
    single_header(headers(cx), header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer"))
        .map(|(_, secret)| secret)
}

/// `body` as JSON with `status`, as every answer here is sent.
fn answer(cx: &Cx, status: StatusCode, body: impl Serialize) -> Result<Response> {
    let mut response = (status, Json(body)).into_response(cx)?;
    machine_headers(&mut response);
    Ok(response)
}

/// What every answer to a machine carries: never cached, sniffed or indexed.
fn machine_headers(response: &mut Response) {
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

/// Decode only JSON objects within the lane's body limit.
async fn json_object<T: DeserializeOwned>(body: Body, limit: usize) -> Result<T> {
    let bytes = to_bytes(body, limit).await?;
    // Serde also accepts a struct's fields as a positional JSON array.
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(bad_request("Expected a JSON object.").into());
    }
    Json::<T>::from_bytes(&bytes).map(|Json(value)| value)
}

/// A refusal in words, or in RFC 8628's codes.
fn refuse(cx: &Cx, status: StatusCode, error: &str) -> Result<Response> {
    answer(cx, status, Refusal { error })
}

/// Our own failure: its cause is logged where it arose.
fn failed(cx: &Cx) -> Result<Response> {
    refused(cx, Error::Internal)
}

/// The bearer's live CLI session; `Unauthenticated` without one.
async fn signed_in(cx: &Cx) -> std::result::Result<SignedIn, Error> {
    let session = match bearer(cx) {
        Some(secret) => auth(cx).cli_session(secret).await?,
        None => None,
    };
    session.ok_or(Error::Unauthenticated)
}

/// A refusal as `{"error": …}` with its status: the lane's own words when no
/// session opens it or what it names is not there, the service's otherwise.
fn refused(cx: &Cx, error: Error) -> Result<Response> {
    let (status, message) = match &error {
        Error::Unauthenticated => (StatusCode::UNAUTHORIZED, "A valid CLI session is required."),
        Error::Forbidden(reason) => (StatusCode::FORBIDDEN, reason.as_str()),
        Error::NotFound => (StatusCode::NOT_FOUND, NO_SUCH_WORKSPACE),
        Error::Conflict(message) => (StatusCode::CONFLICT, message.as_str()),
        Error::Invalid(message) => (StatusCode::UNPROCESSABLE_ENTITY, message.as_str()),
        Error::Internal => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "The request could not be completed.",
        ),
    };
    let mut response = refuse(cx, status, message)?;
    if status == StatusCode::UNAUTHORIZED {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    Ok(response)
}

#[derive(Serialize)]
struct Started<'a> {
    device_code: &'a str,
    user_code: &'a str,
    verification_uri: String,
    verification_uri_complete: String,
    expires_in: i32,
    interval: i32,
}

/// Starts a sign-in. Its body is never read; its `User-Agent` names the
/// client on the device page and in the sessions list.
#[route(POST "./v1/device")]
pub async fn device(cx: &Cx) -> Result<Response> {
    if let Some(retry) =
        context::<SignInLimits>(cx).retry_after(Step::Device, client_ip(cx), Instant::now())?
    {
        let mut response = refuse(
            cx,
            StatusCode::TOO_MANY_REQUESTS,
            "Too many sign-ins from this network. Try again in a minute.",
        )?;
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(retry));
        return Ok(response);
    }
    let started = match auth(cx).start_device_sign_in(user_agent(cx)).await {
        Ok(started) => started,
        Err(Error::Conflict(reason)) => {
            return refuse(cx, StatusCode::TOO_MANY_REQUESTS, &reason);
        }
        Err(_) => return failed(cx),
    };
    let user_code = show_user_code(&started.user_code);
    answer(
        cx,
        StatusCode::OK,
        Started {
            device_code: &started.device_code,
            user_code: &user_code,
            verification_uri: links::device_absolute(cx),
            verification_uri_complete: links::device_code_absolute(cx, &user_code),
            expires_in: started.expires_in,
            interval: started.interval,
        },
    )
}

/// What a poll sends. Any other body names no sign-in.
#[derive(Deserialize, Default)]
struct Poll {
    #[serde(default)]
    device_code: String,
}

#[derive(Serialize)]
struct Token<'a> {
    access_token: &'a str,
    token_type: &'static str,
    expires_in: i64,
}

/// The CLI's poll: the session's token, once, after the person approved it;
/// until then, or instead, RFC 8628's reason as a 400.
#[route(POST "./v1/token")]
pub async fn token(cx: &Cx, body: Body) -> Result<Response> {
    let poll: Poll = json_object(body, POLL_LIMIT).await.unwrap_or_default();
    let reason = match auth(cx)
        .poll_device_sign_in(&poll.device_code, location(cx).as_deref())
        .await
    {
        Ok(DevicePoll::SignedIn(session, expires_in)) => {
            return answer(
                cx,
                StatusCode::OK,
                Token {
                    access_token: session.secret(),
                    token_type: "Bearer",
                    expires_in,
                },
            );
        }
        Ok(DevicePoll::Pending) => "authorization_pending",
        Ok(DevicePoll::SlowDown) => "slow_down",
        Ok(DevicePoll::Denied) => "access_denied",
        Ok(DevicePoll::Expired) => "expired_token",
        Ok(DevicePoll::Unknown) => "invalid_grant",
        Err(_) => return failed(cx),
    };
    refuse(cx, StatusCode::BAD_REQUEST, reason)
}

/// Who the session signs in, by the same name fields as the console's.
#[derive(Serialize)]
struct Person<'a> {
    id: PersonId,
    email: Option<&'a str>,
    /// The provider's name for them.
    name: Option<&'a str>,
    /// The name they chose here, shown in place of the provider's.
    display_name: Option<&'a str>,
    expires_in: i64,
}

/// Who the bearer's CLI session signs in, and its seconds left.
#[route(GET "./v1/me")]
pub async fn me(cx: &Cx) -> Result<Response> {
    let session = match signed_in(cx).await {
        Ok(session) => session,
        Err(error) => return refused(cx, error),
    };
    let person = &session.me;
    answer(
        cx,
        StatusCode::OK,
        Person {
            id: person.id,
            email: person.email.as_deref(),
            name: person.name.as_deref(),
            display_name: person.display_name.as_deref(),
            expires_in: session.seconds_left,
        },
    )
}

/// Ends the bearer's CLI session: 204 whether there was one or not, so it
/// says nothing of which tokens exist.
#[route(POST "./v1/logout")]
pub async fn logout(cx: &Cx) -> Result<Response> {
    let ended = match bearer(cx) {
        Some(secret) => auth(cx).cli_logout(secret).await,
        None => Ok(()),
    };
    if ended.is_err() {
        return failed(cx);
    }
    let mut response = StatusCode::NO_CONTENT.into_response(cx)?;
    machine_headers(&mut response);
    Ok(response)
}

#[derive(Serialize)]
struct Workspaces<'a> {
    workspaces: Vec<Belonging<'a>>,
}

/// A workspace the person belongs to.
#[derive(Serialize)]
struct Belonging<'a> {
    id: WorkspaceId,
    name: &'a str,
}

/// The workspaces the bearer's person belongs to, whatever their role,
/// oldest membership first.
#[route(GET "./v1/workspaces")]
pub async fn workspaces(cx: &Cx) -> Result<Response> {
    let session = match signed_in(cx).await {
        Ok(session) => session,
        Err(error) => return refused(cx, error),
    };
    let found = match auth(cx).workspaces(session.me.id).await {
        Ok(found) => found,
        Err(error) => return refused(cx, error),
    };
    let workspaces = found
        .iter()
        .map(|workspace| Belonging {
            id: workspace.id,
            name: &workspace.name,
        })
        .collect();
    answer(cx, StatusCode::OK, Workspaces { workspaces })
}
