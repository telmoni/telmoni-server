//! The workspace's pages, the rail's rows: its dashboard (here, at
//! `/workspaces/{workspace}`); its agents' memory, evaluations, clients and
//! guard; its members, audit log, usage and settings; and where the
//! assistant's window posts its forms.

pub mod audit_log;
pub mod clients;
pub mod evaluations;
pub mod guard;
pub mod members;
pub mod memory;
pub mod settings;
pub mod usage;

use telmoni_types::Role;
use topcoat::{
    Result,
    context::{Cx, try_context},
    metadata::Metadata,
    router::{Slot, content::Form, error::SeeOther, layout, page, route},
    view::{View, class, view},
};

use super::workspace;
use crate::{
    components::{CARD, Section, page_header, role_badge, utc_time},
    guard::{auth, page_error, require_me},
    load,
};

/// "{section} · {workspace} · Telmoni", from the workspace in the path
/// and the page's own [`Section`]. Never fails: titles render in `<head>`,
/// outside the error boundary, so a lookup the visitor may not make leaves
/// the default title and lets the page raise its 404.
async fn title(cx: &Cx) -> Result<Metadata> {
    let Ok(workspace) = load::workspace(cx).await else {
        return Ok(Metadata::new());
    };
    Ok(Metadata::new().title(match try_context::<Section>(cx) {
        None => format!("{} · Telmoni", workspace.name),
        Some(Section(section)) => format!("{section} · {} · Telmoni", workspace.name),
    }))
}

/// An agents' page whose work is not built yet: its [`Section`] as its
/// title, that it is not built, and what it will hold.
#[topcoat::view::component]
async fn not_built(cx: &Cx, holds: &'static str) -> Result<impl View> {
    let title = try_context::<Section>(cx).map_or("", |section| section.0);
    Ok(view! {
        page_header(title: title)
        <div class=(class!(CARD, "flex flex-col gap-1 px-gutter py-gutter text-sm"))>
            <p>"Nothing here yet."</p>
            <p class="text-muted-foreground">(holds)</p>
        </div>
    })
}

/// Titles every page of the workspace's own.
#[layout(with(Metadata::from_fn(title)))]
async fn titled(cx: &Cx, slot: Slot<'_>) -> Result<impl View> {
    Ok(view! { (slot) })
}

/// The assistant window's forms without JavaScript (`crate::assistant`).
#[route(POST)]
pub async fn assistant(cx: &Cx, Form(change): Form<crate::assistant::Change>) -> Result<SeeOther> {
    crate::assistant::change(cx, change).await
}

/// `/workspaces/{workspace}`: what the workspace is, whose it is and when it
/// was made.
#[page]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let (workspace, detail) = auth(cx)
        .workspace_detail(me.id, *workspace(cx)?)
        .await
        .map_err(page_error)?;
    // Said to its owner alone: to everyone else it is a workspace like any.
    let default = workspace.is_default && workspace.role == Role::Owner;
    Ok(view! {
        page_header(title: &workspace.name)
        <dl
            class=(class!(
                CARD,
                "grid grid-cols-[auto_1fr] gap-x-6 gap-y-3 p-gutter text-sm",
            ))
        >
            <dt class="text-muted-foreground">"Owner"</dt>
            <dd><bdi>(&detail.owner)</bdi></dd>
            <dt class="text-muted-foreground">"Your role"</dt>
            <dd>role_badge(role: workspace.role)</dd>
            <dt class="text-muted-foreground">"Created"</dt>
            <dd>utc_time(at: &detail.created_at, date_only: true)</dd>
            if default {
                <dt class="text-muted-foreground">"Default"</dt>
                <dd>"Made with your account, and deleted only with it."</dd>
            }
        </dl>
    })
}
