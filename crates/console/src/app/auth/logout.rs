use topcoat::{
    Result,
    context::Cx,
    metadata::Metadata,
    router::{
        error::{SeeOther, internal_server_error},
        page, route,
    },
    session,
    view::{View, view},
};

use crate::{
    components::{BUTTON, SECONDARY_BUTTON, isolate, message_page},
    guard::{auth, current_session, me, signed_out},
    links,
    notice::take_flash,
};

/// A link to sign out lands here: the sign-out itself is the button's POST.
/// Somebody not signed in is sent home.
#[page(with(Metadata::new().title("Sign out · Telmoni")))]
pub async fn confirm(cx: &Cx) -> Result<impl View> {
    let Some(me) = me(cx).await? else {
        return Err(topcoat::router::error::redirect(links::root(cx)).into());
    };
    let flashed = take_flash(cx);
    Ok(view! {
        message_page(
            title: "Sign out?",
            text: format!("You're signed in as {}.", isolate(&me.label)),
            flashed: flashed,
            <form
                method="post"
                class="auth-actions flex flex-wrap items-center gap-gutter"
            >
                <button type="submit" class=(BUTTON)>"Sign out"</button>
                <a href=(links::home(cx)) class=(SECONDARY_BUTTON)>"Stay signed in"</a>
            </form>
        )
    })
}

/// POST only: a link or an image elsewhere must not be able to sign you out.
/// Ends our session; when it stood on a session of the provider's,
/// the browser goes through the provider's sign-out too, so the next sign-in
/// asks again instead of passing straight through.
#[route(POST)]
pub async fn logout(cx: &Cx) -> Result<SeeOther> {
    // Ended before the cookie goes, so a failure leaves a way to try again.
    let provider_session = match current_session(cx).await? {
        Some(hash) => auth(cx).logout(hash).await.map_err(internal_server_error)?,
        None => None,
    };
    session::stop(cx).await?;
    Ok(signed_out(cx, provider_session))
}
