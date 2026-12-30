//! Console search and the live inbox in the account menu.

use telmoni_types::dto::{Matches, Notification};
use topcoat::{
    Result,
    context::Cx,
    icon::icon,
    view::{StaticClass, View, attributes, class, component, view},
};

use super::{
    classes::MUTED_ICON,
    console::Here,
    icons::{BELL, SEARCH, SHIELD, USER_PLUS},
    menu::{MENU_ITEM, MENU_LIST},
    rail::RailItem,
};
use crate::{
    guard::{auth, me, me_now},
    links,
};

pub(super) const CONSOLE_ICON_BUTTON: StaticClass = class!(
    "flex size-control shrink-0 cursor-pointer items-center justify-center rounded-sm hover:bg-sidebar-accent"
);

/// One thing search can find: what it is called, where it is, what kind of
/// thing it is, and whether to open it in a new tab.
struct Found {
    label: String,
    href: String,
    kind: &'static str,
    external: bool,
}

/// Refresh only the inbox so an open account menu keeps its focus.
#[topcoat::runtime::shard("/console/inbox")]
pub async fn inbox(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        (topcoat::view::live! {
            // The page's own look first, then afresh after each wait: once the
            // session is signed out or expires, the count goes and the loop ends.
            let mut person = me(cx).await?.map(|me| me.id);
            loop {
                // A failed lookup must leave the shell and the full-page link usable.
                let recent = match person {
                    Some(id) => auth(cx).recent_notifications(id).await.ok(),
                    None => None,
                };
                let token = topcoat::view::emit! { notification_preview(recent: recent.as_ref()) }?;
                if person.is_none() || !topcoat::runtime::connected(cx) {
                    break Ok(token);
                }
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                person = me_now(cx).await?.map(|me| me.id);
            }
        })
    })
}

#[component]
async fn notification_preview(
    cx: &Cx,
    recent: Option<&Matches<Notification>>,
) -> Result<impl View> {
    let waiting = recent.map_or(0, |items| items.total);
    Ok(view! {
        <a
            id="account-notifications"
            (links::nav(cx, links::settings_notifications(cx)))
            aria-label=((waiting > 0).then(
                || format!("Notifications, {waiting} waiting"),
            ))
            class=(MENU_ITEM)
        >
            icon(data: BELL, attrs: attributes! { class=(MUTED_ICON) })
            "Notifications"
            if waiting > 0 {
                <span
                    data-inbox-count=""
                    class="ml-auto rounded-compact bg-action px-1.5 text-xs font-medium text-action-foreground tabular-nums"
                >
                    (waiting)
                </span>
            } else {
                <span class="ml-auto truncate text-meta text-muted-foreground">
                    (if recent.is_some() { "All caught up" } else { "Unavailable" })
                </span>
            }
        </a>
        if let Some(items) = recent.filter(|items| !items.shown.is_empty()) {
            <ul
                aria-label="Recent notifications"
                class=(class!(MENU_LIST, "max-h-[min(10rem,24svh)]"))
            >
                #[key(index)]
                for (index, item) in items.shown.iter().enumerate() {
                    <li class="flex items-center gap-4 px-2 py-1.5">
                        icon(
                            data: if item.invitation { USER_PLUS } else { SHIELD },
                            attrs: attributes! { class=(MUTED_ICON) }
                        )
                        <div class="min-w-0">
                            <bdi
                                class="block truncate text-sm font-medium"
                                title=(&item.workspace_name)
                            >
                                (&item.workspace_name)
                            </bdi>
                            <p class="text-meta text-muted-foreground">
                                (if item.invitation {
                                    "Invited as "
                                } else {
                                    "Role changed to "
                                })
                                (item.role.as_str())
                            </p>
                        </div>
                    </li>
                }
            </ul>
        }
    })
}

#[component]
pub(super) async fn search_button(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <button
            type="button"
            popovertarget="search"
            aria-label="Search"
            aria-keyshortcuts="Meta+K Control+K"
            title="Search"
            class="mx-gutter mt-head flex h-control min-w-0 shrink-0 items-center gap-4 rounded-sm bg-sidebar-accent px-2 text-sm dark:text-muted-foreground dark:hover:text-foreground md:group-data-[collapsed=true]/console:justify-center"
        >
            icon(data: SEARCH, attrs: attributes! { class="size-icon shrink-0" })
            <span class="truncate md:group-data-[collapsed=true]/console:hidden">
                "Search"
            </span>
        </button>
    })
}

/// Keep the panel outside the drawer so ⌘K also works when the drawer is closed.
#[component]
pub(super) async fn search(cx: &Cx, here: &Here, rail: &[RailItem]) -> Result<impl View> {
    let found = |label: String, href: String, kind| Found {
        label,
        href,
        kind,
        external: false,
    };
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
        ])
        .chain(links::docs(cx).map(|docs| Found {
            external: true,
            ..found("Docs".to_owned(), docs, "Page")
        }))
        .collect();
    Ok(view! {
        <div
            id="search"
            popover="auto"
            role="dialog"
            aria-label="Search"
            class="search-panel border-0 text-popover-foreground shadow-popup backdrop:bg-black/20 dark:backdrop:bg-black/50"
        >
            <div
                class="flex items-center gap-4 px-2 text-muted-foreground focus-within:text-foreground"
            >
                icon(data: SEARCH, attrs: attributes! { class="size-icon shrink-0" })
                <input
                    id="search-input"
                    autofocus=""
                    type="search"
                    autocomplete="off"
                    placeholder="Search workspaces and pages"
                    aria-label="Search"
                    aria-controls="search-results"
                    class="h-control min-w-0 flex-1 bg-transparent text-sm text-foreground placeholder:text-muted-foreground"
                >
            </div>
            <div id="search-results" class=(class!(MENU_LIST, "under-head"))>
                #[key(index)]
                for (index, entry) in entries.into_iter().enumerate() {
                    let search = format!(
                        "{} {}",
                        entry.label.to_lowercase(),
                        entry.kind.to_lowercase(),
                    );
                    if entry.external {
                        <a
                            href=(&entry.href)
                            target="_blank"
                            rel="noreferrer"
                            data-search=(search)
                            class=(MENU_ITEM)
                        >
                            <span class="min-w-0 flex-1 truncate">(&entry.label)</span>
                            <span class="shrink-0 text-meta text-muted-foreground">
                                (entry.kind)
                            </span>
                        </a>
                    } else {
                        <a
                            (links::nav(cx, entry.href.clone()))
                            data-search=(search)
                            class=(MENU_ITEM)
                        >
                            <span class="min-w-0 flex-1 truncate">(&entry.label)</span>
                            <span class="shrink-0 text-meta text-muted-foreground">
                                (entry.kind)
                            </span>
                        </a>
                    }
                }
                <p
                    id="search-none"
                    hidden=""
                    class="flex h-control items-center px-2 text-sm text-muted-foreground"
                >
                    "Nothing matches."
                </p>
            </div>
        </div>
    })
}
