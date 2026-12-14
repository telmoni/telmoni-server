//! The shared pieces: fonts, class lists, brand and icons, the preferences
//! and their switches, both shells (public and console) with the console's
//! rail, switcher, menus, side panels, search, bell and assistant frame, and
//! the widgets pages share (confirmations, copy buttons, times, cards).
//!
//! Grouped by kind, each group in alphabetical order, so a piece is found
//! by its name.

use std::{borrow::Cow, sync::Arc};

use telmoni_types::{
    Action, RequestId, Role, can,
    dto::{Me, WorkspaceSummary},
};
use topcoat::{
    Result,
    context::Cx,
    cookie::{Cookies, cookies, time::OffsetDateTime},
    font::{Font, fontsource::fontsource_font},
    icon::{IconData, icon, iconify::iconify_icon},
    runtime::{Event, signal},
    view::{Attributes, Child, StaticClass, View, attributes, class, component, element_id, view},
};

use crate::{
    app::preferences::remember_preference,
    assistant,
    guard::{auth, me, me_now, signed_in},
    links::{self, Create},
    notice::{Delivery, Notice, field_notice, form_notice, notice, refusal, toast, typed},
};

// ── fonts ───────────────────────────────────────────────────────────────────

/// Bundled with the app (`host: Asset`), so no third-party font request.
pub const GEIST_MONO: Font = fontsource_font!(GEIST_MONO, weight: 400, style: Normal, host: Asset);
pub const INTER: Font = fontsource_font!(INTER, weight: [400, 500], style: Normal, host: Asset);

// ── class lists ─────────────────────────────────────────────────────────────

/// Plans and public messages use a narrower reading frame.
pub(crate) const PUBLIC_FRAME: StaticClass =
    class!("mx-auto w-full max-w-6xl px-6 sm:px-10 lg:px-12 xl:px-16");
const PUBLIC_SHELL: StaticClass = class!("mx-auto w-full max-w-(--public-shell)");
const PUBLIC_GUTTER: StaticClass = class!("px-6 sm:px-8");
pub(crate) const SPLASH_FRAME: StaticClass =
    class!("mx-auto w-full max-w-[84rem] px-6 sm:px-10 lg:px-16");
const PUBLIC_RAIL: StaticClass = class!("w-(--public-rail) py-6 pl-8 pr-4");
pub const BADGE: StaticClass = class!(
    "inline-flex shrink-0 items-center rounded-full bg-secondary px-2 py-0.5 text-xs font-medium text-secondary-foreground capitalize"
);
pub const BUTTON: StaticClass = class!(
    "inline-flex h-control shrink-0 items-center justify-center whitespace-nowrap rounded-full border border-button-border button-fill px-4 text-sm font-medium transition-colors disabled:opacity-50"
);
pub const CARD: StaticClass = class!("card rounded-menu bg-sidebar");
/// List dividers share the horizontal inset of the content on each row.
pub const LIST_ROWS: StaticClass = class!("divide-y divide-border px-gutter");
/// A card's words when its list is empty, with [`CARD`].
pub const EMPTY: StaticClass = class!("px-gutter py-6 text-center text-sm text-muted-foreground");
/// A data table's header row, its heading cells, and a cell holding a time.
pub const TABLE_HEAD: StaticClass = class!("text-left text-xs text-muted-foreground");
pub const TH: StaticClass = class!("px-gutter py-2 font-normal");
pub const TIME_CELL: StaticClass =
    class!("px-gutter py-2 whitespace-nowrap text-muted-foreground tabular-nums");
// It turns up while the menu, the element after its button, is open.
const CHEVRON: StaticClass = class!(
    "size-icon shrink-0 text-muted-foreground transition-colors group-hover:text-foreground"
);
pub const DANGER: StaticClass = class!(
    "inline-flex h-control shrink-0 items-center justify-center whitespace-nowrap rounded-full border border-button-border bg-button-secondary px-4 text-sm text-destructive transition-colors hover:bg-destructive hover:text-destructive-foreground disabled:opacity-50"
);
const HEADER_ICON_BUTTON: StaticClass = class!(
    "flex size-control shrink-0 cursor-pointer items-center justify-center rounded-full text-muted-foreground hover:bg-sidebar-accent/50 hover:text-foreground"
);
/// A small square button holding a glyph.
pub const ICON_BUTTON: StaticClass = class!(
    "flex size-control shrink-0 cursor-pointer items-center justify-center rounded-full text-muted-foreground hover:bg-accent hover:text-foreground disabled:cursor-not-allowed disabled:opacity-50"
);
pub const INPUT: StaticClass = class!(
    "h-control w-full rounded-full border border-input bg-card px-3 text-sm text-foreground outline-none placeholder:text-muted-foreground focus-visible:outline-2"
);
// A menu is a native popover under the button that opens it (`.menu` in
// main.css): it opens, closes on Escape or a click elsewhere, and keeps focus
// without any script. Following one of its links closes it too (console.js):
// the page changes in place, which would leave it open.
pub(crate) const MENU_BOX: StaticClass =
    class!("menu w-72 rounded-menu border-0 bg-menu py-1 text-popover-foreground shadow-menu");
pub(crate) const MUTED_ICON: StaticClass = class!("size-icon shrink-0 text-muted-foreground");
const MENU_ITEM: StaticClass = class!(
    "mx-1 flex h-control w-[calc(100%-0.5rem)] cursor-pointer items-center gap-gutter rounded-full px-gutter text-left text-sm transition-colors hover:bg-accent/50 focus-visible:bg-accent/50 focus-visible:outline-none"
);
// `mx-1` as the rows have, whose highlight it keeps off the menu's edge: what
// is only read starts where they do.
const MENU_LABEL: StaticClass = class!("mx-1 px-gutter py-1 text-xs text-muted-foreground");
// A switcher's rows, scrolling under its label with no scrollbar: an edge with
// more beyond it fades (`.scroll-fade` in main.css).
const MENU_LIST: StaticClass =
    class!("scroll-fade max-h-[min(18rem,45svh)] overflow-y-auto overscroll-contain");
const MENU_SEPARATOR: StaticClass = class!("mt-1 mb-[3px] border-t border-border");
pub const SECONDARY_BUTTON: StaticClass = class!(
    "inline-flex h-control shrink-0 items-center justify-center whitespace-nowrap rounded-full border border-button-border button-fill px-4 text-sm transition-colors"
);
const PANEL_LABEL: StaticClass =
    class!("text-sm text-muted-foreground sm:flex sm:h-control sm:items-center");
const PANEL_ROW: StaticClass = class!(
    "grid gap-1.5 border-t border-border py-gutter first:border-t-0 sm:grid-cols-[minmax(0,9rem)_minmax(0,1fr)] sm:gap-gutter"
);
const PANEL_VALUE: StaticClass = class!(
    "grid min-w-0 content-start items-center gap-1.5 text-sm sm:grid-rows-[minmax(var(--spacing-control),auto)]"
);
pub const QUIET: StaticClass = class!(
    "text-sm text-muted-foreground transition-colors hover:text-foreground disabled:opacity-50"
);
const RAIL_ROW: StaticClass = class!(
    "relative flex h-control items-center gap-gutter rounded-full px-gutter text-sm [a+&]:mt-0.5",
    "md:group-data-[collapsed=true]/console:w-control md:group-data-[collapsed=true]/console:justify-center md:group-data-[collapsed=true]/console:px-0",
    // Closed, a section's hidden heading leaves its first row the same gap.
    "md:group-data-[collapsed=true]/console:[p+&]:mt-0.5"
);
const RAIL_ROW_ACTIVE: StaticClass = class!("bg-sidebar-accent text-sidebar-accent-foreground");
const RAIL_ROW_IDLE: StaticClass =
    class!("text-muted-foreground hover:bg-sidebar-accent/50 hover:text-foreground");
pub const ROW_LINK: StaticClass = class!(
    "-mx-gutter flex items-center justify-between gap-gutter px-gutter py-gutter text-sm transition-colors hover:bg-accent"
);
/// A list's row: what it is on the left, what can be done on the right.
pub const ROW: StaticClass =
    class!("flex items-center justify-between gap-gutter py-gutter text-sm");
/// [`ROW`], its controls wrapping under it when the row is narrow.
pub const ROW_WRAP: StaticClass =
    class!("flex flex-wrap items-center justify-between gap-gutter py-gutter text-sm");
pub(crate) const CHOICE: StaticClass = class!(
    "inline-flex h-control items-center rounded-none border-0 px-3 text-sm text-muted-foreground transition-colors hover:text-foreground aria-pressed:bg-secondary aria-pressed:text-foreground"
);

const SEGMENT: StaticClass = class!(
    "inline-flex size-control items-center justify-center rounded-none border-0 text-muted-foreground transition-colors hover:text-foreground aria-pressed:bg-secondary aria-pressed:text-foreground"
);
pub const SELECT: StaticClass = class!(
    "select-menu h-control rounded-full border border-input bg-card px-2 text-sm text-foreground"
);
const TRIGGER: StaticClass = class!(
    "group inline-flex h-control max-w-full min-w-0 shrink cursor-pointer items-center gap-2 overflow-hidden text-sm focus-visible:outline-2"
);

