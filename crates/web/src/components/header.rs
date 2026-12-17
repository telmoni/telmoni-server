//! The console header's controls: the workspace switcher, search, the
//! bell and the account menu.

use telmoni_types::{Action, Role, can, dto::Me};
use topcoat::{
    Result,
    context::Cx,
    icon::icon,
    view::{StaticClass, View, attributes, class, component, view},
};

use super::{
    classes::MUTED_ICON,
    console::Here,
    icons::{
        BELL, BOOK, CHECK, CHEVRONS_UP_DOWN, GITHUB, HOUSE, KEYBOARD, LOG_OUT, PLUS, SEARCH,
        SETTINGS, USER,
    },
    menu::{MENU_BOX, MENU_ITEM, MENU_LABEL, MENU_LIST, MENU_SEPARATOR, menu_link},
    preferences::appearance_menu,
    rail::RailItem,
    text::isolate,
    widgets::role_badge,
};
use crate::{
    guard::{auth, me, me_now},
    links::{self},
};

// It turns up while the menu, the element after its button, is open.
const CHEVRON: StaticClass = class!(
    "size-icon shrink-0 text-muted-foreground transition-colors group-hover:text-foreground"
);

pub(super) const HEADER_ICON_BUTTON: StaticClass = class!(
    "flex size-control shrink-0 cursor-pointer items-center justify-center rounded-full text-muted-foreground hover:bg-sidebar-accent/50 hover:text-foreground"
);

const TRIGGER: StaticClass = class!(
    "group inline-flex h-control max-w-full min-w-0 shrink cursor-pointer items-center gap-2 overflow-hidden text-sm focus-visible:outline-2"
);

/// One thing search can find: what it is called, where it is, and what kind
/// of thing it is.
struct Found {
    label: String,
    href: String,
    kind: &'static str,
}

/// What is waiting for the person (`Auth::waiting`, as the Notifications
/// page lists it). Live: once the page connects, it counts again every
/// little while, so a new one shows without a reload.
#[topcoat::runtime::shard("/console/inbox")]
pub async fn inbox(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        (topcoat::view::live! {
            // The page's own look first, then afresh after each wait: once the
            // session is signed out or expires, the count goes and the loop ends.
            let mut person = me(cx).await?.map(|me| me.id);
            loop {
                // The shell may not fail: a count that fails shows none.
                let waiting = match person {
                    Some(id) => auth(cx).waiting(id).await.unwrap_or(0),
                    None => 0,
                };
                let token = topcoat::view::emit! {
                    <a
                        (links::nav(cx, links::settings_notifications(cx)))
                        aria-label=(if waiting == 0 {
                            "Notifications".to_owned()
                        } else {
                            format!("Notifications, {waiting} waiting")
                        })
                        title="Notifications"
                        class=(class!(HEADER_ICON_BUTTON, "relative"))
                    >
                        icon(data: BELL, attrs: attributes! { class="size-icon" })
                        if waiting > 0 {
                            <span
                                data-inbox-count=""
                                class="absolute top-0.5 right-0.5 flex min-w-4 items-center justify-center rounded-full bg-action px-1 text-[0.625rem] leading-4 text-action-foreground tabular-nums"
                            >
                                (waiting)
                            </span>
                        }
                    </a>
                }?;
                if person.is_none() || !topcoat::runtime::connected(cx) {
                    break Ok(token);
                }
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                person = me_now(cx).await?.map(|me| me.id);
            }
        })
    })
}

