//! The console sidebar: workspace switcher, navigation and account.

use telmoni_types::{
    Action, can,
    dto::{Me, WorkspaceSummary},
};
use topcoat::{
    Result,
    context::Cx,
    icon::{IconData, icon},
    view::{Child, StaticClass, View, attributes, class, component, view},
};

use super::{
    classes::MUTED_ICON,
    console::{Here, Place},
    header::{inbox, search_button},
    icons::{
        ARROW_LEFT, BELL, BOOK, BUILDING, CHECK, CHEVRON_DOWN, CHEVRONS_UP_DOWN, FOLDER_KEY,
        GITHUB, HISTORY, HOUSE, KEYBOARD, LAYOUT_DASHBOARD, LOG_OUT, MONITOR, PLUS, SETTINGS,
        SHIELD, SLIDERS, USER, USERS,
    },
    menu::{MENU_BOX, MENU_ITEM, MENU_LIST, MENU_TITLE, menu_link},
    preferences::appearance_menu,
    text::isolate,
    widgets::role_badge,
};
use crate::links::{self};

const RAIL_ROW: StaticClass = class!(
    "relative flex h-control shrink-0 items-center gap-4 rounded-sm pr-gutter pl-2 text-sm",
    "md:group-data-[collapsed=true]/console:w-control md:group-data-[collapsed=true]/console:justify-center md:group-data-[collapsed=true]/console:px-0"
);
const RAIL_ROW_ACTIVE: StaticClass =
    class!("bg-nav-selected font-medium text-sidebar-accent-foreground");
const RAIL_ROW_IDLE: StaticClass =
    class!("hover:bg-nav-hover dark:text-muted-foreground dark:hover:text-foreground");

const RAIL_BUTTON: StaticClass = class!("text-start font-medium");

/// One row of the rail. `key` is the letter after `g` that reaches it
/// (console.js); unique within a rail.
#[derive(Clone)]
pub(super) struct RailItem {
    pub(super) title: &'static str,
    pub(super) href: String,
    pub(super) icon: IconData,
    pub(super) active: bool,
    pub(super) key: &'static str,
}

/// The rail's rows under one heading; none for the rows above the first.
pub(super) struct RailSection {
    pub(super) heading: Option<&'static str>,
    pub(super) items: Vec<RailItem>,
}

/// The rail for where the page stands: a workspace's pages, or the person's
/// settings; none elsewhere (`/new`, an invitation). A workspace's dashboard
/// leads; the pages that manage it follow, under a heading saying so.
pub(super) fn rail_items(cx: &Cx, here: &Here) -> Vec<RailSection> {
    // A row is current when its link is this page's path: no rail link has a query.
    let path = links::here_without_panel(cx);
    let row = |title, href: String, icon, key| RailItem {
        title,
        active: href == path,
        href,
        icon,
        key,
    };
    if here.place == Some(Place::Settings) {
        let mut items = vec![
            row("Console", links::home(cx), ARROW_LEFT, "b"),
            row("Account", links::settings_account(cx), USER, "u"),
            row("Workspaces", links::settings_workspaces(cx), BUILDING, "w"),
            row(
                "Notifications",
                links::settings_notifications(cx),
                BELL,
                "n",
            ),
            row("Preferences", links::settings_preferences(cx), SLIDERS, ","),
            row("Privacy", links::settings_privacy(cx), SHIELD, "p"),
        ];
        if let Some(link) = crate::pages::settings_link(cx) {
            items.push(row(
                link.title,
                (link.href)(cx),
                link.icon.clone(),
                link.key,
            ));
        }
        return vec![RailSection {
            heading: None,
            items,
        }];
    }
    let Some(workspace) = &here.workspace else {
        return Vec::new();
    };
    // Each row by the action its page's service checks.
    let may = |action| can(workspace.role, action);
    let o = workspace.id;
    let dashboard = vec![row(
        "Dashboard",
        links::workspace(cx, o),
        LAYOUT_DASHBOARD,
        "o",
    )];
    let mut items = vec![
        row("Devices", links::devices(cx, o), MONITOR, "a"),
        row("Members", links::members(cx, o), USERS, "m"),
    ];
    if may(Action::ManageApiKeys) {
        items.push(row("API keys", links::api_keys(cx, o), FOLDER_KEY, "k"));
    }
    if may(Action::ReadAuditLog) {
        items.push(row("Audit log", links::audit_log(cx, o), HISTORY, "l"));
    }
    if may(Action::UpdateWorkspace) {
        items.push(row("Settings", links::settings(cx, o), SETTINGS, ","));
    }
    vec![
        RailSection {
            heading: None,
            items: dashboard,
        },
        RailSection {
            heading: Some("Manage"),
            items,
        },
    ]
}

