//! `/invite/{token}`: what an invitation offers, and the button to accept it.

use telmoni_types::dto::InviteState;
use topcoat::{
    Result,
    context::Cx,
    metadata::Metadata,
    router::{
        error::{SeeOther, see_other},
        module_param, page, route,
    },
    view::{View, class, view},
};

use crate::{
    components::{BUTTON, CARD, page_header},
    guard::{auth, form_error, page_error, require_me},
    links,
    notice::form_notice,
};

module_param!(pub token);

#[page(with(Metadata::new().title("Invitation · Telmoni")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let invite = auth(cx)
        .invite_preview(me.id, token(cx))
        .await
        .map_err(page_error)?;
    let workspace_href = links::workspace(cx, invite.workspace_id);
    Ok(view! {
        page_header(title: "Invitation")
        <section
            class=(class!(CARD, "flex flex-col items-start gap-gutter p-gutter text-sm"))
        >
            match invite.state {
                InviteState::AlreadyMember => {
                    <p>
                        "You already belong to "
                        <bdi>(&invite.workspace_name)</bdi>
                        "."
                    </p>
                    <a (links::nav(cx, workspace_href)) class=(BUTTON)>
                        "Go to "
                        <bdi>(&invite.workspace_name)</bdi>
                    </a>
                }
                InviteState::Used => {
                    <p>"This invitation has already been used. Ask for a new one."</p>
                }
                InviteState::Expired => {
                    <p>"This invitation has expired. Ask for a new one."</p>
                }
                InviteState::Open => {
                    <p>
                        "You've been invited to join "
                        <strong class="font-medium">
                            <bdi>(&invite.workspace_name)</bdi>
                        </strong>
                        " as "
                        (invite.role.as_str())
                        "."
                    </p>
                    <form method="post">
                        <button type="submit" class=(BUTTON)>"Accept and join"</button>
                    </form>
                    form_notice()
                }
            }
        </section>
    })
}

/// Join, then go to the workspace.
#[route(POST)]
async fn accept(cx: &Cx) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    let workspace = auth(cx)
        .accept_invite(me.id, token(cx))
        .await
        .map_err(|e| form_error(cx, e, &[]))?;
    Ok(see_other(links::workspace(cx, workspace)))
}
