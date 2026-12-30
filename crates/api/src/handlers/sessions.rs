use serde::{Deserialize, Serialize};
use telmoni_auth::{
    service::DevicePoll,
    session::{BrowserSignIn, SignInStep, show_user_code},
};
use telmoni_types::{Error, PersonId, TokenHash, dto::Created};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        Body, HeaderValue, StatusCode, header,
        response::{IntoResponse, Response},
    },
};

use crate::{
    DeviceLinks,
    request::{
        auth, bearer, json_object, json_payload, location, require_session, retry_after, user_agent,
    },
    response::{api_error, device_error, machine_headers, machine_json},
};

/// The most a token request's body may hold: its codes, escaped.
const TOKEN_LIMIT: usize = 1024;

#[derive(Serialize)]
struct DeviceAuthorization<'a> {
    device_code: &'a str,
    user_code: &'a str,
    verification_uri: String,
    verification_uri_complete: String,
    expires_in: i32,
    interval: i32,
}

/// Starts a sign-in. Its body is never read; its `User-Agent` names the
/// client on the device page and in the sessions list.
pub(crate) async fn start_device_sign_in(cx: &Cx) -> Result<Response> {
    let Ok(retry) = retry_after(cx, SignInStep::Device).await else {
        return api_error(cx, Error::Internal);
    };
    if let Some(retry) = retry {
        let mut response = device_error(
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
            return device_error(cx, StatusCode::TOO_MANY_REQUESTS, &reason);
        }
        Err(_) => return api_error(cx, Error::Internal),
    };
    let user_code = show_user_code(&started.user_code);
    machine_json(
        cx,
        StatusCode::OK,
        DeviceAuthorization {
            device_code: &started.device_code,
            user_code: &user_code,
            verification_uri: (context::<DeviceLinks>(cx).device)(cx),
            verification_uri_complete: (context::<DeviceLinks>(cx).with_code)(cx, &user_code),
            expires_in: started.expires_in,
            interval: started.interval,
        },
    )
}

/// What a client that can open a browser on its own computer starts with.
#[derive(Deserialize)]
struct BrowserSignInRequest {
    port: u16,
    code_challenge: String,
    state: String,
}

#[derive(Serialize)]
struct BrowserAuthorization {
    authorization_uri: String,
}

/// Names the page a person approves the sign-in on. It stores nothing: the
/// address carries what was asked.
pub(crate) async fn start_browser_sign_in(cx: &Cx, body: Body) -> Result<Response> {
    let asked: BrowserSignInRequest = match json_payload(body).await {
        Ok(asked) => asked,
        Err(error) => return api_error(cx, error),
    };
    let Some(sign_in) = BrowserSignIn::new(asked.port, &asked.code_challenge, &asked.state) else {
        return api_error(
            cx,
            Error::Invalid(
                "Send a port from 1024, an S256 code_challenge and a state of 32 random bytes in base64url."
                    .into(),
            ),
        );
    };
    machine_json(
        cx,
        StatusCode::OK,
        BrowserAuthorization {
            authorization_uri: (context::<DeviceLinks>(cx).in_browser)(
                cx,
                &sign_in,
                user_agent(cx),
            ),
        },
    )
}

/// A device's poll, or the code a browser brought with its verifier. Any
/// other body names no sign-in.
#[derive(Deserialize, Default)]
#[serde(default)]
struct TokenRequest {
    device_code: String,
    code: String,
    code_verifier: String,
}

#[derive(Serialize)]
struct AccessToken<'a> {
    access_token: &'a str,
    token_type: &'static str,
    expires_in: i64,
}

fn access_token(cx: &Cx, session: &Created<TokenHash>, expires_in: i64) -> Result<Response> {
    machine_json(
        cx,
        StatusCode::OK,
        AccessToken {
            access_token: session.secret(),
            token_type: "Bearer",
            expires_in,
        },
    )
}

/// Return the token once after approval, or an OAuth or RFC 8628 polling error.
pub(crate) async fn exchange_token(cx: &Cx, body: Body) -> Result<Response> {
    let asked: TokenRequest = json_object(body, TOKEN_LIMIT).await.unwrap_or_default();
    let place = location(cx);
    if !asked.code.is_empty() {
        // One sign-in at a time: a body naming two is neither's.
        if !asked.device_code.is_empty() {
            return device_error(cx, StatusCode::BAD_REQUEST, "invalid_grant");
        }
        return match auth(cx)
            .redeem_cli_code(
                &asked.code,
                &asked.code_verifier,
                user_agent(cx),
                place.as_deref(),
            )
            .await
        {
            Ok(Some((session, expires_in))) => access_token(cx, &session, expires_in),
            Ok(None) => device_error(cx, StatusCode::BAD_REQUEST, "invalid_grant"),
            Err(_) => api_error(cx, Error::Internal),
        };
    }
    let reason = match auth(cx)
        .poll_device_sign_in(&asked.device_code, place.as_deref())
        .await
    {
        Ok(DevicePoll::SignedIn(session, expires_in)) => {
            return access_token(cx, &session, expires_in);
        }
        Ok(DevicePoll::Pending) => "authorization_pending",
        Ok(DevicePoll::SlowDown) => "slow_down",
        Ok(DevicePoll::Denied) => "access_denied",
        Ok(DevicePoll::Expired) => "expired_token",
        Ok(DevicePoll::Unknown) => "invalid_grant",
        Err(_) => return api_error(cx, Error::Internal),
    };
    device_error(cx, StatusCode::BAD_REQUEST, reason)
}

/// Who the session signs in, by the same name fields as the console's.
#[derive(Serialize)]
struct SessionInfo<'a> {
    id: PersonId,
    email: Option<&'a str>,
    /// The provider's name for them.
    name: Option<&'a str>,
    /// The name they chose here, shown in place of the provider's.
    display_name: Option<&'a str>,
    expires_in: i64,
}

/// The signed-in person and the session's remaining lifetime.
pub(crate) async fn get_session(cx: &Cx) -> Result<Response> {
    let session = match require_session(cx).await {
        Ok(session) => session,
        Err(error) => return api_error(cx, error),
    };
    let person = &session.me;
    machine_json(
        cx,
        StatusCode::OK,
        SessionInfo {
            id: person.id,
            email: person.email.as_deref(),
            name: person.name.as_deref(),
            display_name: person.display_name.as_deref(),
            expires_in: session.seconds_left,
        },
    )
}

/// Always return 204 on success so token validity stays private.
pub(crate) async fn end_session(cx: &Cx) -> Result<Response> {
    let ended = match bearer(cx) {
        Some(secret) => auth(cx).cli_logout(secret).await,
        None => Ok(()),
    };
    if ended.is_err() {
        return api_error(cx, Error::Internal);
    }
    let mut response = StatusCode::NO_CONTENT.into_response(cx)?;
    machine_headers(&mut response);
    Ok(response)
}