/// The rail itself: each section's heading over its rows. Closed, it keeps
/// only their icons; on a phone it is the drawer, which a row closes.
#[component]
pub(super) async fn rail(
    cx: &Cx,
    sections: &[RailSection],
    here: &Here,
    me: &Me,
    console_path: &str,
    child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        <aside
            id="console-sidebar"
            aria-label="Console sidebar"
            popover="auto"
            class="fixed inset-auto inset-y-0 left-0 m-0 h-auto w-72 max-w-full min-h-0 flex-col overflow-hidden border-0 bg-sidebar p-0 text-foreground shadow-surface open:flex md:static md:z-40 md:flex md:w-sidebar md:shrink-0 md:group-data-[collapsed=true]/console:w-sidebar-collapsed"
        >
            (child)
            search_button()
            workspace_switcher(here: here)
            <hr class="mx-gutter mt-(--rail-gutter) shrink-0 border-sidebar-border">
            <nav
                aria-label="Main"
                class="scroll-fade flex min-h-0 flex-1 flex-col gap-(--rail-gutter) overflow-y-auto px-gutter py-(--rail-gutter)"
            >
                #[key(section.heading.unwrap_or_default())]
                for section in sections {
                    if let Some(heading) = section.heading {
                        // Closed to its icons the rail has no room for it.
                        <p
                            class="shrink-0 px-2 text-meta leading-4 font-medium text-muted-foreground md:group-data-[collapsed=true]/console:sr-only"
                        >
                            (heading)
                        </p>
                    }
                    #[key(item.href.clone())]
                    for item in &section.items {
                        // Under the pointer: its name and its `g` key.
                        <a
                            (links::nav(cx, item.href.clone()))
                            aria-current=(item.active.then_some("page"))
                            data-key=(item.key)
                            title=(format!("{} (g {})", item.title, item.key))
                            class=(class!(
                                RAIL_ROW,
                                RAIL_ROW_ACTIVE if item.active else RAIL_ROW_IDLE,
                            ))
                        >
                            icon(
                                data: item.icon.clone(),
                                attrs: attributes! {
                                    class=(class!("size-icon shrink-0", "text-primary" if item.active))
                                }
                            )
                            <span
                                class=(class!(
                                    "min-w-0 flex-1 truncate md:group-data-[collapsed=true]/console:sr-only",
                                    "absolute inset-x-control text-center font-medium text-foreground" if item.href
                                        == console_path,
                                ))
                            >
                                (item.title)
                            </span>
                        </a>
                    }
                }
            </nav>
            nav_user(me: me)
        </aside>
        // The edge activates the mark's button without a second tab stop.
        <label
            for="sidebar-toggle"
            aria-hidden="true"
            class="relative z-40 -mx-1 hidden w-2 shrink-0 cursor-w-resize md:block md:group-data-[collapsed=true]/console:cursor-e-resize"
        ></label>
        // The account shortcut works even when the phone drawer is closed.
        workspace_menu(here: here)
        account_menu(me: me)
    })
}

