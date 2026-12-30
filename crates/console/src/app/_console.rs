//! The signed-in part of the site. Its layout puts every page in the console
//! shell: the sidebar's switcher and the rail for where the page stands,
//! which the workspace and settings layers mark on the way down. Search
//! engines are told to stay out.

pub mod device;
pub mod invite;
pub mod new;
pub mod oauth;
pub mod settings;
pub mod workspaces;

use topcoat::{
    Result,
    context::{Cx, try_context},
    metadata::{Metadata, Robots},
    router::{Slot, layout},
    view::{View, view},
};

use crate::{
    components::{Here, Place, console_shell},
    guard::{auth, require_me},
    links, load,
    notice::take_flash,
    pages::owner_link,
};

#[layout(with(Metadata::new().robots(Robots::new().index(false).follow(false))))]
async fn console(cx: &Cx, slot: Slot<'_>) -> Result<impl View> {
    let me = require_me(cx).await?;
    let here = here(cx, me.id).await;
    let restriction = match &here.workspace {
        Some(workspace) => auth(cx)
            .workspace_write_restriction(me.id, workspace.id)
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let owner_link = here
        .workspace
        .as_ref()
        .and_then(|workspace| owner_link(cx, workspace));
    // Taken here, before the view is built: its cookie is spent with it.
    let flashed = take_flash(cx);
    Ok(view! {
        console_shell(
            me: me,
            here: here,
            flashed: flashed,
            if let Some(reason) = restriction {
                <div
                    role="status"
                    class="mb-gutter bg-muted px-gutter py-gutter text-sm"
                >
                    (reason)
                    if let Some(link) = owner_link {
                        " "
                        <a (links::nav(cx, (link.href)(cx))) class="underline">
                            "Open "
                            (link.title)
                        </a>
                    }
                </div>
            }
            (slot)
        )
    })
}

/// What the frame shows. Never fails: a layout's error skips the error
/// boundary, so a lookup the visitor may not make leaves its part out and the
/// page raises the 404.
async fn here(cx: &Cx, person: telmoni_types::PersonId) -> Here {
    let workspaces = load::workspaces(cx).await.cloned().unwrap_or_default();
    let place = try_context::<Place>(cx).copied();
    let workspace = match place {
        Some(Place::Workspace) => load::workspace(cx).await.ok().cloned(),
        // The person's own pages keep the switcher on the workspace a
        // sign-in opens in.
        Some(Place::Settings) => match auth(cx).landing_workspace(person).await {
            Ok(Some(id)) => workspaces.iter().find(|o| o.id == id).cloned(),
            _ => None,
        },
        None => None,
    };
    Here {
        place,
        workspaces,
        workspace,
    }
}