// ── icons ───────────────────────────────────────────────────────────────────

pub const ARROW_LEFT: IconData = iconify_icon!("lucide:arrow-left");
pub const ARROW_RIGHT: IconData = iconify_icon!("lucide:arrow-right");
pub const ARROW_UP: IconData = iconify_icon!("lucide:arrow-up");
pub const BELL: IconData = iconify_icon!("lucide:bell");
pub const BOOK: IconData = iconify_icon!("lucide:book-open");
pub const BOT: IconData = iconify_icon!("lucide:bot-message-square");
pub const BUILDING: IconData = iconify_icon!("lucide:building-2");
pub const BRAIN: IconData = iconify_icon!("lucide:brain");
pub const CHECK: IconData = iconify_icon!("lucide:check");
pub const CHEVRON_DOWN: IconData = iconify_icon!("lucide:chevron-down");
pub const CHEVRON_RIGHT: IconData = iconify_icon!("lucide:chevron-right");
pub const CHEVRONS_UP_DOWN: IconData = iconify_icon!("lucide:chevrons-up-down");
pub const COPY: IconData = iconify_icon!("lucide:copy");
pub const CREDIT_CARD: IconData = iconify_icon!("lucide:credit-card");
pub const ELLIPSIS: IconData = iconify_icon!("lucide:ellipsis");
pub const FLASK: IconData = iconify_icon!("lucide:flask-conical");
pub const GAUGE: IconData = iconify_icon!("lucide:gauge");
pub const GITHUB: IconData = iconify_icon!("simple-icons:github");
pub const HISTORY: IconData = iconify_icon!("lucide:history");
pub const HOUSE: IconData = iconify_icon!("lucide:house");
pub const INFO: IconData = iconify_icon!("lucide:info");
pub const KEYBOARD: IconData = iconify_icon!("lucide:keyboard");
pub const LAYOUT_DASHBOARD: IconData = iconify_icon!("lucide:layout-dashboard");
pub const LIST_INDENT_DECREASE: IconData = iconify_icon!("lucide:list-indent-decrease");
pub const LIST_INDENT_INCREASE: IconData = iconify_icon!("lucide:list-indent-increase");
pub const LOG_OUT: IconData = iconify_icon!("lucide:log-out");
pub const MAXIMIZE: IconData = iconify_icon!("lucide:maximize-2");
pub const MENU: IconData = iconify_icon!("lucide:menu");
pub const MESSAGE_SQUARE: IconData = iconify_icon!("lucide:message-square");
pub const MINIMIZE: IconData = iconify_icon!("lucide:minimize-2");
pub const MINUS: IconData = iconify_icon!("lucide:minus");
pub const MONITOR: IconData = iconify_icon!("lucide:monitor");
pub const MOON: IconData = iconify_icon!("lucide:moon");
pub const PLUS: IconData = iconify_icon!("lucide:plus");
pub const SEARCH: IconData = iconify_icon!("lucide:search");
pub const SETTINGS: IconData = iconify_icon!("lucide:settings");
pub const SHIELD: IconData = iconify_icon!("lucide:shield-check");
pub const SHIELD_ALERT: IconData = iconify_icon!("lucide:shield-alert");
pub const SLIDERS: IconData = iconify_icon!("lucide:sliders-horizontal");
pub const SQUARE: IconData = iconify_icon!("lucide:square");
pub const TERMINAL: IconData = iconify_icon!("lucide:square-terminal");
pub const SQUARE_ROUND_CORNER: IconData = iconify_icon!("lucide:square-round-corner");
pub const SUN: IconData = iconify_icon!("lucide:sun");
pub const TRASH: IconData = iconify_icon!("lucide:trash-2");
pub const USER: IconData = iconify_icon!("lucide:user");
pub const USER_PLUS: IconData = iconify_icon!("lucide:user-plus");
pub const USERS: IconData = iconify_icon!("lucide:users");
pub const X: IconData = iconify_icon!("lucide:x");

// ── constants ───────────────────────────────────────────────────────────────

/// The assistant window's grips: the right edge lies wholly outside, clear of
/// the conversation's scrollbar; a corner is the larger target.
const ASSISTANT_EDGES: &[(&str, &str)] = &[
    ("n", "inset-x-3 -top-1 h-2 cursor-ns-resize"),
    ("s", "inset-x-3 -bottom-1 h-2 cursor-ns-resize"),
    ("e", "inset-y-3 -right-1.5 w-1.5 cursor-ew-resize"),
    ("w", "inset-y-3 -left-1 w-2 cursor-ew-resize"),
    ("nw", "-top-1.5 -left-1.5 size-4 cursor-nwse-resize"),
    ("se", "-right-1.5 -bottom-1.5 size-4 cursor-nwse-resize"),
    ("ne", "-top-1.5 -right-1.5 size-4 cursor-nesw-resize"),
    ("sw", "-bottom-1.5 -left-1.5 size-4 cursor-nesw-resize"),
];

/// Every `std::env::consts::ARCH` and `OS` Rust lists: all the CLI can say it
/// runs on, so nothing else a client says is shown.
const CLI_ARCHITECTURES: &[&str] = &[
    "aarch64",
    "arm",
    "csky",
    "hexagon",
    "loongarch32",
    "loongarch64",
    "m68k",
    "mips",
    "mips32r6",
    "mips64",
    "mips64r6",
    "powerpc",
    "powerpc64",
    "riscv32",
    "riscv64",
    "s390x",
    "sparc",
    "sparc64",
    "x86",
    "x86_64",
];
const CLI_SYSTEMS: &[&str] = &[
    "aix",
    "android",
    "apple",
    "dragonfly",
    "emscripten",
    "espidf",
    "fortanix",
    "freebsd",
    "fuchsia",
    "haiku",
    "hermit",
    "horizon",
    "hurd",
    "illumos",
    "ios",
    "l4re",
    "linux",
    "macos",
    "netbsd",
    "nto",
    "openbsd",
    "qnx",
    "redox",
    "solaris",
    "solid_asp3",
    "tvos",
    "uefi",
    "vexos",
    "visionos",
    "vita",
    "vxworks",
    "wasi",
    "watchos",
    "windows",
    "xous",
];

const CORNERS: &[Segment] = &[
    Segment {
        value: Corners::Rounded.as_str(),
        name: "Rounded",
        title: "Rounded corners",
        glyph: SQUARE_ROUND_CORNER,
        class: Corners::Rounded.class(),
    },
    Segment {
        value: Corners::Sharp.as_str(),
        name: "Sharp",
        title: "Sharp corners",
        glyph: SQUARE,
        class: Corners::Sharp.class(),
    },
];

/// How many rows a page's list shows before its search finds the rest.
pub const LIST_SHOWN: i64 = 100;
const THEMES: &[Segment] = &[
    Segment {
        value: Theme::System.as_str(),
        name: "System",
        title: "System theme",
        glyph: MONITOR,
        class: Theme::System.class(),
    },
    Segment {
        value: Theme::Light.as_str(),
        name: "Light",
        title: "Light theme",
        glyph: SUN,
        class: Theme::Light.class(),
    },
    Segment {
        value: Theme::Dark.as_str(),
        name: "Dark",
        title: "Dark theme",
        glyph: MOON,
        class: Theme::Dark.class(),
    },
];

// The pack's `masters/wordmark.svg`, its baseline at y = 0.
const WORD: &str = "M171.5 -1000H343V-700H514.5V-545.65H343V0H171.5V-545.65H0V-700H171.5ZM1250.01 -455.18A347.88 360.5 0 1 0 1198.56 -137.9H917.26A166.09 202.72 0 0 1 756.13 -300.83H1261.89A347.88 360.5 0 0 0 1250.01 -455.18ZM775.27 -455.18A166.09 202.72 0 0 1 1059.25 -455.18ZM1378.34 -1000H1549.84V0H1378.34ZM1700.75 -700H1996.59A295.84 295.84 0 0 1 2203.79 -615.32A295.84 304.24 0 0 1 2712.6 -404.16V0H2541.1V-404.16C2541.1 -503.2 2503.8 -545.65 2416.77 -545.65C2329.73 -545.65 2292.43 -503.2 2292.43 -404.16V0H2120.93V-404.16C2120.93 -503.2 2083.63 -545.65 1996.59 -545.65C1909.56 -545.65 1872.25 -503.2 1872.25 -404.16V0H1700.75ZM3181.15 -710.5A360.5 360.5 0 1 1 3181.15 10.5A360.5 360.5 0 1 1 3181.15 -710.5ZM3181.15 -552.72A178.71 202.72 0 1 0 3181.15 -147.28A178.71 202.72 0 1 0 3181.15 -552.72ZM3651.41 -700H3968.68A317.27 317.27 0 0 1 4285.96 -382.73V0H4114.46V-382.73C4114.46 -496.77 4070.73 -545.65 3968.68 -545.65C3866.64 -545.65 3822.91 -496.77 3822.91 -382.73V0H3651.41ZM4438.59 -700H4610.09V0H4438.59ZM4434.31 -1000H4614.38V-819.92H4434.31Z";

