//! The signed-in shell with a full-height rail, page and floating assistant.

use std::sync::Arc;

use telmoni_types::dto::{Me, WorkspaceSummary};
use topcoat::{
    Result,
    context::Cx,
    icon::icon,
    runtime::{Event, signal},
    view::{Child, View, attributes, class, component, view},
};

use super::{
    assistant_window::assistant_window,
    brand::{mark, wordmark},
    header::{CONSOLE_ICON_BUTTON, search},
    icons::{BOT, LIST_INDENT_DECREASE, LIST_INDENT_INCREASE},
    panel::{create_panel, creating},
    preferences::{LetterKeys, Nav},
    rail::{RailItem, rail, rail_items},
};
use crate::{
    app::preferences::remember_preference,
    assistant,
    guard::signed_in,
    links::{self},
    notice::toast,
};

/// What the console's frame shows: the switcher's list and where you are.
pub struct Here {
    /// The place a layer marked; `None` off them.
    pub place: Option<Place>,
    pub workspaces: Arc<[WorkspaceSummary]>,
    pub workspace: Option<WorkspaceSummary>,
}

/// Where a console page stands. The workspace and settings layers add it
/// on the way down; the console layout reads it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place {
    Workspace,
    /// The person's own settings.
    Settings,
}

/// The section a console page shows, declared on the page (`with(…)`) for
/// its title to name.
pub struct Section(pub &'static str);

// Hovering the rail's label also hovers its button. Only the inner span tracks the pointer.
#[component]
async fn navigation_mark(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <span class=(class!(CONSOLE_ICON_BUTTON, "group/mark"))>
            mark(
                class: "h-6 w-auto group-hover/mark:hidden group-focus-visible/toggle:hidden"
            )
            <span
                class="hidden group-hover/mark:block group-focus-visible/toggle:block"
            >
                icon(
                    data: LIST_INDENT_INCREASE,
                    attrs: attributes! {
                        class="size-icon group-aria-expanded/toggle:hidden max-md:group-has-[#console-sidebar:popover-open]/console:hidden"
                    }
                )
                icon(
                    data: LIST_INDENT_DECREASE,
                    attrs: attributes! {
                        class="hidden size-icon group-aria-expanded/toggle:block max-md:group-has-[#console-sidebar:popover-open]/console:block"
                    }
                )
            </span>
        </span>
    })
}

/// The rail collapses to icons on desktop and opens as a drawer on phones.
#[component]
pub async fn console_shell(
    cx: &Cx,
    me: &Me,
    here: Here,
    flashed: Option<String>,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    let initial = Nav::saved(cx) == Nav::Collapsed;
    let collapsed = signal(cx, move || initial);
    let here_path = links::here(cx);
    let (nav, collapse, expand) = (Nav::FIELD, Nav::Collapsed.as_str(), Nav::Expanded.as_str());
    // The corner button and the window share the state set by `?assistant=`.
    let page_path = links::here_without_panel(cx);
    let open_at_first = assistant::opened(cx).is_some();
    let open = signal(cx, move || open_at_first);
    let sections = rail_items(cx, &here);
    let rail: Vec<RailItem> = sections.iter().flat_map(|s| s.items.clone()).collect();
    let creating = creating(cx, &here);
    let session_left = signed_in(cx).await?.as_ref().map(|s| s.seconds_left);
    let console_path = links::home(cx);
    let home = here
        .workspace
        .as_ref()
        .map_or_else(|| console_path.clone(), |o| links::workspace(cx, o.id));
    Ok(view! {
        <div
            class="group/console theme-console flex h-svh"
            :data-collapsed=$(if collapsed.get() { "true" } else { "false" })
        >
            <a
                href="#console-main"
                class="sr-only z-[60] rounded-sm bg-background px-3 py-2 text-sm focus:not-sr-only focus:absolute focus:top-gutter focus:left-gutter focus:outline-2"
            >
                "Skip to content"
            </a>
            rail(
                sections: &sections,
                here: &here,
                me: me,
                console_path: &console_path,
                <div class="mx-gutter mt-head flex shrink-0 items-center gap-3">
                    // Without a script, a form that saves the choice and comes
                    // back; with one, the rail moves at once.
                    <form
                        method="post"
                        action=(links::preferences(cx))
                        class="hidden md:flex"
                    >
                        <input type="hidden" name="return_to" value=(&here_path)>
                        <button
                            id="sidebar-toggle"
                            type="submit"
                            name=(nav)
                            value=(if initial { expand } else { collapse })
                            aria-controls="console-sidebar"
                            :aria-expanded=$(if collapsed.get() {
                                "false"
                            } else {
                                "true"
                            })
                            :aria-label=$(if collapsed.get() {
                                "Expand navigation"
                            } else {
                                "Collapse navigation"
                            })
                            :title=$(if collapsed.get() {
                                "Open sidebar"
                            } else {
                                "Close sidebar"
                            })
                            @click=$(async |e: Event| {
                                e.prevent_default();
                                collapsed.toggle();
                                remember_preference(
                                    nav.to_owned(),
                                    if collapsed.get() {
                                        collapse.to_owned()
                                    } else {
                                        expand.to_owned()
                                    },
                                ).await;
                            })
                            class="group/toggle rounded-sm"
                        >
                            navigation_mark()
                        </button>
                    </form>
                    <button
                        type="button"
                        aria-label="Close navigation"
                        aria-controls="console-sidebar"
                        popovertarget="console-sidebar"
                        popovertargetaction="hide"
                        class="group/toggle rounded-sm md:hidden"
                    >
                        navigation_mark()
                    </button>
                    <a
                        (links::brand_home(cx, home))
                        aria-label="Telmoni"
                        class="flex h-control items-center hover:text-muted-foreground md:group-data-[collapsed=true]/console:hidden"
                    >
                        wordmark()
                    </a>
                </div>
            )
            <div class="console-content relative flex min-h-0 min-w-0 flex-1">
                // Focus stops clear of the floating Assistant.
                <div
                    data-page=(links::page(cx))
                    class="page-scroll relative min-h-0 min-w-0 flex-1 overflow-y-auto"
                >
                    // On a phone the mark toggles the native drawer.
                    <button
                        type="button"
                        aria-label="Open navigation"
                        aria-controls="console-sidebar"
                        popovertarget="console-sidebar"
                        class="group/toggle fixed top-head left-edge z-40 rounded-sm bg-background md:hidden"
                    >
                        navigation_mark()
                    </button>
                    // Without a script, a form that opens the page again with
                    // the window; with one, the window opens at once (⌘J too).
                    <form
                        method="get"
                        action=(&page_path)
                        class="fixed top-head right-edge z-40 flex"
                    >
                        <button
                            type="submit"
                            name=((!open_at_first).then_some("assistant"))
                            value=((!open_at_first).then_some("new"))
                            data-assistant-toggle=""
                            aria-controls="assistant-window"
                            :aria-expanded=$(if open.get() { "true" } else { "false" })
                            aria-keyshortcuts="Meta+J Control+J"
                            aria-label="Assistant"
                            title="Assistant (⌘J / Ctrl J)"
                            @click=$(|e: Event| {
                                e.prevent_default();
                                open.toggle();
                            })
                            class=(class!(
                                CONSOLE_ICON_BUTTON,
                                "bg-card shadow-surface aria-expanded:bg-sidebar-accent aria-expanded:text-foreground aria-expanded:hover:bg-sidebar-accent",
                            ))
                        >
                            icon(
                                data: BOT,
                                attrs: attributes! { class="size-icon shrink-0" }
                            )
                        </button>
                    </form>
                    <main
                        id="console-main"
                        tabindex="-1"
                        inert=(creating.is_some())
                        class="flex w-full min-w-0 page-column flex-col p-edge pt-head outline-none"
                    >
                        (child)
                    </main>
                </div>
                create_panel(creating: creating, here: &here)
            </div>
            search(here: &here, rail: &rail)
            if let Some(left) = session_left {
                session_warning(seconds_left: left)
            }
            assistant_window(open: open.clone(), here: &here)
            if let Some(message) = flashed {
                toast(message: message)
            }
            shortcuts(rail: &rail)
        </div>
    })
}

