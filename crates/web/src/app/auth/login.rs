pub(crate) use telmoni_auth::session::SignInStep as Step;
use telmoni_auth_provider::Screen;
use topcoat::{
    Result,
    context::Cx,
    router::{
        error::{see_other, service_unavailable, too_many_requests},
        header::{CACHE_CONTROL, HeaderValue},
        query_params, request,
        response::{IntoResponse, Response},
        route,
    },
};

use super::{Began, remember_attempt};
use crate::guard::{NO_STORE, auth};

#[query_params(error = bad_request)]
struct LoginQuery {
    return_to: Option<String>,
    email: Option<String>,
    /// Sign in again even while signed in: a fresh session before this one
    /// ends.
    again: Option<bool>,
}

pub(crate) async fn retry_after(
    cx: &Cx,
    step: Step,
) -> std::result::Result<Option<u64>, telmoni_types::Error> {
    auth(cx)
        .sign_in_retry_after(step, request::client_ip(cx))
        .await
}

pub(super) fn no_store(cx: &Cx, response: impl IntoResponse) -> Result<Response> {
    let mut response = response.into_response(cx)?;
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static(NO_STORE));
    Ok(response)
}

/// Start a sign-in: remember the attempt, send the browser to the provider.
#[route(GET)]
pub async fn login(cx: &Cx) -> Result<Response> {
    begin(cx, Screen::SignIn).await
}

/// Remember the attempt, then send the browser to the provider's `screen`.
pub(super) async fn begin(cx: &Cx, screen: Screen) -> Result<Response> {
    let query = query_params::<LoginQuery>(cx)?;
    if query.again != Some(true) && crate::guard::me(cx).await?.is_some() {
        return no_store(
            cx,
            see_other(
                query
                    .return_to
                    .as_deref()
                    .and_then(telmoni_auth::session::safe_return_to)
                    .unwrap_or_else(|| crate::links::home(cx)),
            ),
        );
    }
    match retry_after(cx, Step::Start).await {
        Ok(Some(retry)) => return no_store(cx, too_many_requests(retry)),
        Ok(None) => {}
        Err(_) => return no_store(cx, service_unavailable(60)),
    }
    let email = query.email.as_deref().filter(|_| screen == Screen::SignUp);
    let started = match auth(cx).begin_login(screen, email).await {
        Ok(started) => started,
        Err(e) => {
            tracing::warn!(
                event = "auth.sign_in.unavailable",
                kind = e.kind(),
                "sign-in could not start; asked to retry in a minute"
            );
            return no_store(cx, service_unavailable(60));
        }
    };
    remember_attempt(cx, Began::value(&started.state, query.return_to.as_deref()));
    no_store(cx, see_other(started.url))
}