// ── preferences ─────────────────────────────────────────────────────────────

/// A choice kept in a cookie, as an enum of its values, with the form field
/// that saves it and its cookie. The first value is the default, and stands
/// for a cookie holding anything it does not offer.
macro_rules! preference {
    (
        $(#[$doc:meta])*
        $name:ident: $field:literal in $cookie:literal {
            $($variant:ident = $value:literal),+ $(,)?
        }
    ) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const FIELD: &'static str = $field;
            pub const COOKIE: &'static str = $cookie;
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $value),+
                }
            }

            /// This browser's choice.
            pub fn saved(cx: &Cx) -> Self {
                cookies(cx)
                    .get(Self::COOKIE)
                    .and_then(|c| c.value().parse().ok())
                    .unwrap_or(Self::ALL[0])
            }
        }

        impl std::str::FromStr for $name {
            type Err = ();

            fn from_str(s: &str) -> std::result::Result<Self, ()> {
                Self::ALL.iter().copied().find(|v| v.as_str() == s).ok_or(())
            }
        }
    };
}

preference!(
    Corners: "corners" in "telmoni_corners" {
        Rounded = "rounded",
        Sharp = "sharp",
    }
);

impl Corners {
    /// The root element's class for it.
    pub const fn class(self) -> Option<&'static str> {
        match self {
            Self::Rounded => None,
            Self::Sharp => Some("theme-sharp"),
        }
    }
}

preference!(
    /// Single-letter keyboard shortcuts.
    LetterKeys: "letter_keys" in "telmoni_letter_keys" {
        On = "on",
        Off = "off",
    }
);

preference!(
    /// Times shown in the browser's zone rather than UTC.
    LocalTime: "local_time" in "telmoni_local_time" {
        On = "on",
        Off = "off",
    }
);

preference!(
    /// The console's rail: open, or closed to its icons.
    Nav: "nav" in "telmoni_nav" {
        Expanded = "expanded",
        Collapsed = "collapsed",
    }
);

preference!(
    /// The colours: the browser's own light or dark, or one chosen.
    Theme: "theme" in "telmoni_theme" {
        System = "system",
        Light = "light",
        Dark = "dark",
    }
);

impl Theme {
    /// The root element's class for it; none follows the browser.
    pub const fn class(self) -> Option<&'static str> {
        match self {
            Self::System => None,
            Self::Light => Some("light"),
            Self::Dark => Some("dark"),
        }
    }
}

// ── types ───────────────────────────────────────────────────────────────────

/// One thing search can find: what it is called, where it is, and what kind
/// of thing it is.
struct Found {
    label: String,
    href: String,
    kind: &'static str,
}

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

/// One row of the rail. `key` is the letter after `g` that reaches it
/// (console.js); unique within a rail.
#[derive(Clone)]
struct RailItem {
    title: &'static str,
    href: String,
    icon: IconData,
    active: bool,
    key: &'static str,
}

/// The rail's rows under one heading; none for the rows above the first.
struct RailSection {
    heading: Option<&'static str>,
    items: Vec<RailItem>,
}

/// The section a console page shows, declared on the page (`with(…)`) for
/// its title to name.
pub struct Section(pub &'static str);

/// One segment of a switch: its value, its words, its glyph, and the class
/// it puts on the root element.
struct Segment {
    value: &'static str,
    /// Its name where the choice is already named, as in the Appearance submenu.
    name: &'static str,
    title: &'static str,
    glyph: IconData,
    class: Option<&'static str>,
}

// ── components ──────────────────────────────────────────────────────────────

/// A button that asks first: it opens a small popover saying what will
/// happen, whose own button submits `child` (the form's hidden fields) to
/// `action` (this page by default). It is the word `label`, or `glyph` named
/// by it; `form` reaches the form, for a script of its own. Works without
/// JavaScript (the popover is HTML's).
#[component]
pub async fn confirm(
    cx: &Cx,
    label: &'static str,
    #[into] question: Cow<'static, str>,
    #[default] danger: bool,
    #[default] action: Option<String>,
    #[default] glyph: Option<IconData>,
    #[default] mut form: Attributes,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    // The button and its popover share an id of this confirmation's own.
    let id = element_id(cx);
    Ok(view! {
        if let Some(glyph) = glyph {
            <button
                type="button"
                popovertarget=(&id)
                aria-label=(label)
                title=(label)
                class=(ICON_BUTTON)
            >
                icon(data: glyph, attrs: attributes! { class="size-icon" })
            </button>
        } else {
            <button type="button" popovertarget=(&id) class=(QUIET)>(label)</button>
        }
        <div
            id=(&id)
            popover="auto"
            role="alertdialog"
            aria-label=(label)
            class=(class!(MENU_BOX, "menu-end w-72 px-gutter py-gutter"))
        >
            <p class="text-sm">(question)</p>
            <form
                method="post"
                action=(action)
                class=(class!(
                    "mt-gutter flex justify-end gap-gutter",
                    form.remove("class"),
                ))
                (form)
            >
                (child)
                <button
                    type="button"
                    popovertarget=(&id)
                    popovertargetaction="hide"
                    class=(SECONDARY_BUTTON)
                >
                    "Cancel"
                </button>
                <button type="submit" class=(if danger { DANGER } else { BUTTON })>
                    (label)
                </button>
            </form>
        </div>
    })
}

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
    // The assistant's window. Signals, so it stays as it was while pages
    // change in place; a page loaded afresh opens it from `?assistant=`.
    let page_path = links::here_without_panel(cx);
    let opened = assistant::opened(cx);
    let open_at_first = opened.is_some();
    let (first_conversation, first_history) =
        opened.map_or((String::new(), false), |o| (o.conversation, o.history));
    let back_from_history = if first_conversation.is_empty() {
        "new".to_owned()
    } else {
        first_conversation.clone()
    };
    let open = signal(cx, move || open_at_first);
    let conversation = signal(cx, move || first_conversation);
    let history = signal(cx, move || first_history);
    let notice = signal(cx, String::new);
    let full = signal(cx, || false);
    // Only in a workspace: the person's own pages are no place to ask from.
    let (workspace, workspace_name) = match (&here.workspace, here.place) {
        (Some(o), Some(Place::Workspace)) => (o.id.to_string(), o.name.clone()),
        _ => (String::new(), String::new()),
    };
    let at = assistant::Where {
        workspace,
        workspace_name,
        here: page_path.clone(),
    };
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
                <aside
                    id="console-sidebar"
                    aria-label="Console sidebar"
                    :data-open=$(if drawer.get() { "true" } else { "false" })
                    class="fixed top-console-header bottom-0 left-0 z-40 flex w-72 min-h-0 flex-col overflow-hidden bg-sidebar max-md:hidden max-md:data-[open=true]:flex max-md:data-[open=true]:shadow-drawer md:static md:w-sidebar md:shrink-0 md:border-r md:border-sidebar-border md:group-data-[collapsed=true]/console:w-sidebar-collapsed"
                >
                    <nav
                        aria-label="Main"
                        class="min-h-0 flex-1 overflow-y-auto p-page"
                    >
                        #[key(section.heading.unwrap_or_default())]
                        for section in &sections {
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
                    match creating {
                        Some(Create::Invite) => {
                            if let Some(workspace) = &here.workspace {
                                invite_panel(workspace: workspace)
                            }
                        }
                        Some(Create::Workspace) => {
                            create_workspace_panel()
                        }
                        None => {

                        }
                    }
                </div>
            </div>
            // The assistant floats over the console without shutting it off,
            // after the page in keyboard order. console.js moves and sizes it
            // by its title bar and edges, and remembers where it was left.
            <div
                id="assistant"
                :hidden=$(!open.get())
                :data-mode=$(if full.get() { "full" } else { "float" })
                class="group/assistant fixed z-[55]"
            >
                <section
                    id="assistant-window"
                    role="dialog"
                    aria-modal="false"
                    aria-labelledby="assistant-title"
                    tabindex="-1"
                    class="flex size-full flex-col overflow-hidden rounded-menu border border-border bg-card text-card-foreground shadow-menu outline-none"
                >
                    <div
                        data-assistant-bar=""
                        class="flex shrink-0 items-center gap-gutter p-gutter select-none"
                    >
                        <h2
                            id="assistant-title"
                            class="flex min-w-0 items-center gap-gutter text-base font-medium"
                        >
                            <span class="truncate">"Assistant"</span>
                        </h2>
                        <div class="ml-auto flex shrink-0 items-center gap-0.5">
                            <a
                                href=(links::with_assistant(&page_path, "new"))
                                aria-label="New conversation"
                                title="New conversation"
                                @click=$(|e: Event| {
                                    e.prevent_default();
                                    conversation.set("".to_owned());
                                    history.set(false);
                                    notice.set("".to_owned());
                                })
                                class=(ICON_BUTTON)
                            >
                                icon(data: PLUS, attrs: attributes! { class="size-icon" })
                            </a>
                            <a
                                href=(links::with_assistant(
                                    &page_path,
                                    if first_history { &back_from_history } else { "history" },
                                ))
                                :aria-label=$(if history.get() {
                                    "Back to the conversation"
                                } else {
                                    "Conversation history"
                                })
                                :title=$(if history.get() {
                                    "Back to the conversation"
                                } else {
                                    "Conversation history"
                                })
                                :data-history=$(if history.get() {
                                    "true"
                                } else {
                                    "false"
                                })
                                @click=$(|e: Event| {
                                    e.prevent_default();
                                    history.toggle();
                                })
                                class=(class!(ICON_BUTTON, "group/history"))
                            >
                                icon(
                                    data: HISTORY,
                                    attrs: attributes! {
                                        class="size-icon group-data-[history=true]/history:hidden"
                                    }
                                )
                                icon(
                                    data: MESSAGE_SQUARE,
                                    attrs: attributes! {
                                        class="hidden size-icon group-data-[history=true]/history:block"
                                    }
                                )
                            </a>
                            <button
                                type="button"
                                data-assistant-size=""
                                :aria-label=$(if full.get() {
                                    "Exit full size"
                                } else {
                                    "Full size"
                                })
                                :title=$(if full.get() {
                                    "Exit full size"
                                } else {
                                    "Full size"
                                })
                                @click=$(|_e: Event| full.toggle())
                                class=(ICON_BUTTON)
                            >
                                icon(
                                    data: MAXIMIZE,
                                    attrs: attributes! {
                                        class="size-icon group-data-[mode=full]/assistant:hidden"
                                    }
                                )
                                icon(
                                    data: MINIMIZE,
                                    attrs: attributes! {
                                        class="hidden size-icon group-data-[mode=full]/assistant:block"
                                    }
                                )
                            </button>
                            <a
                                href=(&page_path)
                                data-assistant-close=""
                                aria-label="Minimize the assistant"
                                title="Minimize"
                                @click=$(|e: Event| {
                                    e.prevent_default();
                                    open.set(false);
                                })
                                class=(ICON_BUTTON)
                            >
                                icon(data: MINUS, attrs: attributes! { class="size-icon" })
                            </a>
                        </div>
                    </div>
                    assistant::assistant_body(
                        at: at,
                        open: open.clone(),
                        conversation: conversation.clone(),
                        history: history.clone(),
                        notice: notice.clone()
                    )
                </section>
                // Grips straddling each edge and corner; none at full size.
                #[key(*edge)]
                for (edge, place) in ASSISTANT_EDGES {
                    <div
                        data-assistant-edge=(*edge)
                        aria-hidden="true"
                        class=(class!(
                            "absolute touch-none group-data-[mode=full]/assistant:hidden",
                            *place,
                        ))
                    ></div>
                }
            </div>
            if let Some(message) = flashed {
                toast(message: message)
            }
            shortcuts(rail: &rail)
        </div>
    })
}