/// Shown when the session has under ten minutes left: CSS counts down to it
/// (`.session-warning`), so no script runs for it. Its link signs in afresh
/// while the session lasts, so the new one starts before this one ends.
#[component]
async fn session_warning(cx: &Cx, seconds_left: i64) -> Result<impl View> {
    let delay = (seconds_left - 600).max(0);
    Ok(view! {
        <div
            aria-live="polite"
            style=(format!("animation-delay: {delay}s"))
            class="session-warning fixed top-head left-1/2 z-[65] flex -translate-x-1/2 items-center gap-gutter rounded-sm border border-border bg-popover px-gutter py-2 text-sm shadow-menu"
        >
            "Your session ends in a few minutes."
            <a
                href=(links::login_again(cx, &links::here(cx)))
                class="font-medium underline underline-offset-4"
            >
                "Sign in again"
            </a>
        </div>
    })
}

/// `?`: every key the console answers, this rail's rows included.
#[component]
pub(super) async fn shortcuts(cx: &Cx, rail: &[RailItem]) -> Result<impl View> {
    let general: &[(&str, &str)] = &[
        ("⌘K / Ctrl K", "Search"),
        ("⌘J / Ctrl J", "The assistant"),
        ("⌘⇧K / Ctrl ⇧K", "The account menu"),
        ("?", "These shortcuts"),
        ("Esc", "Close a menu or a panel"),
    ];
    let letter_keys = LetterKeys::saved(cx) == LetterKeys::On;
    Ok(view! {
        <div
            id="shortcuts"
            popover="auto"
            role="dialog"
            aria-label="Keyboard shortcuts"
            class="search-panel w-[min(26rem,calc(100vw-2rem))] rounded-sm border-0 bg-menu p-gutter text-sm text-popover-foreground shadow-popup"
        >
            <h2 class="mb-gutter text-panel">"Keyboard shortcuts"</h2>
            <dl
                class="scroll-fade under-head grid min-h-0 grid-cols-[auto_1fr] gap-x-gutter gap-y-(--rail-gutter) overflow-y-auto overscroll-contain"
            >
                #[key(*keys)]
                for (keys, what) in general {
                    <dt><kbd class="text-meta text-muted-foreground">(*keys)</kbd></dt>
                    <dd>(*what)</dd>
                }
                #[key(item.key)]
                for item in rail {
                    <dt>
                        <kbd class="text-meta text-muted-foreground">
                            "g "
                            (item.key)
                        </kbd>
                    </dt>
                    <dd>(item.title)</dd>
                }
            </dl>
            if !letter_keys {
                <p class="mt-gutter text-muted-foreground">
                    "Single-letter keys are off; turn them on in Settings → Preferences."
                </p>
            }
        </div>
    })
}
