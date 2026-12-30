use telmoni_auth::session::SignInStep;
use telmoni_auth_provider::Screen;
use topcoat::{
    Result,
    context::Cx,
    router::{
        Body, RouteFuture,
        error::{see_other, service_unavailable, too_many_requests},
        header::{CACHE_CONTROL, HeaderValue},
        query_params,
        response::{IntoResponse, Response},
        route,
    },
};

use super::{Began, remember_attempt};
use telmoni_api::{
    request::{auth, retry_after},
    response::NO_STORE,
};

#[query_params(error = bad_request)]
struct LoginQuery {
    return_to: Option<String>,
    email: Option<String>,
    /// Sign in again even while signed in: a fresh session before this one
    /// ends.
    again: Option<bool>,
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
pub async fn sign_in(cx: &Cx) -> Result<Response> {
    begin(cx, Screen::SignIn).await
}

/// The same, on the provider's sign-up screen: a person's first sign-in
/// creates their account either way. The router has this route only where
/// people can sign themselves up.
pub(crate) fn sign_up(cx: &Cx, _: Body) -> RouteFuture<'_> {
    Box::pin(begin(cx, Screen::SignUp))
}

/// Remember the attempt, then send the browser to the provider's `screen`.
async fn begin(cx: &Cx, screen: Screen) -> Result<Response> {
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
    match retry_after(cx, SignInStep::Start).await {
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
