//! The console's rail: the rows for where the page stands, and where
//! billing lives.

use telmoni_types::{Action, Role, can, dto::WorkspaceSummary};
use topcoat::{
    Result,
    context::Cx,
    icon::{IconData, icon},
    runtime::{Event, Signal},
    view::{StaticClass, View, attributes, class, component, view},
};

use super::{
    console::{Here, Place},
    icons::{
        ARROW_LEFT, BELL, BRAIN, BUILDING, CREDIT_CARD, FLASK, GAUGE, HISTORY, LAYOUT_DASHBOARD,
        MONITOR, SETTINGS, SHIELD, SHIELD_ALERT, SLIDERS, TERMINAL, USER, USERS,
    },
};
use crate::{
    guard::auth,
    links::{self},
};

const RAIL_ROW: StaticClass = class!(
    "relative flex h-control items-center gap-gutter rounded-full px-gutter text-sm [a+&]:mt-0.5",
    "md:group-data-[collapsed=true]/console:w-control md:group-data-[collapsed=true]/console:justify-center md:group-data-[collapsed=true]/console:px-0",
    // Closed, a section's hidden heading leaves its first row the same gap.
    "md:group-data-[collapsed=true]/console:[p+&]:mt-0.5"
);
const RAIL_ROW_ACTIVE: StaticClass = class!("bg-sidebar-accent text-sidebar-accent-foreground");
const RAIL_ROW_IDLE: StaticClass =
    class!("text-muted-foreground hover:bg-sidebar-accent/50 hover:text-foreground");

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

/// The account's Billing page, where this build bills: the rail offers it to
/// everyone, and a workspace's notices to its owner, whose plan covers it.
pub fn billing_page(cx: &Cx) -> Option<String> {
    auth(cx).billing_enabled().then(|| links::billing(cx))
}

/// [`billing_page`] for the one person whose plan a workspace stands on.
pub fn owner_billing_page(cx: &Cx, workspace: &WorkspaceSummary) -> Option<String> {
    if workspace.role == Role::Owner {
        billing_page(cx)
    } else {
        None
    }
}

/// The rail for where the page stands: a workspace's pages, or the person's
/// settings; none elsewhere (`/new`, an invitation). A workspace's dashboard
/// leads; its agents' pages and the pages that run it follow, each under a
/// heading saying so.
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
        if let Some(billing) = billing_page(cx) {
            items.push(row("Billing", billing, CREDIT_CARD, "i"));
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
    // Any member opens them.
    let agents = vec![
        row("Memory", links::memory(cx, o), BRAIN, "y"),
        row("Evaluations", links::evaluations(cx, o), FLASK, "e"),
        row("Machines", links::machines(cx, o), MONITOR, "a"),
        row("Clients", links::clients(cx, o), TERMINAL, "i"),
        row("Guard", links::guard(cx, o), SHIELD_ALERT, "d"),
    ];
    let mut items = vec![row("Members", links::members(cx, o), USERS, "m")];
    if may(Action::ReadAuditLog) {
        items.push(row("Audit log", links::audit_log(cx, o), HISTORY, "l"));
        items.push(row("Usage", links::usage(cx, o), GAUGE, "u"));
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
            heading: Some("Agents"),
            items: agents,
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
    drawer: Signal<bool>,
    console_path: &str,
) -> Result<impl View> {
    Ok(view! {
        <aside
            id="console-sidebar"
            aria-label="Console sidebar"
            :data-open=$(if drawer.get() { "true" } else { "false" })
            class="fixed top-console-header bottom-0 left-0 z-40 flex w-72 min-h-0 flex-col overflow-hidden bg-sidebar max-md:hidden max-md:data-[open=true]:flex max-md:data-[open=true]:shadow-drawer md:static md:w-sidebar md:shrink-0 md:border-r md:border-sidebar-border md:group-data-[collapsed=true]/console:w-sidebar-collapsed"
        >
            <nav aria-label="Main" class="min-h-0 flex-1 overflow-y-auto p-page">
                #[key(section.heading.unwrap_or_default())]
                for section in sections {
                    if let Some(heading) = section.heading {
                        // Closed to its icons the rail has no room for it.
                        <p
                            class="px-gutter pt-3 pb-1 text-xs font-medium text-muted-foreground md:group-data-[collapsed=true]/console:sr-only"
                        >
                            (heading)
                        </p>
                    }
                    #[key(item.href.clone())]
                    for item in &section.items {
                        // Under the pointer: its name and its `g` key.
                        // On a phone the drawer closes as the page opens.
                        <a
                            (links::nav(cx, item.href.clone()))
                            @click=$(|_e: Event| drawer.set(false))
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
        </aside>
    })
}