/// Copies `value` to the clipboard, and says so for a moment (console.js).
#[component]
pub async fn copy_button(cx: &Cx, value: &str, label: &str) -> Result<impl View> {
    Ok(view! {
        <button
            type="button"
            data-copy=(value)
            aria-label=(label)
            title=(label)
            class="relative inline-flex h-control shrink-0 cursor-pointer items-center gap-1.5 rounded-full px-2 text-sm text-muted-foreground hover:bg-accent hover:text-foreground"
        >
            icon(data: COPY, attrs: attributes! { class="size-icon" })
            <span
                data-copied=""
                role="status"
                hidden=""
                class="absolute right-0 top-full z-10 mt-1 w-max max-w-64 rounded-md bg-popover p-2 text-left text-xs text-popover-foreground shadow-menu"
            >
                "Copied"
            </span>
        </button>
    })
}

#[component]
pub async fn corners_toggle(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        segmented(
            label: "Corners",
            field: Corners::FIELD,
            current: Corners::saved(cx).as_str(),
            options: CORNERS
        )
    })
}

#[component]
async fn create_workspace_panel(cx: &Cx) -> Result<impl View> {
    // On `/new` the panel is the page, so closing it goes home.
    let close = if links::is_new_workspace(cx) {
        links::home(cx)
    } else {
        links::here_without_panel(cx)
    };
    Ok(view! {
        side_panel(
            icon_data: BUILDING,
            title: "New workspace",
            summary: "A workspace holds what a team shares, and the people it is shared with.",
            action: links::new_workspace(cx),
            submit: "Create workspace",
            close: close,
            if let Some(note) = auth(cx).workspace_creation_note() {
                <p class="px-gutter py-gutter text-sm text-muted-foreground">(note)</p>
            }
            request_field()
            panel_name(
                id: "workspace-name",
                label: "Name",
                placeholder: "Acme",
                hint: "What everyone in it sees."
            )
            panel_row(label: "Your role", <span>"Owner, with every right in it."</span>)
        )
    })
}

/// Says a list is cut short and how to reach the rest; nothing while it is
/// whole.
#[component]
pub async fn cut_short(cx: &Cx, shown: usize, total: usize) -> Result<impl View> {
    Ok(view! {
        if total > shown {
            <p class="text-sm text-muted-foreground">
                "Showing "
                (shown)
                " of "
                (total)
                ". Search by name or email to find someone."
            </p>
        }
    })
}

/// Public navigation still offers sign-in when the session lookup fails.
pub(crate) async fn visitor_is_signed_in(cx: &Cx) -> bool {
    me(cx).await.is_ok_and(|person| person.is_some())
}

#[component]
async fn public_logo(cx: &Cx, #[default] mark_only: bool) -> Result<impl View> {
    Ok(view! {
        <a
            (links::nav(cx, links::splash(cx)))
            aria-label="Telmoni"
            class="flex h-6 shrink-0 items-center transition-opacity hover:opacity-75"
        >
            lockup(mark_only: mark_only)
        </a>
    })
}

#[component]
async fn docs_brand(cx: &Cx, docs: bool) -> Result<impl View> {
    let signed_in = visitor_is_signed_in(cx).await;
    let console = if signed_in {
        links::home(cx)
    } else {
        links::login_plain(cx)
    };
    let self_hosting = docs && links::is_doc(cx, "self-hosting");
    let docs_current = docs && !self_hosting;
    Ok(view! {
        <div class="group/docs flex items-center gap-2.5">
            public_logo(mark_only: true)
            <button
                type="button"
                popovertarget="docs-site-menu"
                aria-label="Documentation menu"
                class="inline-flex h-6 shrink-0 cursor-pointer items-center whitespace-nowrap rounded-full bg-muted text-sm font-medium text-foreground hover:bg-muted/80"
            >
                <span class="px-2">
                    (if self_hosting { "Self-host" } else { "Docs" })
                </span>
                <span
                    class="flex h-full items-center border-l border-background px-1.5 text-muted-foreground"
                >
                    icon(
                        data: CHEVRON_DOWN,
                        attrs: attributes! {
                            class="size-icon group-has-[:popover-open]/docs:rotate-180"
                        }
                    )
                </span>
            </button>
            <nav
                id="docs-site-menu"
                popover="auto"
                aria-label="Documentation sections"
                class=(class!(MENU_BOX, "w-40!"))
            >
                <a
                    (links::nav(cx, links::docs(cx)))
                    aria-current=(docs_current.then_some("true"))
                    class=(MENU_ITEM)
                >
                    <span class="flex-1">"Docs"</span>
                    if docs_current {
                        icon(data: CHECK, attrs: attributes! { class=(MUTED_ICON) })
                    }
                </a>
                <a
                    (links::nav(cx, links::doc(cx, "self-hosting")))
                    aria-current=(self_hosting.then_some("page"))
                    class=(MENU_ITEM)
                >
                    <span class="flex-1">"Self-hosting"</span>
                    if self_hosting {
                        icon(data: CHECK, attrs: attributes! { class=(MUTED_ICON) })
                    }
                </a>
                <div class=(MENU_SEPARATOR)></div>
                <a
                    (if signed_in {
                        links::nav(cx, console)
                    } else {
                        attributes! { href=(console) }
                    })
                    class=(MENU_ITEM)
                >
                    "Console"
                </a>
            </nav>
        </div>
    })
}

