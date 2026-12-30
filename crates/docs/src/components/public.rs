//! The public shell, on paper: the docs rail, the footers and the one-message
//! page.

use std::borrow::Cow;

use time::OffsetDateTime;
use topcoat::{
    Result,
    context::Cx,
    icon::icon,
    view::{Child, StaticClass, View, attributes, class, component, view},
};

use super::{
    brand::{mark, wordmark},
    classes::{DOCS_IDLE, DOCS_MENU, DOCS_ROW, QUIET},
    header::{HeaderLinks, SPLASH_FRAME, site_header},
    icons::{
        CHEVRON_DOWN, CHEVRON_RIGHT, GITHUB, LAYOUT_DASHBOARD, LIST_INDENT_DECREASE,
        LIST_INDENT_INCREASE, LOG_IN, LOG_OUT, SEARCH, SUN, USER, USER_PLUS,
    },
    preferences::{appearance_choices, appearance_switches},
};
use crate::{embedded::signed_in, links};

/// Messages use a narrower reading frame.
const PUBLIC_FRAME: StaticClass =
    class!("mx-auto w-full max-w-6xl px-gutter md:px-10 lg:px-12 xl:px-16");
const MESSAGE_HEADER: StaticClass = class!("mx-auto w-full max-w-(--public-shell) px-edge");
const PUBLIC_SHELL: StaticClass = class!("mx-auto w-full max-w-(--public-shell)");
const PUBLIC_RAIL: StaticClass = class!("w-(--public-rail) py-6 pl-6 pr-4");

#[component]
async fn footer_logo(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <a
            href=(links::home(cx))
            aria-label="Telmoni"
            class="flex h-control shrink-0 items-center transition-opacity hover:opacity-75"
        >
            mark()
        </a>
    })
}

/// A page with one thing to say on paper: what happened, in a sentence, and
/// the way on (`child`).
#[component]
pub async fn message_page(
    cx: &Cx,
    title: &'static str,
    #[into] text: Cow<'static, str>,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        paper_shell(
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

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum PaperPage {
    #[default]
    Message,
    Splash,
}

impl PaperPage {
    fn has_site_footer(self) -> bool {
        self == Self::Splash
    }
}

/// The header and footer for pages without a sidebar.
#[component]
pub async fn paper_shell(
    cx: &Cx,
    #[default] page: PaperPage,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        <div
            class=(class!(
                "theme-paper relative flex min-h-svh flex-col bg-background",
                "site-shell" if page.has_site_footer(),
            ))
        >
            if page.has_site_footer() {
                site_header(links: links::header(cx))
            } else {
                site_header(
                    links: HeaderLinks {
                        docs: None,
                        pages: Vec::new(),
                        ..links::header(cx)
                    },
                    frame: MESSAGE_HEADER,
                    footer_credits()
                )
            }
            <div class=(class!(PUBLIC_SHELL, "flex flex-1"))>
                <div class="flex min-w-0 flex-1 flex-col">(child)</div>
            </div>
            if page.has_site_footer() {
                site_footer()
            } else {
                <footer class=(class!(PUBLIC_SHELL, "hidden lg:block"))>
                    <div class=(PUBLIC_RAIL)>footer_credits()</div>
                </footer>
            }
        </div>
    })
}

/// The same mark opens the drawer on phones and toggles the icon rail on desktop.
#[component]
async fn navigation_mark(cx: &Cx, #[default] opens: bool) -> Result<impl View> {
    Ok(view! {
        <span class="docs-mark flex size-control items-center justify-center">
            mark()
            if !opens {
                icon(
                    data: LIST_INDENT_DECREASE,
                    attrs: attributes! { class="size-icon" }
                )
            }
            icon(data: LIST_INDENT_INCREASE, attrs: attributes! { class="size-icon" })
        </span>
    })
}

