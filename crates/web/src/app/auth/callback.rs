use telmoni_types::TokenHash;
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        error::{internal_server_error, see_other, too_many_requests},
        query_params, request,
        response::Response,
        route,
    },
    session,
};

use super::{
    Began,
    login::{SignInLimits, Step, no_store},
    take_attempt,
};
use crate::{
    guard::{self, auth},
    links,
    notice::flash,
};

#[query_params(error = bad_request)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// Only recognized authorization errors (OAuth 2.0's, then OpenID Connect
/// Core's) may reach the log verbatim.
fn oauth_code(error: &str) -> &str {
    match error {
        "invalid_request"
        | "unauthorized_client"
        | "access_denied"
        | "unsupported_response_type"
        | "invalid_scope"
        | "server_error"
        | "temporarily_unavailable"
        | "interaction_required"
        | "login_required"
        | "account_selection_required"
        | "consent_required"
        | "invalid_request_uri"
        | "invalid_request_object"
        | "request_not_supported"
        | "request_uri_not_supported"
        | "registration_not_supported" => error,
        _ => "unrecognized OAuth error",
    }
}

/// A sign-in that ended with no session: to the page that says why (in a
/// one-time cookie, never the URL) and offers the way back in.
fn refused(cx: &Cx, why: &str) -> Result<Response> {
    flash(cx, why);
    no_store(cx, see_other(links::refused(cx)))
}

/// A refusal is the person's to read; any other failure is ours.
fn turned_away(cx: &Cx, error: telmoni_types::Error) -> Result<Response> {
    match error {
        telmoni_types::Error::Forbidden(why) => refused(cx, &why),
        other => Err(internal_server_error(other).into()),
    }
}

/// On to where the person was going, or home.
fn sent_on(cx: &Cx, began: Began, state: &str) -> Result<Response> {
    no_store(
        cx,
        see_other(began.destination(state).unwrap_or_else(|| links::home(cx))),
    )
}

/// The provider sends the person back here with a code to trade.
#[route(GET)]
pub async fn callback(cx: &Cx) -> Result<Response> {
    let query = query_params::<CallbackQuery>(cx)?;
    // No code is exchanged unless this browser started the matching attempt:
    // `Auth` compares the cookie's state with the callback's. The cookie is
    // spent either way.
    let Some(began) = take_attempt(cx) else {
        tracing::debug!("a sign-in callback with no attempt in this browser: sent on");
        let destination = if crate::guard::me(cx).await?.is_some() {
            links::home(cx)
        } else {
            links::login(cx, &links::home(cx))
        };
        return no_store(cx, see_other(destination));
    };
    let auth = auth(cx);
    let state = query.state.as_deref().unwrap_or_default();
    let Some(code) = &query.code else {
        if let Some(error) = &query.error {
            tracing::info!(
                event = "auth.sign_in.provider_error",
                code = oauth_code(error),
                "the provider returned an error"
            );
        }
        if let Err(error) = auth.cancel_login(&began.state, state).await {
            return turned_away(cx, error);
        }
        if crate::guard::me(cx).await?.is_some() {
            return sent_on(cx, began, state);
        }
        return refused(cx, "The sign-in was cancelled, or the provider refused it.");
    };
    if let Some(retry) = context::<SignInLimits>(cx).retry_after(
        Step::Callback,
        request::client_ip(cx),
        std::time::Instant::now(),
    )? {
        return no_store(cx, too_many_requests(retry));
    }
    let admitted = match auth.finish_login(&began.state, state, code.clone()).await {
        Ok(admitted) => admitted,
        Err(error) => return turned_away(cx, error),
    };
    let person = admitted.person;
    // The console retries initialization if this attempt cannot provision yet.
    if let Err(e) = auth.initialize_person(person).await {
        tracing::warn!(
            event = "auth.console_initialization_deferred",
            kind = e.kind(),
            person_id = %person,
            "sign-in console initialization will be retried"
        );
    }
    let user_agent = guard::user_agent(cx);
    // A fresh token every sign-in, so no one can fix a session in advance.
    let session = session::start(cx).await?;
    auth.record_session(
        person,
        TokenHash::from(*session.token_hash),
        session.expires_at,
        admitted.provider_session.as_deref(),
        user_agent,
        crate::guard::location(cx).as_deref(),
    )
    .await
    .map_err(internal_server_error)?;
    tracing::debug!(person_id = %person, "session started");
    sent_on(cx, began, state)
}

#[cfg(test)]
mod tests {
    use super::oauth_code;

    /// Arbitrary lowercase words are no safer to log than other supplied text.
    #[test]
    fn only_a_code_is_logged_as_given() {
        assert_eq!(oauth_code("access_denied"), "access_denied");
        assert_eq!(oauth_code("login_required"), "login_required");
        for crafted in [
            "",
            "x\nERROR forged line",
            "ada@example.com",
            "Access_Denied",
            "alice",
            "synthetic_token_marker",
            &"a".repeat(65),
        ] {
            assert_eq!(
                oauth_code(crafted),
                "unrecognized OAuth error",
                "{crafted:?}"
            );
        }
    }
}