/// A settings page's ID card: the id, and a button that copies it.
#[component]
pub async fn id_card(
    cx: &Cx,
    title: &'static str,
    copy: &'static str,
    id: String,
) -> Result<impl View> {
    Ok(view! {
        section_card(
            title: title,
            description: "For support, and anything that needs to name it exactly.",
            <div class="flex items-center gap-1">
                <code class="font-mono">(&id)</code>
                copy_button(value: &id, label: copy)
            </div>
        )
    })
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

/// The confirmation replaces the fields so the one-time link stays visible.
#[component]
async fn invite_panel(cx: &Cx, workspace: &WorkspaceSummary) -> Result<impl View> {
    let made = match notice(cx) {
        Some(Notice::InviteMade { link, to }) => Some((link, to)),
        _ => None,
    };
    let refused = refusal(cx, "email");
    let lasting = telmoni_mail::lasting(telmoni_auth::service::INVITE_TTL_HOURS);
    let summary = if made.is_some() {
        format!("The invitation works once, for {lasting}.")
    } else {
        format!(
            "Send an invitation to an address, or leave it blank for a link to pass on. Either works once, for {lasting}."
        )
    };
    Ok(view! {
        side_panel(
            icon_data: USERS,
            title: if made.is_some() { "Invitation created" } else { "Invite member" },
            summary: &summary,
            action: links::create_invite(cx, workspace.id),
            submit: "Invite",
            close: links::here_without_panel(cx),
            complete: made.is_some(),
            if let Some((link, to)) = made {
                panel_row(
                    label: "Invitation link",
                    id: Some("invite-link"),
                    <textarea
                        id="invite-link"
                        readonly=""
                        rows="3"
                        data-invite-link=""
                        class="w-full max-w-md resize-none break-all rounded-md border border-input bg-secondary px-3 py-2 font-mono text-xs"
                    >
                        (link)
                    </textarea>
                    <div class="flex flex-wrap items-center gap-gutter">
                        copy_button(value: link.as_str(), label: "Copy link")
                        <p class="text-muted-foreground">
                            match to {
                                Some((to, Delivery::Sent)) => {
                                    "Sent to "
                                    (to)
                                    ". The link is also here, shown only once."
                                }
                                Some((to, Delivery::NoTransport)) => {
                                    "Mail isn't set up here: send this link to "
                                    (to)
                                    " yourself. It is shown only once."
                                }
                                Some((to, Delivery::Failed)) => {
                                    "The mail didn't go: send this link to "
                                    (to)
                                    " yourself. It is shown only once."
                                }
                                Some((to, Delivery::Uncertain)) => {
                                    "The mail to "
                                    (to)
                                    " may not have gone: if it doesn't arrive, send this link yourself. It is shown only once."
                                }
                                None => {
                                    "Copy this link now; it is shown only once."
                                }
                            }
                        </p>
                    </div>
                )
            } else {
                <input type="hidden" name="intent" value="invite">
                request_field()
                panel_row(
                    label: "Email",
                    id: Some("invite-email"),
                    <input
                        id="invite-email"
                        type="email"
                        name="email"
                        value=(typed(cx, "email"))
                        autocomplete="off"
                        autofocus=""
                        placeholder="name@example.com"
                        aria-invalid=(refused.is_some().then_some("true"))
                        class=(class!(INPUT, "max-w-md"))
                    >
                    field_hint(
                        refused: refused,
                        hint: "Optional. Mailed to them when mail is set up."
                    )
                )
                panel_row(
                    label: "Role",
                    id: Some("invite-role"),
                    <select
                        id="invite-role"
                        name="role"
                        class=(class!(SELECT, "max-w-md"))
                    >
                        #[key(role.as_str())]
                        for role in Role::ASSIGNABLE {
                            <option
                                value=(role.as_str())
                                selected=(role.as_str()
                                    == typed(cx, "role").unwrap_or(Role::Member.as_str()))
                            >
                                (role.as_str())
                            </option>
                        }
                    </select>
                )
            }
        )
    })
}

/// A list's search: a form that asks its own page (`action`) again for the
/// rows holding what is typed.
#[component]
pub async fn list_search(cx: &Cx, action: String, label: &'static str) -> Result<impl View> {
    let search = links::search(cx)?;
    Ok(view! {
        <form
            method="get"
            action=(&action)
            role="search"
            class="flex items-center gap-gutter"
        >
            <input
                type="search"
                name="q"
                value=(search)
                autocomplete="off"
                placeholder="Search by name or email"
                aria-label=(label)
                class=(class!(INPUT, "min-w-0 sm:max-w-sm"))
            >
            <button type="submit" class=(SECONDARY_BUTTON)>"Search"</button>
            if !search.is_empty() {
                <a (links::nav(cx, action.clone())) class=(QUIET)>"Clear"</a>
            }
        </form>
    })
}

/// The brand pack's lockup: the mark and the drawn word. Brand art, not an
/// icon, so it is drawn here rather than taken from a set.
#[component]
pub async fn lockup(
    cx: &Cx,
    #[default("h-6 w-auto")] class: &'static str,
    #[default] mark_only: bool,
) -> Result<impl View> {
    Ok(view! {
        <svg
            viewBox=(if mark_only {
                "0 -820 1070.1 827.35"
            } else {
                "0 -820 4546.17 827.35"
            })
            preserveAspectRatio="xMinYMin slice"
            aria-hidden="true"
            class=(class!("overflow-visible", class))
        >
            <g transform="translate(0 -820) scale(0.82)">
                <rect x="200" y="0" width="200" height="1000" fill="currentColor"></rect>
                <rect x="0" y="300" width="400" height="180" fill="currentColor"></rect>
                <path
                    d="M300 300H525A325 325 0 0 1 850 625V1000H650V625C650 523.5 612.5 480 525 480C437.5 480 400 523.5 400 625H300Z"
                    fill="currentColor"
                ></path>
                <path
                    d="M650 625A325 337.5 0 0 1 1300 625V720H1100V625C1100 523.5 1062.5 480 975 480C887.5 480 850 523.5 850 625Z"
                    fill="currentColor"
                ></path>
                <rect x="1095" y="790" width="210" height="210" class="fill-brand-unit"></rect>
            </g>
            if !mark_only {
                <g transform="translate(1316.1 0) scale(0.7)">
                    <path fill="currentColor" d=(WORD)></path>
                </g>
            }
        </svg>
    })
}

/// The compact mark, without the favicon's padding: the rail's brand.
#[component]
pub async fn mark(cx: &Cx, #[default("h-6 w-auto")] class: &'static str) -> Result<impl View> {
    Ok(view! {
        <svg viewBox="0 0 896 704" aria-hidden="true" class=(class)>
            <g transform="translate(-64 -128)">
                <g fill="currentColor">
                    <rect x="192" y="128" width="128" height="704"></rect>
                    <rect x="64" y="320" width="256" height="128"></rect>
                    <path
                        d="M256 320H416A224 224 0 0 1 640 544V832H512V544C512 482.56 477.44 448 416 448C354.56 448 320 482.56 320 544H256Z"
                    ></path>
                    <path
                        d="M512 544A224 224 0 0 1 960 544V640H832V544C832 482.56 797.44 448 736 448C674.56 448 640 482.56 640 544Z"
                    ></path>
                </g>
                <rect x="832" y="704" width="128" height="128" class="fill-brand-unit"></rect>
            </g>
        </svg>
    })
}

/// A page with one thing to say on paper: what happened, in a sentence, and
/// the way on (`child`).
#[component]
pub async fn message_page(
    cx: &Cx,
    title: &'static str,
    #[into] text: Cow<'static, str>,
    #[default] flashed: Option<String>,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        paper_shell(
            flashed: flashed,
            <main
                class=(class!(
                    PUBLIC_FRAME,
                    "flex flex-1 flex-col justify-center gap-gutter py-16",
                ))
            >
                <h1 class="text-2xl">(title)</h1>
                <p class="max-w-prose text-muted-foreground">(text)</p>
                (child)
            </main>
        )
    })
}

/// The account menu: who is signed in, the way home, resources, appearance
/// and sign-out.
#[component]
async fn nav_user(cx: &Cx, me: &Me) -> Result<impl View> {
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
            <a (links::nav(cx, links::settings_account(cx))) class=(MENU_ITEM)>
                icon(data: SETTINGS, attrs: attributes! { class=(MUTED_ICON) })
                "Settings"
            </a>
            <a (links::nav(cx, links::splash(cx))) class=(MENU_ITEM)>
                icon(data: HOUSE, attrs: attributes! { class=(MUTED_ICON) })
                "Home page"
            </a>
            <a
                href=(links::docs(cx))
                target="_blank"
                rel="noreferrer"
                class=(MENU_ITEM)
            >
                icon(data: BOOK, attrs: attributes! { class=(MUTED_ICON) })
                "Docs"
            </a>
            <a
                href=(links::REPO_URL)
                target="_blank"
                rel="noreferrer"
                class=(MENU_ITEM)
            >
                icon(data: GITHUB, attrs: attributes! { class=(MUTED_ICON) })
                "GitHub"
            </a>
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

/// A console page's first row: its title, and its action at the row's end.
#[component]
pub async fn page_header(cx: &Cx, title: &str, #[default] child: Child<'_>) -> Result<impl View> {
    Ok(view! {
        <div class="flex min-h-control w-full min-w-0 items-center gap-gutter">
            <h1 class="min-w-0 truncate text-xl font-medium">(title)</h1>
            <div class="ml-auto flex shrink-0 items-center gap-gutter">(child)</div>
        </div>
    })
}

/// A side panel's row: `label`, then its value, `child`. The label names the
/// field `id` when the value is one.
#[component]
async fn panel_row(
    cx: &Cx,
    label: &'static str,
    #[default] id: Option<&'static str>,
    child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        <div class=(PANEL_ROW)>
            if let Some(id) = id {
                <label for=(id) class=(PANEL_LABEL)>(label)</label>
            } else {
                <span class=(PANEL_LABEL)>(label)</span>
            }
            <div class=(PANEL_VALUE)>(child)</div>
        </div>
    })
}

