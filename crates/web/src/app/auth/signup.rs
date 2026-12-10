use telmoni_auth_provider::Screen;
use topcoat::{
    Result,
    context::Cx,
    router::{response::Response, route},
};

/// Sign-in that opens on the provider's sign-up screen where it has one. A person's first sign-in creates their account either
/// way, so this is a different first screen, not a different flow.
#[route(GET)]
pub async fn signup(cx: &Cx) -> Result<Response> {
    super::login::begin(cx, Screen::SignUp).await
}