/// The account menu: who is signed in, the way home, resources, appearance
/// and sign-out.
#[component]
pub(super) async fn nav_user(cx: &Cx, me: &Me) -> Result<impl View> {
    let name = me.label.as_str();
    let account = format!("Account: {name}");
    Ok(view! {
        <button
            type="button"
            popovertarget="account-menu"
            aria-label=(&account)
            title=(name)
            class=(HEADER_ICON_BUTTON)
        >
            icon(data: USER, attrs: attributes! { class="size-icon" })
        </button>
        <div id="account-menu" popover="auto" class=(class!(MENU_BOX, "menu-end w-56"))>
            <p class="mx-1 flex h-control items-center px-gutter text-sm font-medium">
                <span class="truncate">(me.email.as_deref().unwrap_or(name))</span>
            </p>
            <div class=(MENU_SEPARATOR)></div>
            menu_link(
                href: links::settings_account(cx),
                glyph: SETTINGS,
                label: "Settings"
            )
            menu_link(href: links::splash(cx), glyph: HOUSE, label: "Home page")
            menu_link(href: links::docs(cx), glyph: BOOK, label: "Docs", external: true)
            menu_link(
                href: links::REPO_URL.to_owned(),
                glyph: GITHUB,
                label: "GitHub",
                external: true
            )
            <button type="button" popovertarget="shortcuts" class=(MENU_ITEM)>
                icon(data: KEYBOARD, attrs: attributes! { class=(MUTED_ICON) })
                "Keyboard shortcuts"
            </button>
            appearance_menu()
            <div class=(MENU_SEPARATOR)></div>
            // A plain POST: a link elsewhere must not be able to sign you out.
            <form method="post" action=(links::logout(cx))>
                <button type="submit" class=(MENU_ITEM)>
                    icon(data: LOG_OUT, attrs: attributes! { class=(MUTED_ICON) })
                    "Sign out"
                </button>
            </form>
        </div>
    })
}

/// One workspace in the switcher: the name goes there, the gear to its
/// settings.
#[component]
async fn workspace_row(
    cx: &Cx,
    label: &str,
    href: String,
    active: bool,
    role: Role,
    settings: Option<String>,
) -> Result<impl View> {
    let settings_label = format!("{} settings", isolate(label));
    Ok(view! {
        <div
            class="mx-1 flex items-center rounded-full hover:bg-accent/50 focus-within:bg-accent/50 [&+&]:mt-0.5"
        >
            <a
                (links::nav(cx, href))
                aria-current=(active.then_some("true"))
                class="flex h-control min-w-0 flex-1 items-center gap-gutter px-gutter text-sm outline-none"
            >
                <span class="min-w-0 flex-1 truncate"><bdi>(label)</bdi></span>
                if active {
                    icon(data: CHECK, attrs: attributes! { class="size-icon shrink-0" })
                }
            </a>
            <span class="mr-1 flex shrink-0 items-center">role_badge(role: role)</span>
            if let Some(settings) = settings {
                <a
                    (links::nav(cx, settings))
                    aria-label=(&settings_label)
                    title=(&settings_label)
                    class="mr-1 flex size-control shrink-0 items-center justify-center rounded-full text-muted-foreground hover:bg-foreground/10 hover:text-foreground"
                >
                    icon(data: SETTINGS, attrs: attributes! { class="size-icon" })
                </a>
            }
        </div>
    })
}