/// Under a panel's field: why it was refused, or else `hint`.
#[component]
async fn field_hint(cx: &Cx, refused: Option<&str>, hint: &'static str) -> Result<impl View> {
    Ok(view! {
        if let Some(message) = refused {
            <p role="alert" class="text-destructive">(message)</p>
        } else {
            <p class="text-muted-foreground">(hint)</p>
        }
    })
}

/// Shared name validation keeps creation panels consistent.
#[component]
async fn panel_name(
    cx: &Cx,
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    hint: &'static str,
) -> Result<impl View> {
    let refused = refusal(cx, "name");
    Ok(view! {
        panel_row(
            label: label,
            id: Some(id),
            <input
                id=(id)
                type="text"
                name="name"
                value=(typed(cx, "name"))
                required=""
                maxlength=(name_maxlength())
                autocomplete="off"
                autofocus=""
                placeholder=(placeholder)
                aria-invalid=(refused.is_some().then_some("true"))
                class=(class!(INPUT, "max-w-md"))
            >
            field_hint(refused: refused, hint: hint)
        )
    })
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum PaperPage {
    #[default]
    Message,
    Splash,
    Plans,
    Docs,
}

impl PaperPage {
    fn has_site_links(self) -> bool {
        matches!(self, Self::Splash | Self::Plans)
    }
}

/// Public navigation stays above the page so the docs sidebar is free for its table of contents.
#[component]
pub async fn paper_shell(
    cx: &Cx,
    #[default] page: PaperPage,
    #[default] flashed: Option<String>,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    let docs = page == PaperPage::Docs;
    Ok(view! {
        <div
            class=(class!(
                "theme-paper relative flex min-h-svh flex-col bg-background",
                "docs-shell" if docs,
                "site-shell" if page.has_site_links(),
            ))
        >
            <header
                class="sticky top-0 z-50 h-(--public-header) shrink-0 border-b border-border bg-background"
            >
                <div
                    class=(class!(
                        "flex h-full items-center justify-between gap-8",
                        SPLASH_FRAME if page.has_site_links() else PUBLIC_SHELL,
                        PUBLIC_GUTTER if !page.has_site_links(),
                    ))
                >
                    if page.has_site_links() {
                        public_logo()
                    } else {
                        docs_brand(docs: docs)
                    }
                    <nav
                        aria-label="Primary"
                        class="hidden flex-1 items-center gap-6 text-sm lg:flex"
                    >
                        public_links(page: page)
                    </nav>
                    <details class="lg:hidden">
                        <summary
                            aria-label="Menu"
                            class="inline-flex size-control cursor-pointer list-none items-center justify-center rounded-full text-muted-foreground transition-colors hover:text-foreground [&::-webkit-details-marker]:hidden"
                        >
                            icon(data: MENU, attrs: attributes! { class="size-icon" })
                        </summary>
                        <div
                            class=(class!(
                                "absolute inset-x-0 top-full flex max-h-[calc(100svh-var(--public-header))] flex-col gap-6 overflow-y-auto overscroll-contain bg-background px-6 py-6 text-sm shadow-menu sm:px-10",
                                "scroll-fade" if docs,
                            ))
                        >
                            if docs {
                                crate::app::docs::navigation()
                            }
                            <nav
                                aria-label="Primary"
                                class="flex flex-col items-start gap-gutter"
                            >
                                public_links(page: page)
                            </nav>
                            if !page.has_site_links() {
                                footer_credits()
                            }
                        </div>
                    </details>
                </div>
            </header>
            <div class=(class!(PUBLIC_SHELL, "flex flex-1"))>
                if docs {
                    <aside
                        aria-label="Documentation sidebar"
                        class=(class!(
                            PUBLIC_RAIL,
                            "sticky top-(--public-header) hidden h-[calc(100svh-var(--public-header))] shrink-0 flex-col gap-gutter self-start lg:flex",
                        ))
                    >
                        <div class="scroll-fade min-h-0 flex-1 overflow-y-auto">
                            crate::app::docs::navigation()
                        </div>
                        footer_credits()
                    </aside>
                }
                <div class="flex min-w-0 flex-1 flex-col">(child)</div>
            </div>
            if page.has_site_links() {
                site_footer()
            } else if !docs {
                <footer class=(class!(PUBLIC_SHELL, "hidden lg:block"))>
                    <div class=(PUBLIC_RAIL)>footer_credits()</div>
                </footer>
            }
            if let Some(message) = flashed {
                toast(message: message)
            }
        </div>
    })
}

#[component]
async fn footer_credits(
    cx: &Cx,
    #[default] branded: bool,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        <div
            class=(class!(
                "flex gap-4",
                "flex-wrap items-center justify-between" if branded else "flex-col-reverse items-start",
            ))
        >
            <div class="flex items-center gap-3">
                if branded {
                    public_logo(mark_only: true)
                }
                <p class="text-xs text-muted-foreground">
                    "© "
                    (year())
                    " Telmoni"
                </p>
            </div>
            (child)
            <div class="flex flex-wrap items-center gap-gutter">
                theme_toggle()
                corners_toggle()
            </div>
        </div>
    })
}

#[component]
async fn site_footer(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <footer class="border-t border-border">
            <div class=(class!(SPLASH_FRAME, "py-6"))>
                footer_credits(
                    branded: true,
                    <nav
                        aria-label="Footer"
                        class="flex flex-wrap items-center gap-x-5 text-sm"
                    >
                        <a (links::nav(cx, links::docs(cx))) class=(QUIET)>
                            "Documentation"
                        </a>
                        <a
                            href=(links::REPO_URL)
                            target="_blank"
                            rel="noreferrer"
                            class=(QUIET)
                        >
                            "GitHub"
                        </a>
                        <a (links::nav(cx, links::plans(cx))) class=(QUIET)>"Plans"</a>
                    </nav>
                )
            </div>
        </footer>
    })
}

#[component]
async fn public_links(cx: &Cx, page: PaperPage) -> Result<impl View> {
    let signed_in = visitor_is_signed_in(cx).await;
    Ok(view! {
        if page.has_site_links() {
            <a href=(links::docs(cx)) target="_blank" rel="noreferrer" class=(QUIET)>
                "Docs"
            </a>
        }
        <a href=(links::REPO_URL) target="_blank" rel="noreferrer" class=(QUIET)>
            "GitHub"
        </a>
        if page.has_site_links() {
            <a
                (links::nav(cx, links::plans(cx)))
                aria-current=((page == PaperPage::Plans).then_some("page"))
                class=(QUIET)
            >
                "Plans"
            </a>
        }
        <div class="flex flex-wrap items-center gap-gutter lg:ml-auto">
            if signed_in {
                <form method="post" action=(links::logout(cx))>
                    <button type="submit" class=(SECONDARY_BUTTON)>"Sign out"</button>
                </form>
                <a href=(links::home(cx)) class=(SECONDARY_BUTTON)>"Console"</a>
            } else {
                <a href=(links::login_plain(cx)) class=(SECONDARY_BUTTON)>"Sign in"</a>
                <a href=(links::signup(cx)) class=(SECONDARY_BUTTON)>"Sign up"</a>
            }
        </div>
    })
}

