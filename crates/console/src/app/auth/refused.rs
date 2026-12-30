//! `/auth/refused`: a sign-in that ended with no session. Why, in a sentence
//! the callback left, and the way back in, which waits for a press.

use topcoat::{
    Result,
    context::Cx,
    metadata::Metadata,
    router::page,
    view::{View, view},
};

use crate::{
    components::{BUTTON, message_page},
    links,
    notice::take_flash,
};

#[page(with(Metadata::new().title("Sign-in didn't complete · Telmoni")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let why =
        take_flash(cx).unwrap_or_else(|| "The sign-in didn't complete. Try again.".to_owned());
    Ok(view! {
        message_page(
            title: "Sign-in didn't complete",
            text: why,
            <p><a href=(links::login_plain(cx)) class=(BUTTON)>"Try again"</a></p>
        )
    })
}