/// The header's switcher: every workspace the person belongs to.
#[component]
pub(super) async fn workspace_switcher(cx: &Cx, here: &Here) -> Result<impl View> {
    let workspace = here.workspace.as_ref();
    let workspace_label = workspace.map_or("Workspace", |o| o.name.as_str());
    Ok(view! {
        <div
            class="w-[calc(18rem-2*var(--spacing-page))] min-w-0 max-w-full md:w-[calc(var(--spacing-sidebar)-2*var(--spacing-page)-1px)]"
        >
            <button
                type="button"
                popovertarget="workspace-menu"
                class=(TRIGGER)
                title=(workspace_label)
            >
                <span class="sr-only">"Workspace: "</span>
                <span class="min-w-0 truncate text-start font-medium">
                    <bdi>(workspace_label)</bdi>
                </span>
                icon(data: CHEVRONS_UP_DOWN, attrs: attributes! { class=(CHEVRON) })
            </button>
            <div id="workspace-menu" popover="auto" class=(MENU_BOX)>
                <p class=(MENU_LABEL)>"Workspaces"</p>
                <div class=(MENU_LIST)>
                    #[key(o.id.0.as_bytes())]
                    for o in here.workspaces.iter() {
                        workspace_row(
                            label: &o.name,
                            href: links::workspace(cx, o.id),
                            active: workspace.is_some_and(|a| a.id == o.id),
                            role: o.role,
                            settings: can(o.role, Action::UpdateWorkspace).then(
                                || links::settings(cx, o.id),
                            )
                        )
                    }
                </div>
                <div class=(MENU_SEPARATOR)></div>
                menu_link(
                    href: links::create_workspace_here(cx),
                    glyph: PLUS,
                    label: "New workspace"
                )
                menu_link(
                    href: links::settings_workspaces(cx),
                    glyph: SETTINGS,
                    label: "Manage workspaces"
                )
            </div>
        </div>
    })
}

/// ⌘K: every workspace and the pages here, filtered as you type
/// (console.js). The button names its key.
#[component]
pub(super) async fn search(cx: &Cx, here: &Here, rail: &[RailItem]) -> Result<impl View> {
    let found = |label: String, href: String, kind| Found { label, href, kind };
    let entries: Vec<Found> = rail
        .iter()
        .map(|item| found(item.title.to_owned(), item.href.clone(), "Page"))
        .chain(
            here.workspaces
                .iter()
                .map(|o| found(o.name.clone(), links::workspace(cx, o.id), "Workspace")),
        )
        .chain([
            found(
                "Account settings".to_owned(),
                links::settings_account(cx),
                "Page",
            ),
            found(
                "New workspace".to_owned(),
                links::create_workspace_here(cx),
                "Action",
            ),
            found("Docs".to_owned(), links::docs(cx), "Page"),
        ])
        .collect();
    Ok(view! {
        <button
            type="button"
            popovertarget="search"
            aria-label="Search"
            aria-keyshortcuts="Meta+K Control+K"
            title="Search (⌘K / Ctrl K)"
            class=(HEADER_ICON_BUTTON)
        >
            // The native popover keeps the rail's pages reachable without a script.
            icon(data: SEARCH, attrs: attributes! { class="size-icon" })
        </button>
        <div
            id="search"
            popover="auto"
            role="dialog"
            aria-label="Search"
            class="search-panel w-[min(32rem,calc(100vw-2rem))] rounded-menu border border-border bg-menu text-popover-foreground shadow-menu"
        >
            <div class="flex items-center gap-gutter border-b border-border px-gutter">
                icon(data: SEARCH, attrs: attributes! { class=(MUTED_ICON) })
                <input
                    id="search-input"
                    type="search"
                    autocomplete="off"
                    placeholder="Search workspaces and pages"
                    aria-label="Search"
                    aria-controls="search-results"
                    class="h-11 min-w-0 flex-1 bg-transparent text-sm outline-none placeholder:text-muted-foreground"
                >
            </div>
            <div
                id="search-results"
                class="scroll-fade flex max-h-80 flex-col overflow-y-auto py-1"
            >
                #[key(index)]
                for (index, entry) in entries.into_iter().enumerate() {
                    <a
                        (links::nav(cx, entry.href.clone()))
                        data-search=(format!(
                            "{} {}",
                            entry.label.to_lowercase(),
                            entry.kind.to_lowercase(),
                        ))
                        class=(MENU_ITEM)
                    >
                        <span class="min-w-0 flex-1 truncate">(&entry.label)</span>
                        <span class="shrink-0 text-xs text-muted-foreground">
                            (entry.kind)
                        </span>
                    </a>
                }
                <p
                    id="search-none"
                    hidden=""
                    class="px-gutter py-2 text-sm text-muted-foreground"
                >
                    "Nothing matches."
                </p>
            </div>
        </div>
    })
}