/// A settings page's Name card: the name (as typed, after a refusal), saved
/// with the `rename` intent.
#[component]
pub async fn rename_card(
    cx: &Cx,
    label: &'static str,
    description: &'static str,
    name: &str,
) -> Result<impl View> {
    let name = typed(cx, "name").unwrap_or(name);
    Ok(view! {
        section_card(
            title: "Name",
            description: description,
            <form method="post" class="flex flex-col gap-gutter sm:flex-row">
                <input type="hidden" name="intent" value="rename">
                <input
                    type="text"
                    name="name"
                    required=""
                    maxlength=(name_maxlength())
                    value=(name)
                    aria-label=(label)
                    class=(INPUT)
                >
                <button type="submit" class=(BUTTON)>"Save"</button>
            </form>
            field_notice(field: "name")
            if matches!(notice(cx), Some(Notice::Saved)) {
                form_notice()
            }
        )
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
async fn workspace_switcher(cx: &Cx, here: &Here) -> Result<impl View> {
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
                <a (links::nav(cx, links::create_workspace_here(cx))) class=(MENU_ITEM)>
                    icon(data: PLUS, attrs: attributes! { class=(MUTED_ICON) })
                    "New workspace"
                </a>
                <a (links::nav(cx, links::settings_workspaces(cx))) class=(MENU_ITEM)>
                    icon(data: SETTINGS, attrs: attributes! { class=(MUTED_ICON) })
                    "Manage workspaces"
                </a>
            </div>
        </div>
    })
}

/// A role, as the switcher and lists show it; `data-role` names it for the
/// browser suite, whatever the badge's text or place.
#[component]
pub async fn role_badge(cx: &Cx, role: Role) -> Result<impl View> {
    Ok(view! { <span data-role=(role.as_str()) class=(BADGE)>(role.as_str())</span> })
}

/// ⌘K: every workspace and the pages here, filtered as you type
/// (console.js). The button names its key.
#[component]
async fn search(cx: &Cx, here: &Here, rail: &[RailItem]) -> Result<impl View> {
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

/// Tables scroll within the card gutter so header and row dividers line up with the outer cells.
#[component]
pub async fn table_card(cx: &Cx, child: Child<'_>) -> Result<impl View> {
    Ok(view! {
        <div class=(class!(CARD, "px-gutter"))>
            <div class="overflow-x-auto">
                <table
                    class="w-full text-sm [&_tr>:first-child]:ps-0 [&_tr>:last-child]:pe-0"
                >
                    (child)
                </table>
            </div>
        </div>
    })
}

/// A settings block: one card holding the heading, what it governs, and the
/// controls, ruled apart.
#[component]
pub async fn section_card(
    cx: &Cx,
    title: &'static str,
    #[default]
    #[into]
    description: Option<&str>,
    #[default] danger: bool,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        <section class=(class!(CARD, "overflow-hidden px-gutter"))>
            <div class="grid gap-1 py-gutter">
                <h2
                    class=(class!("text-base font-medium", "text-destructive" if danger))
                >
                    (title)
                </h2>
                if let Some(description) = description {
                    <p class="text-sm text-muted-foreground">(description)</p>
                }
            </div>
            <div
                class=(class!(
                    "grid gap-gutter border-t py-gutter text-sm",
                    "border-destructive/20" if danger else "border-border",
                ))
            >
                (child)
            </div>
        </section>
    })
}

/// One choice across touching segments. In the browser a press changes the
/// page at once (the root element's class, console.js) and saves the choice
/// in the background, with no reload. Without JavaScript each segment is a
/// submit button of a small form that saves it in a cookie and comes back.
#[component]
async fn segmented(
    cx: &Cx,
    label: &'static str,
    field: &'static str,
    current: &'static str,
    options: &'static [Segment],
) -> Result<impl View> {
    Ok(view! {
        // console.js shows a choice on the page and on every switch for it
        // (by `data-preference`), so a page with two sets keeps them agreed.
        <form
            method="post"
            action=(links::preferences(cx))
            data-preference=(field)
            class="flex w-fit shrink-0 items-center overflow-hidden rounded-full border border-border"
            role="group"
            aria-label=(label)
        >
            <input type="hidden" name="return_to" value=(links::here(cx))>
            #[key(segment.value)]
            for segment in options {
                let value = segment.value;
                <button
                    type="submit"
                    name=(field)
                    value=(value)
                    data-root-class=(segment.class)
                    aria-pressed=(if current == value { "true" } else { "false" })
                    @click=$(async |e: Event| {
                        e.prevent_default();
                        remember_preference(field.to_owned(), value.to_owned()).await;
                    })
                    aria-label=(segment.title)
                    title=(segment.title)
                    class=(SEGMENT)
                >
                    icon(
                        data: segment.glyph.clone(),
                        attrs: attributes! { class="size-icon" }
                    )
                </button>
            }
        </form>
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
async fn shortcuts(cx: &Cx, rail: &[RailItem]) -> Result<impl View> {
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

/// The console's side panel: over the content area, beside the rail, sliding
/// in. Its head names it beside its glyph and ends on Close; its rows are
/// labels beside fields; its foot holds the buttons, as tall as the header.
/// Escape closes it, as Close does (console.js): a link back to the page
/// without it.
#[component]
async fn side_panel(
    cx: &Cx,
    icon_data: IconData,
    title: &'static str,
    summary: &str,
    action: String,
    submit: &'static str,
    close: String,
    #[default] complete: bool,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        <div
            role="dialog"
            aria-modal="false"
            aria-labelledby="side-panel-title"
            data-slot="side-panel"
            class="absolute inset-0 z-30 flex flex-col overflow-hidden bg-background outline-none animate-panel-in"
        >
            <form method="post" action=(action) class="flex min-h-0 flex-1 flex-col">
                <div class="shrink-0 px-gutter">
                    <div class="grid gap-1.5 border-b border-border py-gutter">
                        <div class="flex min-h-control min-w-0 items-center gap-gutter">
                            icon(
                                data: icon_data,
                                attrs: attributes! { class=(MUTED_ICON) }
                            )
                            <h2
                                id="side-panel-title"
                                class="min-w-0 truncate text-base font-medium"
                            >
                                (title)
                            </h2>
                            <a
                                id="side-panel-close"
                                (links::nav(cx, close.clone()))
                                aria-label="Close"
                                title="Close"
                                class="ml-auto flex size-control shrink-0 items-center justify-center rounded-full text-muted-foreground hover:bg-accent hover:text-foreground"
                            >
                                icon(data: X, attrs: attributes! { class="size-icon" })
                            </a>
                        </div>
                        <p class="text-sm text-muted-foreground">(summary)</p>
                    </div>
                </div>
                <div class="min-h-0 flex-1 overflow-y-auto px-gutter">(child)</div>
                <div
                    class="flex h-console-header shrink-0 items-center justify-end gap-gutter border-t border-border px-gutter"
                >
                    if complete {
                        <a (links::nav(cx, close)) class=(BUTTON)>"Done"</a>
                    } else {
                        <button type="submit" class=(BUTTON)>(submit)</button>
                        <a (links::nav(cx, close)) class=(SECONDARY_BUTTON)>"Cancel"</a>
                    }
                </div>
            </form>
        </div>
    })
}

#[component]
pub async fn theme_toggle(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        segmented(
            label: "Theme",
            field: Theme::FIELD,
            current: Theme::saved(cx).as_str(),
            options: THEMES
        )
    })
}

/// The account menu's Appearance row and the submenu it opens against the
/// menu: when the mouse points at the row (console.js), or on a press. The
/// submenu holds the look's two choices, the theme and the corners.
#[component]
async fn appearance_menu(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <button
            type="button"
            popovertarget="appearance-menu"
            popovertargetaction="show"
            data-submenu=""
            class=(MENU_ITEM)
        >
            icon(data: SUN, attrs: attributes! { class=(MUTED_ICON) })
            "Appearance"
            icon(
                data: CHEVRON_RIGHT,
                attrs: attributes! { class=(class!(MUTED_ICON, "ml-auto")) }
            )
        </button>
        <div
            id="appearance-menu"
            popover="auto"
            class=(class!(MENU_BOX, "submenu w-max"))
        >
            menu_choice(
                label: "Theme",
                field: Theme::FIELD,
                current: Theme::saved(cx).as_str(),
                options: THEMES
            )
            <div class=(MENU_SEPARATOR)></div>
            menu_choice(
                label: "Corners",
                field: Corners::FIELD,
                current: Corners::saved(cx).as_str(),
                options: CORNERS
            )
        </div>
    })
}

/// One choice as a menu's rows under its label, ticked where chosen: a switch
/// like [`segmented`] (`form[data-preference]`), so the page takes a press at
/// once and every switch shows it; without JavaScript each row submits.
#[component]
async fn menu_choice(
    cx: &Cx,
    label: &'static str,
    field: &'static str,
    current: &'static str,
    options: &'static [Segment],
) -> Result<impl View> {
    Ok(view! {
        <form
            method="post"
            action=(links::preferences(cx))
            data-preference=(field)
            aria-label=(label)
        >
            <input type="hidden" name="return_to" value=(links::here(cx))>
            <p class=(MENU_LABEL)>(label)</p>
            #[key(segment.value)]
            for segment in options {
                let value = segment.value;
                <button
                    type="submit"
                    name=(field)
                    value=(value)
                    data-root-class=(segment.class)
                    aria-pressed=(if current == value { "true" } else { "false" })
                    @click=$(async |e: Event| {
                        e.prevent_default();
                        remember_preference(field.to_owned(), value.to_owned()).await;
                    })
                    class=(class!(MENU_ITEM, "group"))
                >
                    icon(
                        data: segment.glyph.clone(),
                        attrs: attributes! { class=(MUTED_ICON) }
                    )
                    (segment.name)
                    icon(
                        data: CHECK,
                        attrs: attributes! {
                            class="invisible ml-auto size-icon shrink-0 group-aria-pressed:visible"
                        }
                    )
                </button>
            }
        </form>
    })
}

