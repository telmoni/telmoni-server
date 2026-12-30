//! Class lists every page shares: buttons, inputs, cards, rows and tables.

use topcoat::view::{StaticClass, class};

pub const BADGE: StaticClass = class!(
    "inline-flex shrink-0 items-center rounded-compact bg-secondary px-2 py-0.5 text-xs font-medium text-secondary-foreground capitalize"
);
pub const BUTTON: StaticClass = class!(
    "inline-flex h-control shrink-0 items-center justify-center whitespace-nowrap rounded-sm border border-button-border button-fill px-4 text-sm font-medium transition-colors disabled:opacity-50"
);
pub const CARD: StaticClass = class!("card rounded-sm bg-card");
/// List dividers share the horizontal inset of the content on each row.
pub const LIST_ROWS: StaticClass = class!("divide-y divide-border px-inset");
/// A card's words when its list is empty, with [`CARD`].
pub const EMPTY: StaticClass =
    class!("px-inset py-8 text-center text-sm text-pretty wrap-anywhere text-muted-foreground");
/// A data table's header row, its heading cells, and a cell holding a time.
pub const TABLE_HEAD: StaticClass = class!("text-left text-meta text-muted-foreground");
pub const TH: StaticClass = class!("px-gutter py-3 font-medium");
pub const TIME_CELL: StaticClass = class!("px-gutter py-2 whitespace-nowrap text-muted-foreground");

pub const DANGER: StaticClass = class!(
    "inline-flex h-control shrink-0 items-center justify-center whitespace-nowrap rounded-sm border border-button-border bg-button-secondary px-4 text-sm text-destructive transition-colors hover:bg-destructive hover:text-destructive-foreground disabled:opacity-50"
);

/// A small square button holding a glyph.
pub const ICON_BUTTON: StaticClass = class!(
    "flex size-control shrink-0 cursor-pointer items-center justify-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground disabled:cursor-not-allowed disabled:opacity-50"
);
pub const INPUT: StaticClass = class!(
    "h-control w-full rounded-sm border border-input bg-card px-3 text-sm text-foreground outline-none placeholder:text-muted-foreground focus-visible:outline-2"
);

pub(crate) const MUTED_ICON: StaticClass = class!("size-icon shrink-0 text-muted-foreground");

pub const SECONDARY_BUTTON: StaticClass = class!(
    "inline-flex h-control shrink-0 items-center justify-center whitespace-nowrap rounded-sm border border-button-border button-fill px-4 text-sm transition-colors"
);

pub const QUIET: StaticClass = class!(
    "min-h-control content-center text-sm text-muted-foreground transition-colors hover:text-foreground disabled:opacity-50"
);

pub const ROW_LINK: StaticClass = class!(
    "-mx-inset flex min-h-control items-center justify-between gap-gutter rounded-sm px-inset text-sm transition-colors hover:bg-nav-hover"
);
/// A list's row: what it is on the left, what can be done on the right.
pub const ROW: StaticClass =
    class!("flex items-center justify-between gap-gutter py-inset text-sm");
/// [`ROW`], its controls wrapping under it when the row is narrow.
pub const ROW_WRAP: StaticClass =
    class!("flex flex-wrap items-center justify-between gap-gutter py-inset text-sm");
pub(crate) const CHOICE: StaticClass = class!(
    "inline-flex h-control items-center rounded-none border-0 px-3 text-sm text-muted-foreground transition-colors hover:text-foreground aria-pressed:bg-secondary aria-pressed:text-foreground"
);

/// The same field width and Save column across account and workspace settings.
pub const SETTING_FORM: StaticClass = class!(
    "grid min-w-0 max-w-[33rem] grid-cols-1 items-center gap-gutter @min-[22rem]:grid-cols-[minmax(0,1fr)_auto] [&>button]:justify-self-start"
);

pub const SELECT: StaticClass = class!(
    "select-menu min-h-control rounded-sm border border-input bg-card px-2 text-sm text-foreground"
);
