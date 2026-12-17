//! The signed-in shell: a header over a rail and the page, the create
//! panel over the page, the assistant's window, the session warning and the
//! shortcuts.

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
    header::{HEADER_ICON_BUTTON, inbox, nav_user, search, workspace_switcher},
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

/// The signed-in shell: a header over a rail and the page. The rail closes to
/// its icons (remembered in a cookie) and, on a phone, is a drawer the brand
/// opens.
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
    let drawer = signal(cx, || false);
    let here_path = links::here(cx);
    let (nav, collapse, expand) = (Nav::FIELD, Nav::Collapsed.as_str(), Nav::Expanded.as_str());
    // The header's button and the window share whether it is open; a page
    // loaded afresh opens it from `?assistant=`.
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
            class="group/console theme-console flex h-svh flex-col"
            :data-collapsed=$(if collapsed.get() { "true" } else { "false" })
        >
            <a
                href="#console-main"
                class="sr-only z-[60] rounded-full bg-background px-3 py-2 text-sm focus:not-sr-only focus:absolute focus:top-gutter focus:left-gutter focus:outline-2"
            >
                "Skip to content"
            </a>
            <header
                class="relative z-50 flex h-console-header shrink-0 items-stretch border-b border-sidebar-border bg-sidebar"
            >
                <div
                    class="group/brand relative flex shrink-0 items-center gap-gutter px-page md:w-sidebar md:border-r md:border-sidebar-border md:group-data-[collapsed=true]/console:w-sidebar-collapsed"
                >
                    <span
                        aria-hidden="true"
                        class="pointer-events-none absolute inset-y-0 left-page flex w-control items-center justify-center md:group-data-[collapsed=true]/console:group-has-[button:hover]/brand:opacity-0"
                    >
                        mark()
                    </span>
                    <a
                        (links::nav(cx, home.clone()))
                        aria-label="Telmoni"
                        class="hidden min-w-0 shrink-0 items-center gap-2 transition-colors hover:text-muted-foreground md:flex md:group-data-[collapsed=true]/console:hidden"
                    >
                        <span aria-hidden="true" class="size-control shrink-0"></span>
                        wordmark(class: "h-5 w-auto shrink-0")
                    </a>
                    // On a phone the mark opens the drawer.
                    <button
                        type="button"
                        aria-label="Open navigation"
                        aria-controls="console-sidebar"
                        :aria-expanded=$(if drawer.get() { "true" } else { "false" })
                        @click=$(|_e: Event| drawer.toggle())
                        class="flex size-control shrink-0 cursor-pointer items-center justify-center md:hidden"
                    ></button>
                    // Without a script, a form that saves the choice and comes
                    // back; with one, the rail moves at once.
                    <form
                        method="post"
                        action=(links::preferences(cx))
                        class="ml-auto hidden md:flex"
                    >
                        <input type="hidden" name="return_to" value=(&here_path)>
                        <button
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
                            class="group/toggle flex size-control shrink-0 cursor-pointer items-center justify-center rounded-full hover:bg-sidebar-accent/50"
                        >
                            icon(
                                data: LIST_INDENT_INCREASE,
                                attrs: attributes! {
                                    class="hidden size-icon text-muted-foreground opacity-0 group-hover/toggle:opacity-100 group-focus-visible/toggle:opacity-100 group-data-[collapsed=true]/console:block"
                                }
                            )
                            icon(
                                data: LIST_INDENT_DECREASE,
                                attrs: attributes! {
                                    class="size-icon text-muted-foreground group-data-[collapsed=true]/console:hidden"
                                }
                            )
                        </button>
                    </form>
                </div>
                <div
                    class="flex min-w-0 flex-1 items-center gap-gutter pl-page pr-gutter"
                >
                    workspace_switcher(here: &here)
                </div>
                <div class="flex shrink-0 items-center justify-end gap-0.5 pr-page">
                    search(here: &here, rail: &rail)
                    // Without a script, a form that opens the page again with
                    // the window; with one, the window opens at once (⌘J too).
                    <form method="get" action=(&page_path) class="flex">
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
                                HEADER_ICON_BUTTON,
                                "aria-expanded:bg-sidebar-accent aria-expanded:text-foreground aria-expanded:hover:bg-sidebar-accent",
                            ))
                        >
                            icon(data: BOT, attrs: attributes! { class="size-icon" })
                        </button>
                    </form>
                    inbox()
                    nav_user(me: me)
                </div>
            </header>
            if let Some(left) = session_left {
                session_warning(seconds_left: left)
            }
            <div class="flex min-h-0 flex-1">
                rail(
                    sections: &sections,
                    drawer: drawer.clone(),
                    console_path: &console_path
                )
                // The content area: the page scrolls in it, and a panel stands
                // over it, holding still as the page moves under it.
                <div class="console-content relative flex min-h-0 min-w-0 flex-1">
                    <div class="console-scroll min-h-0 min-w-0 flex-1 overflow-y-auto">
                        <main
                            id="console-main"
                            tabindex="-1"
                            inert=(creating.is_some())
                            class="flex w-full min-w-0 flex-col gap-page p-page outline-none"
                        >
                            (child)
                        </main>
                    </div>
                    create_panel(creating: creating, here: &here)
                </div>
            </div>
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
            class="session-warning fixed top-[calc(var(--spacing-console-header)+var(--spacing-gutter))] left-1/2 z-[65] flex -translate-x-1/2 items-center gap-gutter rounded-menu border border-border bg-popover px-gutter py-2 text-sm shadow-menu"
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
            class="search-panel w-[min(26rem,calc(100vw-2rem))] rounded-menu border border-border bg-menu p-gutter text-sm text-popover-foreground shadow-menu"
        >
            <h2 class="mb-gutter text-base font-medium">"Keyboard shortcuts"</h2>
            <dl class="grid grid-cols-[auto_1fr] gap-x-gutter gap-y-1.5">
                #[key(*keys)]
                for (keys, what) in general {
                    <dt>
                        <kbd class="font-sans text-xs text-muted-foreground">
                            (*keys)
                        </kbd>
                    </dt>
                    <dd>(*what)</dd>
                }
                #[key(item.key)]
                for item in rail {
                    <dt>
                        <kbd class="font-sans text-xs text-muted-foreground">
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
