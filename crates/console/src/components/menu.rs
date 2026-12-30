//! Popover menus: the box and its rows, labels and lists.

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
    class!("menu rounded-sm border-0 bg-menu text-popover-foreground shadow-popup");

pub(super) const MENU_TITLE: StaticClass =
    class!("flex h-control items-center px-2 text-sm font-medium");

pub(super) const MENU_ITEM: StaticClass = class!(
    "flex h-control w-full cursor-pointer items-center gap-4 rounded-sm pr-gutter pl-2 text-left text-sm focus-visible:bg-nav-hover focus-visible:outline-none"
);
pub(super) const MENU_LABEL: StaticClass = class!("px-2 py-1 text-meta text-muted-foreground");
// A menu's rows, scrolling under its label with no scrollbar: an edge with
// more beyond it fades (`.scroll-fade` in main.css).
pub(super) const MENU_LIST: StaticClass = class!("scroll-fade overflow-y-auto overscroll-contain");

/// A menu's row that goes to `href`: its glyph, then its words. An `external`
/// one opens in a new tab; any other changes the page in place.
#[component]
pub(super) async fn menu_link(
    cx: &Cx,
    href: String,
    glyph: IconData,
    label: &'static str,
    #[default] external: bool,
    #[default] icon_class: Option<StaticClass>,
) -> Result<impl View> {
    let icon_class = icon_class.unwrap_or(MUTED_ICON);
    Ok(view! {
        if external {
            <a href=(href) target="_blank" rel="noreferrer" class=(MENU_ITEM)>
                icon(data: glyph, attrs: attributes! { class=(icon_class) })
                (label)
            </a>
        } else {
            <a (links::nav(cx, href)) class=(MENU_ITEM)>
                icon(data: glyph, attrs: attributes! { class=(icon_class) })
                (label)
            </a>
        }
    })
}
