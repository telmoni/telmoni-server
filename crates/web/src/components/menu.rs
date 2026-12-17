//! Popover menus: the box and the rows, labels, lists and rules in it.

use topcoat::{
    Result,
    context::Cx,
    icon::{IconData, icon},
    view::{StaticClass, View, attributes, class, component, view},
};

use super::classes::MUTED_ICON;
use crate::links;

// A menu is a native popover under the button that opens it (`.menu` in
// main.css): it opens, closes on Escape or a click elsewhere, and keeps focus
// without any script. Following one of its links closes it too (console.js):
// the page changes in place, which would leave it open.
pub(super) const MENU_BOX: StaticClass =
    class!("menu w-72 rounded-menu border-0 bg-menu py-1 text-popover-foreground shadow-menu");

pub(super) const MENU_ITEM: StaticClass = class!(
    "mx-1 flex h-control w-[calc(100%-0.5rem)] cursor-pointer items-center gap-gutter rounded-full px-gutter text-left text-sm transition-colors hover:bg-accent/50 focus-visible:bg-accent/50 focus-visible:outline-none"
);
// `mx-1` as the rows have, whose highlight it keeps off the menu's edge: what
// is only read starts where they do.
pub(super) const MENU_LABEL: StaticClass =
    class!("mx-1 px-gutter py-1 text-xs text-muted-foreground");
// A switcher's rows, scrolling under its label with no scrollbar: an edge with
// more beyond it fades (`.scroll-fade` in main.css).
pub(super) const MENU_LIST: StaticClass =
    class!("scroll-fade max-h-[min(18rem,45svh)] overflow-y-auto overscroll-contain");
pub(super) const MENU_SEPARATOR: StaticClass = class!("mt-1 mb-[3px] border-t border-border");

/// A menu's row that goes to `href`: its glyph, then its words. An `external`
/// one opens in a new tab; any other changes the page in place.
#[component]
pub(super) async fn menu_link(
    cx: &Cx,
    href: String,
    glyph: IconData,
    label: &'static str,
    #[default] external: bool,
) -> Result<impl View> {
    Ok(view! {
        if external {
            <a href=(href) target="_blank" rel="noreferrer" class=(MENU_ITEM)>
                icon(data: glyph, attrs: attributes! { class=(MUTED_ICON) })
                (label)
            </a>
        } else {
            <a (links::nav(cx, href)) class=(MENU_ITEM)>
                icon(data: glyph, attrs: attributes! { class=(MUTED_ICON) })
                (label)
            </a>
        }
    })
}
