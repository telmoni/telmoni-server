//! The public shell, on paper: the header, the docs rail, the footers and
//! the one-message page.

use std::borrow::Cow;

use topcoat::{
    Result,
    context::Cx,
    cookie::time::OffsetDateTime,
    icon::icon,
    view::{Child, StaticClass, View, attributes, class, component, view},
};

use super::{
    brand::lockup,
    classes::{MUTED_ICON, QUIET, SECONDARY_BUTTON},
    icons::{CHECK, CHEVRON_DOWN, MENU},
    menu::{MENU_BOX, MENU_ITEM, MENU_SEPARATOR},
    preferences::{corners_toggle, theme_toggle},
};
use crate::{
    guard::me,
    links::{self},
    notice::toast,
};

/// Plans and public messages use a narrower reading frame.
pub(crate) const PUBLIC_FRAME: StaticClass =
    class!("mx-auto w-full max-w-6xl px-6 sm:px-10 lg:px-12 xl:px-16");
const PUBLIC_SHELL: StaticClass = class!("mx-auto w-full max-w-(--public-shell)");
const PUBLIC_GUTTER: StaticClass = class!("px-6 sm:px-8");
pub(crate) const SPLASH_FRAME: StaticClass =
    class!("mx-auto w-full max-w-[84rem] px-6 sm:px-10 lg:px-16");
const PUBLIC_RAIL: StaticClass = class!("w-(--public-rail) py-6 pl-8 pr-4");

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

/// The year now (UTC), for the copyright line.
fn year() -> i32 {
    OffsetDateTime::now_utc().year()
}
