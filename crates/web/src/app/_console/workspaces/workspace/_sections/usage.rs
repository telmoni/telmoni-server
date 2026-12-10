//! `/workspaces/{workspace}/usage`: what the workspace holds, and what its
//! viewer owns beside what their plan allows. A self-hosted Telmoni sets no
//! caps.

use topcoat::{
    Result,
    context::Cx,
    router::page,
    view::{View, class, view},
};

use super::workspace;
use crate::{
    components::{CARD, LIST_ROWS, Section, page_header},
    guard::{auth, page_error, require_me},
};

/// One line: what it counts, how many, the cap, and a bar when there is one.
#[topcoat::view::component]
async fn meter(
    cx: &Cx,
    label: &'static str,
    used: usize,
    cap: Option<usize>,
    note: &'static str,
) -> Result<impl View> {
    // A cap of 0 is full from the start.
    let percent = cap.map(|c| (used * 100).checked_div(c).map_or(100, |p| p.min(100)));
    Ok(view! {
        <li class="flex flex-col gap-1.5 py-gutter text-sm">
            <div class="flex items-baseline justify-between gap-gutter">
                <span>(label)</span>
                <span class="tabular-nums">
                    (used)
                    match cap {
                        Some(c) => {
                            " of "
                            (c)
                        }
                        None => {
                            <span class="text-muted-foreground">" · no limit"</span>
                        }
                    }
                </span>
            </div>
            if let Some(p) = percent {
                <div
                    role="meter"
                    aria-label=(label)
                    aria-valuenow=(used)
                    aria-valuemin="0"
                    aria-valuemax=(cap.unwrap_or(0))
                    class="h-1.5 overflow-hidden rounded-full bg-secondary"
                >
                    <div
                        style=(format!("width: {p}%"))
                        class=(class!(
                            "h-full rounded-full",
                            "bg-destructive" if p >= 100 else "bg-action",
                        ))
                    ></div>
                </div>
            }
            <span class="text-xs text-muted-foreground">(note)</span>
        </li>
    })
}

#[page(with(Section("Usage")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let (_, usage) = auth(cx)
        .usage(me.id, *workspace(cx)?)
        .await
        .map_err(page_error)?;
    Ok(view! {
        page_header(title: "Usage")
        <ul class=(class!(CARD, LIST_ROWS))>
            meter(
                label: "Members",
                used: usage.members,
                cap: None,
                note: "Everyone in this workspace, its owner included."
            )
            meter(
                label: "Workspaces you own",
                used: usage.owned_workspaces,
                cap: usage.workspaces_cap,
                note: "Across Telmoni, your default one included."
            )
        </ul>
    })
}