/// `results` are the rows search lists, one for each guide.
#[component]
pub async fn docs_shell(
    cx: &Cx,
    #[into] navigation: Child<'_>,
    #[into] results: Child<'_>,
    child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        <div class="docs-shell theme-paper flex h-svh">
            <a
                href="#docs-main"
                class="sr-only z-[60] rounded-sm bg-background px-3 py-2 focus:not-sr-only focus:absolute focus:top-gutter focus:left-gutter"
            >
                "Skip to content"
            </a>
            <aside
                id="docs-sidebar"
                aria-label="Documentation sidebar"
                data-sign-in-status=(links::sign_in_status(cx))
                popover="auto"
                class="fixed inset-auto inset-y-0 left-0 m-0 h-auto w-sidebar max-w-full min-h-0 flex-col overflow-y-auto overscroll-contain border-0 bg-sidebar p-0 text-foreground shadow-surface open:flex md:static md:z-40 md:flex md:shrink-0"
            >
                <div class="mx-gutter mt-head flex shrink-0 items-center gap-3">
                    <button
                        type="button"
                        id="docs-toggle"
                        aria-controls="docs-sidebar"
                        aria-expanded="true"
                        aria-label="Collapse navigation"
                        title="Collapse navigation"
                        disabled=""
                        class="hidden rounded-sm md:block"
                    >
                        navigation_mark()
                    </button>
                    <button
                        type="button"
                        aria-label="Close navigation"
                        aria-controls="docs-sidebar"
                        popovertarget="docs-sidebar"
                        popovertargetaction="hide"
                        class="rounded-sm md:hidden"
                    >
                        navigation_mark()
                    </button>
                    <a
                        href=(links::home(cx))
                        aria-label="Telmoni"
                        class="docs-wordmark flex h-control items-center hover:text-muted-foreground"
                    >
                        wordmark()
                    </a>
                </div>
                // As in the console's rail. ⌘K or Ctrl K opens it too (docs.js).
                <div class="mx-gutter mt-head shrink-0">
                    <button
                        type="button"
                        popovertarget="docs-search"
                        aria-label="Search"
                        aria-keyshortcuts="Meta+K Control+K"
                        title="Search"
                        class=(class!(
                            DOCS_ROW,
                            "bg-sidebar-accent dark:text-muted-foreground dark:hover:text-foreground",
                        ))
                    >
                        icon(
                            data: SEARCH,
                            attrs: attributes! { class="size-icon shrink-0" }
                        )
                        <span class="truncate">"Search"</span>
                    </button>
                </div>
                (navigation)
                <div
                    class="mx-gutter shrink-0 border-t border-sidebar-border py-gutter"
                >
                    <button
                        type="button"
                        aria-label="Site menu"
                        title="Site menu"
                        popovertarget="docs-links"
                        class=(class!(DOCS_ROW, DOCS_IDLE, "min-h-(--rail-end) font-medium"))
                    >
                        icon(
                            data: USER,
                            attrs: attributes! { class="size-icon shrink-0" }
                        )
                        <span class="min-w-0 flex-1 truncate">"Site menu"</span>
                        icon(
                            data: CHEVRON_DOWN,
                            attrs: attributes! {
                                class="docs-chevron size-icon shrink-0 text-muted-foreground"
                            }
                        )
                    </button>
                </div>
                docs_site_menu()
            </aside>
            <label
                for="docs-toggle"
                aria-hidden="true"
                class="relative z-40 -mx-1 hidden w-2 shrink-0 md:block"
            ></label>
            <div class="min-w-0 flex-1 @container">
                <div class="page-scroll flex h-full flex-col overflow-y-auto">
                    <main
                        id="docs-main"
                        tabindex="-1"
                        class="flex min-w-0 grow shrink-0 page-column flex-col p-edge pt-head outline-none"
                    >
                        <button
                            type="button"
                            aria-label="Open navigation"
                            aria-controls="docs-sidebar"
                            popovertarget="docs-sidebar"
                            class="fixed top-head left-edge z-40 rounded-sm md:hidden"
                        >
                            navigation_mark(opens: true)
                        </button>
                        (child)
                    </main>
                    site_footer(docs: true)
                </div>
            </div>
            // Outside the drawer, so the shortcut opens it while the drawer is
            // closed. The field needs the script: without it this lists the guides.
            <div
                id="docs-search"
                popover="auto"
                role="dialog"
                aria-label="Search"
                data-index=(links::guides_text(cx))
                class=(class!(
                    DOCS_MENU,
                    "backdrop:bg-black/20 dark:backdrop:bg-black/50",
                ))
            >
                <div
                    hidden=""
                    class="flex shrink-0 items-center gap-4 px-2 text-muted-foreground focus-within:text-foreground"
                >
                    icon(
                        data: SEARCH,
                        attrs: attributes! { class="size-icon shrink-0" }
                    )
                    <input
                        id="docs-search-input"
                        autofocus=""
                        type="search"
                        autocomplete="off"
                        placeholder="Search the guides"
                        aria-label="Search"
                        aria-controls="docs-search-results"
                        class="h-control min-w-0 flex-1 bg-transparent text-sm text-foreground placeholder:text-muted-foreground"
                    >
                </div>
                <div id="docs-search-results" class="scroll-fade">
                    <p
                        id="docs-search-status"
                        role="status"
                        class="px-2 text-xs text-muted-foreground empty:hidden"
                    ></p>
                    (results)
                    <p
                        id="docs-search-none"
                        hidden=""
                        class="flex h-control shrink-0 items-center px-2 text-sm text-muted-foreground"
                    >
                        "Nothing matches."
                    </p>
                </div>
            </div>
        </div>
    })
}