/// Keep each workspace's color in the menu stable across renames.
#[component]
async fn workspace_mark(cx: &Cx, workspace: &WorkspaceSummary) -> Result<impl View> {
    let color = match workspace.id.0.as_u128() % 3 {
        0 => "bg-action",
        1 => "bg-brand-unit",
        _ => "bg-muted-foreground",
    };
    Ok(view! {
        <span
            aria-hidden="true"
            class="flex size-icon shrink-0 items-center justify-center"
        >
            <span class=(class!("size-3 rounded-compact forced-colors:border", color))></span>
        </span>
    })
}

#[component]
async fn workspace_switcher(cx: &Cx, here: &Here) -> Result<impl View> {
    let workspace = here.workspace.as_ref();
    let workspace_label = workspace.map_or("Workspaces", |o| o.name.as_str());
    Ok(view! {
        <button
            type="button"
            popovertarget="workspace-menu"
            title=(workspace_label)
            class=(class!(
                RAIL_ROW,
                RAIL_BUTTON,
                RAIL_ROW_IDLE,
                "mx-gutter mt-(--rail-gutter)",
            ))
        >
            icon(data: BUILDING, attrs: attributes! { class="size-icon shrink-0" })
            <span
                class="min-w-0 flex-1 truncate md:group-data-[collapsed=true]/console:sr-only"
            >
                if workspace.is_some() {
                    <span class="sr-only">"Workspace: "</span>
                }
                <bdi>(workspace_label)</bdi>
            </span>
            icon(
                data: CHEVRONS_UP_DOWN,
                attrs: attributes! {
                    class="size-icon shrink-0 text-muted-foreground md:group-data-[collapsed=true]/console:hidden"
                }
            )
        </button>
    })
}

#[component]
async fn nav_user(cx: &Cx, me: &Me) -> Result<impl View> {
    let name = me.label.as_str();
    let account = format!("Account: {name}");
    Ok(view! {
        <div class="mx-gutter shrink-0 border-t border-sidebar-border py-gutter">
            <button
                type="button"
                popovertarget="account-menu"
                aria-label=(&account)
                aria-describedby="account-notifications"
                aria-keyshortcuts="Meta+Shift+K Control+Shift+K"
                title=(name)
                class=(class!(
                    RAIL_ROW,
                    RAIL_BUTTON,
                    RAIL_ROW_IDLE,
                    "min-h-(--rail-end) w-full",
                ))
            >
                <span class="account-icon relative shrink-0">
                    icon(data: USER, attrs: attributes! { class="size-icon" })
                </span>
                <span
                    class="min-w-0 flex-1 truncate md:group-data-[collapsed=true]/console:hidden"
                >
                    <bdi>(name)</bdi>
                </span>
                icon(
                    data: CHEVRON_DOWN,
                    attrs: attributes! {
                        class="size-icon shrink-0 text-muted-foreground md:group-data-[collapsed=true]/console:hidden"
                    }
                )
            </button>
        </div>
    })
}