/// One of the server's instants (`2026-11-08T05:30:00Z`, `telmoni_types::dto`),
/// in the browser's own zone when local time is on (console.js), in UTC
/// otherwise; `date_only` shows just the day of that moment.
#[component]
pub async fn utc_time(cx: &Cx, at: &str, #[default] date_only: bool) -> Result<impl View> {
    let (day, time) = at.split_once('T').unwrap_or((at, ""));
    Ok(view! {
        <time datetime=(at) data-local=(if date_only { "date" } else { "" })>
            (day)
            if !date_only {
                " "
                (time.get(..5).unwrap_or_default())
                " UTC"
            }
        </time>
    })
}

/// The drawn word alone, beside the mark when the rail is open.
#[component]
pub async fn wordmark(cx: &Cx, #[default("h-4 w-auto")] class: &'static str) -> Result<impl View> {
    Ok(view! {
        <svg
            viewBox="0 -1000 4614.38 1010.5"
            aria-hidden="true"
            class=(class!("overflow-visible", class))
        >
            <path fill="currentColor" d=(WORD)></path>
        </svg>
    })
}

// ── helpers ─────────────────────────────────────────────────────────────────

/// How long ago something was, from its seconds, in words.
#[must_use]
pub fn ago(seconds: i64) -> String {
    match seconds {
        ..60 => "less than a minute ago".to_owned(),
        60..120 => "a minute ago".to_owned(),
        120..3_600 => format!("{} minutes ago", seconds / 60),
        3_600..7_200 => "an hour ago".to_owned(),
        7_200..86_400 => format!("{} hours ago", seconds / 3_600),
        86_400..172_800 => "a day ago".to_owned(),
        _ => format!("{} days ago", seconds / 86_400),
    }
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

/// A browser's User-Agent in a few words: "Firefox on Linux".
#[must_use]
pub fn browser_name(user_agent: Option<&str>) -> String {
    let Some(ua) = user_agent else {
        return "An unknown browser".to_owned();
    };
    let browser = [
        ("Edg/", "Edge"),
        ("OPR/", "Opera"),
        ("Firefox/", "Firefox"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ]
    .iter()
    .find(|(mark, _)| ua.contains(mark))
    .map_or("A browser", |(_, name)| name);
    let system = [
        ("Android", "Android"),
        ("iPhone", "iOS"),
        ("iPad", "iPadOS"),
        ("Mac OS X", "macOS"),
        ("Windows", "Windows"),
        ("CrOS", "ChromeOS"),
        ("Linux", "Linux"),
    ]
    .iter()
    .find(|(mark, _)| ua.contains(mark))
    .map(|(_, name)| *name);
    match system {
        Some(system) => format!("{browser} on {system}"),
        None => browser.to_owned(),
    }
}

/// The CLI's User-Agent as "Telmoni CLI 0.3.0 on linux (x86_64)": a version
/// of digits and dots, and Rust's names for its system and architecture.
#[must_use]
pub fn cli_name(user_agent: Option<&str>) -> Option<String> {
    let rest = user_agent?.strip_prefix("telmoni-cli/")?;
    let (version, rest) = rest.split_once(" (")?;
    let (os, arch) = rest.strip_suffix(')')?.split_once("; ")?;
    let numbered = version.len() <= 16
        && version
            .split('.')
            .all(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()));
    (numbered && CLI_SYSTEMS.contains(&os) && CLI_ARCHITECTURES.contains(&arch))
        .then(|| format!("Telmoni CLI {version} on {os} ({arch})"))
}

/// Which create panel stands over the page: `?create=workspace` on any
/// console page, `?create=invite` in a workspace one may invite people to.
fn creating(cx: &Cx, here: &Here) -> Option<Create> {
    let asked = links::console(cx).and_then(|query| query.create);
    // A panel of a workspace's opens only on that workspace's own page.
    let workspace = here
        .workspace
        .as_ref()
        .filter(|_| here.place == Some(Place::Workspace));
    match asked {
        Some(Create::Invite) if workspace.is_some_and(|o| can(o.role, Action::ManageMembers)) => {
            Some(Create::Invite)
        }
        Some(Create::Workspace) => Some(Create::Workspace),
        _ if links::is_new_workspace(cx) => Some(Create::Workspace),
        _ => None,
    }
}

/// When an invitation runs out, in words, from its hours left counted up:
/// days to the nearest one.
#[must_use]
pub fn expires_in(hours: i64) -> String {
    match hours {
        h if h >= 48 => format!("expires in {} days", (h + 12) / 24),
        h if h >= 2 => format!("expires in {h} hours"),
        _ => "expires within the hour".to_owned(),
    }
}

pub use telmoni_types::name::isolate;

/// A form's own id, sent with it: the server acts on a form sent twice once.
#[component]
pub async fn request_field(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <input type="hidden" name="request" value=(RequestId::generate().to_string())>
    })
}

/// What leaving the workspace `name` asks first.
#[must_use]
pub fn leave_question(name: &str) -> String {
    format!(
        "Leave {}? You'll need a new invitation to come back.",
        isolate(name)
    )
}

/// The `maxlength` of a field the server caps at `chars` characters. The
/// browser counts UTF-16 units, and a character is at most two: so the
/// browser never blocks text the server takes, and the server decides.
#[must_use]
pub fn maxlength(chars: usize) -> String {
    (2 * chars).to_string()
}

/// A name field's `maxlength` (`name::MAX_LEN`).
#[must_use]
pub fn name_maxlength() -> String {
    maxlength(telmoni_types::name::MAX_LEN)
}

/// The rail for where the page stands: a workspace's pages, or the person's
/// settings; none elsewhere (`/new`, an invitation). A workspace's dashboard
/// leads; its agents' pages and the pages that run it follow, each under a
/// heading saying so.
fn rail_items(cx: &Cx, here: &Here) -> Vec<RailSection> {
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

/// The year now (UTC), for the copyright line.
fn year() -> i32 {
    OffsetDateTime::now_utc().year()
}

#[cfg(test)]
mod tests {
    use super::{ago, cli_name, expires_in};

    /// Under a minute is said so; after, whole minutes, hours, then days.
    #[test]
    fn how_long_ago_is_said_in_whole_units() {
        for (seconds, words) in [
            (0, "less than a minute ago"),
            (59, "less than a minute ago"),
            (60, "a minute ago"),
            (540, "9 minutes ago"),
            (3_600, "an hour ago"),
            (18_000, "5 hours ago"),
            (86_400, "a day ago"),
            (864_000, "10 days ago"),
        ] {
            assert_eq!(ago(seconds), words, "{seconds}");
        }
    }

    /// The CLI's own User-Agent reads in words; anything else, however close, is none.
    #[test]
    fn only_the_clis_own_user_agent_is_named() {
        for (agent, words) in [
            (
                "telmoni-cli/0.3.0 (linux; x86_64)",
                "Telmoni CLI 0.3.0 on linux (x86_64)",
            ),
            (
                "telmoni-cli/1.12.0 (macos; aarch64)",
                "Telmoni CLI 1.12.0 on macos (aarch64)",
            ),
            (
                "telmoni-cli/0.2.0 (windows; x86)",
                "Telmoni CLI 0.2.0 on windows (x86)",
            ),
        ] {
            assert_eq!(cli_name(Some(agent)).as_deref(), Some(words), "{agent}");
        }
        for agent in [
            "",
            "Mozilla/5.0 (X11; Linux x86_64)",
            "telmoni-cli/0.3.0",
            "telmoni-cli/0.3.0 (linux; x86_64) approved by IT",
            "telmoni-cli/0.3.0 (linux; x86_64; signed)",
            "telmoni-cli/0.3.0 (Linux; x86_64)",
            "telmoni-cli/0.3.0 (your admin; x86_64)",
            "telmoni-cli/1.0.0 (yourlaptop; safe_to_approve)",
            "telmoni-cli/1.0.0 (linux; safe_to_approve)",
            "telmoni-cli/1.0.0 (yourlaptop; x86_64)",
            "telmoni-cli/0.3.0-rc.1 (linux; x86_64)",
            "telmoni-cli/0..3 (linux; x86_64)",
            "telmoni-cli/.3 (linux; x86_64)",
            "telmoni-cli/0.3.0  (linux; x86_64)",
            "telmoni-cli/0.3.0 (linux;x86_64)",
            "telmoni-cli/0.3.0 (linux; x86-64)",
            "telmoni-cli/0.3.0 (linuxlinuxlinuxlinux; x86_64)",
            "telmoni-cli/11111111111111111 (linux; x86_64)",
            "Telmoni-CLI/0.3.0 (linux; x86_64)",
            " telmoni-cli/0.3.0 (linux; x86_64)",
        ] {
            assert_eq!(cli_name(Some(agent)), None, "{agent:?}");
        }
        assert_eq!(cli_name(None), None);
    }

    /// A new week-long invitation reads as a week; an hour and a half as two hours.
    #[test]
    fn an_expiry_reads_as_people_count() {
        for (hours, words) in [
            (168, "expires in 7 days"),
            (150, "expires in 6 days"),
            (48, "expires in 2 days"),
            (47, "expires in 47 hours"),
            (2, "expires in 2 hours"),
            (1, "expires within the hour"),
        ] {
            assert_eq!(expires_in(hours), words, "{hours}");
        }
    }
}