#[component]
async fn docs_site_menu(cx: &Cx) -> Result<impl View> {
    let signed_in = signed_in(cx);
    let entries = [
        Some(("Console", links::console_home(cx), LAYOUT_DASHBOARD, true)),
        Some(("Sign in", links::login(cx), LOG_IN, false)),
        links::signup(cx).map(|href| ("Sign up", href, USER_PLUS, false)),
    ];
    Ok(view! {
        <div
            id="docs-links"
            aria-label="Site links and appearance"
            popover="auto"
            class=(DOCS_MENU)
        >
            <div class="menu-scroll scroll-fade">
                #[key(label)]
                for (label, href, glyph, for_signed_in) in entries.into_iter().flatten() {
                    <a
                        href=(href)
                        data-signed-in=(if for_signed_in { "true" } else { "false" })
                        hidden=(for_signed_in != signed_in)
                        class=(class!(DOCS_ROW, DOCS_IDLE))
                    >
                        icon(
                            data: glyph,
                            attrs: attributes! { class="size-icon shrink-0" }
                        )
                        (label)
                    </a>
                }
                <a
                    href=(links::REPO_URL)
                    target="_blank"
                    rel="noreferrer"
                    class=(class!(DOCS_ROW, DOCS_IDLE))
                >
                    icon(
                        data: GITHUB,
                        attrs: attributes! { class="-mx-0.5 size-5 shrink-0" }
                    )
                    "GitHub"
                </a>
                <button
                    type="button"
                    popovertarget="appearance-menu"
                    popovertargetaction="show"
                    hidden=""
                    class=(class!(DOCS_ROW, DOCS_IDLE))
                >
                    icon(data: SUN, attrs: attributes! { class="size-icon shrink-0" })
                    "Appearance"
                    icon(
                        data: CHEVRON_RIGHT,
                        attrs: attributes! { class="ml-auto size-icon shrink-0" }
                    )
                </button>
                if let Some(logout) = links::logout(cx) {
                    <a
                        href=(logout)
                        data-signed-in="true"
                        hidden=(!signed_in)
                        class=(class!(DOCS_ROW, DOCS_IDLE))
                    >
                        icon(
                            data: LOG_OUT,
                            attrs: attributes! { class="size-icon shrink-0" }
                        )
                        "Sign out"
                    </a>
                }
            </div>
            <div
                id="appearance-menu"
                popover="auto"
                aria-label="Appearance"
                class=(DOCS_MENU)
            >
                <div class="menu-scroll scroll-fade">appearance_choices()</div>
            </div>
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
                    footer_logo()
                }
                <p class="text-xs text-muted-foreground">
                    "© "
                    (year())
                    " Telmoni"
                </p>
            </div>
            (child)
            <div class="flex flex-wrap items-center gap-gutter">
                appearance_switches()
            </div>
        </div>
    })
}

#[component]
async fn site_footer(cx: &Cx, #[default] docs: bool) -> Result<impl View> {
    Ok(view! {
        <footer class="shrink-0">
            <div class=(class!("px-edge" if docs else SPLASH_FRAME, "py-6"))>
                footer_credits(
                    branded: true,
                    <nav
                        aria-label="Footer"
                        class="flex flex-wrap items-center gap-gutter text-sm"
                    >
                        <a href=(links::docs(cx)) class=(QUIET)>"Docs"</a>
                        <a
                            href=(links::REPO_URL)
                            target="_blank"
                            rel="noreferrer"
                            class=(QUIET)
                        >
                            "GitHub"
                        </a>
                        #[key(link.title.as_str())]
                        for link in links::footer(cx) {
                            <a href=(&link.href) class=(QUIET)>(&link.title)</a>
                        }
                    </nav>
                )
            </div>
        </footer>
    })
}

/// The year the page is rendered (UTC), for the copyright line.
fn year() -> i32 {
    OffsetDateTime::now_utc().year()
}