/// Account identity, notifications, settings and sign-out.
#[component]
async fn account_menu(cx: &Cx, me: &Me) -> Result<impl View> {
    let identity = me.email.as_deref().unwrap_or(&me.label);
    Ok(view! {
        <div id="account-menu" popover="auto" class=(MENU_BOX)>
            <div class="menu-scroll scroll-fade">
                <p class=(MENU_TITLE)>
                    <bdi class="truncate" title=(identity)>(identity)</bdi>
                </p>
                inbox()
                menu_link(
                    href: links::settings_account(cx),
                    glyph: SETTINGS,
                    label: "Settings"
                )
                if let Some(home) = links::website_home(cx) {
                    menu_link(
                        href: home,
                        glyph: HOUSE,
                        label: "Home page",
                        external: true
                    )
                }
                if let Some(docs) = links::docs(cx) {
                    menu_link(href: docs, glyph: BOOK, label: "Docs", external: true)
                }
                menu_link(
                    href: links::REPO_URL.to_owned(),
                    glyph: GITHUB,
                    icon_class: Some(
                        class!("-mx-0.5 size-5 shrink-0 text-muted-foreground"),
                    ),
                    label: "GitHub",
                    external: true
                )
                <button type="button" popovertarget="shortcuts" class=(MENU_ITEM)>
                    icon(data: KEYBOARD, attrs: attributes! { class=(MUTED_ICON) })
                    "Keyboard shortcuts"
                </button>
                appearance_menu()
                // A plain POST: a link elsewhere must not be able to sign you out.
                <form method="post" action=(links::logout(cx))>
                    <button type="submit" class=(MENU_ITEM)>
                        icon(data: LOG_OUT, attrs: attributes! { class=(MUTED_ICON) })
                        "Sign out"
                    </button>
                </form>
            </div>
        </div>
    })
}

/// One workspace in the switcher: the name goes there, the gear to its
/// settings.
#[component]
async fn workspace_row(
    cx: &Cx,
    workspace: &WorkspaceSummary,
    href: String,
    active: bool,
    settings: Option<String>,
) -> Result<impl View> {
    let label = workspace.name.as_str();
    let settings_label = format!("{} settings", isolate(label));
    // The workspace link includes its badge. Reserve the end for the separate settings link.
    Ok(view! {
        <div
            class=(class!(
                "relative flex items-center rounded-sm",
                RAIL_ROW_ACTIVE if active else RAIL_ROW_IDLE,
            ))
        >
            <a
                (links::nav(cx, href))
                aria-current=(active.then_some("true"))
                title=(label)
                class=(class!(
                    "flex h-control w-full min-w-0 items-center rounded-sm pl-2 text-sm focus-visible:outline-2 focus-visible:-outline-offset-2",
                    "pr-control" if settings.is_some() else "pr-1",
                ))
            >
                <span class="flex min-w-0 flex-1 items-center gap-4 pr-1.5">
                    workspace_mark(workspace: workspace)
                    <span class="min-w-0 flex-1 truncate"><bdi>(label)</bdi></span>
                    if active {
                        icon(
                            data: CHECK,
                            attrs: attributes! {
                                class="size-icon shrink-0 text-action dark:text-foreground"
                            }
                        )
                    }
                </span>
                <span class="mr-1 flex shrink-0 items-center">
                    role_badge(role: workspace.role)
                </span>
            </a>
            if let Some(settings) = settings {
                <a
                    (links::nav(cx, settings))
                    aria-label=(&settings_label)
                    title=(&settings_label)
                    class="absolute right-0 flex size-control items-center justify-center rounded-sm text-muted-foreground hover:bg-foreground/10 hover:text-foreground focus-visible:outline-2 focus-visible:-outline-offset-2"
                >
                    icon(data: SETTINGS, attrs: attributes! { class="size-icon" })
                </a>
            }
        </div>
    })
}

/// Every workspace the person belongs to, with the active one checked.
#[component]
async fn workspace_menu(cx: &Cx, here: &Here) -> Result<impl View> {
    let workspace = here.workspace.as_ref();
    Ok(view! {
        <div id="workspace-menu" popover="auto" class=(MENU_BOX)>
            <div class="menu-scroll scroll-fade">
                <p class=(MENU_TITLE)>"Workspaces"</p>
                <div class=(class!(MENU_LIST, "max-h-[min(18rem,45svh)]"))>
                    #[key(o.id.0.as_bytes())]
                    for o in here.workspaces.iter() {
                        workspace_row(
                            workspace: o,
                            href: links::workspace(cx, o.id),
                            active: workspace.is_some_and(|a| a.id == o.id),
                            settings: can(o.role, Action::UpdateWorkspace).then(
                                || links::settings(cx, o.id),
                            )
                        )
                    }
                </div>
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
