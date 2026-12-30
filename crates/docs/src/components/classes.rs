//! Class lists shared by pages, menus and preference controls.

use topcoat::view::{StaticClass, class};

pub const BUTTON: StaticClass = class!(
    "inline-flex h-control shrink-0 items-center justify-center whitespace-nowrap rounded-sm border border-button-border button-fill px-4 text-sm font-medium transition-colors disabled:opacity-50"
);

pub const SECONDARY_BUTTON: StaticClass = class!(
    "inline-flex h-control shrink-0 items-center justify-center whitespace-nowrap rounded-sm border border-button-border button-fill px-4 text-sm transition-colors"
);

pub const QUIET: StaticClass = class!(
    "inline-flex min-h-control items-center text-sm text-muted-foreground transition-colors hover:text-foreground disabled:opacity-50"
);

pub(crate) const DOCS_ROW: StaticClass = class!(
    "docs-row flex h-control w-full shrink-0 items-center gap-4 rounded-sm pr-gutter pl-2 text-start text-sm"
);
pub(crate) const DOCS_IDLE: StaticClass =
    class!("hover:bg-nav-hover dark:text-muted-foreground dark:hover:text-foreground");
pub(crate) const DOCS_MENU: StaticClass = class!(
    "docs-menu fixed m-0 w-sidebar rounded-sm border-0 bg-card text-sm text-foreground shadow-popup"
);
