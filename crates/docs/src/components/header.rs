//! The home page's header, which the console also puts over the public pages a
//! deployment adds. Both stylesheets scan this file.

use topcoat::{
    Result,
    context::Cx,
    icon::icon,
    view::{Child, StaticClass, View, attributes, class, component, view},
};

use super::{
    brand::{mark, wordmark},
    classes::SECONDARY_BUTTON,
    icons::{GITHUB, MENU, X},
};
use crate::links::{FooterLink, REPO_URL};

/// The home page's header, content and footer gutters: the rail's on phones.
pub const SPLASH_FRAME: StaticClass =
    class!("mx-auto w-full max-w-[84rem] px-gutter md:px-10 lg:px-16");

/// A link beside the logo.
const BAR_LINK: StaticClass =
    class!("text-base font-medium transition-colors hover:text-muted-foreground");

/// A row of the phone menu, in the bolder type the menu sets.
const MENU_LINK: StaticClass =
    class!("flex min-h-control items-center transition-colors hover:text-muted-foreground");

/// Where the header leads, worked out by whichever router serves the page.
pub struct HeaderLinks {
    pub home: String,
    pub docs: Option<String>,
    /// Only those marked `in_header` show.
    pub pages: Vec<FooterLink>,
    pub sign_in: String,
    pub sign_up: Option<String>,
    pub console: String,
    pub sign_out: Option<String>,
    pub signed_in: bool,
    /// Where the published site's script asks whether the reader is signed in.
    pub sign_in_status: Option<String>,
}

/// `frame` is the page's own, so the two line up; `child` ends the phone menu.
#[component]
pub async fn site_header(
    cx: &Cx,
    links: HeaderLinks,
    #[default(SPLASH_FRAME)] frame: StaticClass,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        <header
            data-sign-in-status=(links.sign_in_status.as_ref())
            class="site-header row-fade sticky top-0 z-50 h-(--public-header) shrink-0 bg-background"
        >
            <div
                class=(class!(
                    "flex h-full items-center justify-between gap-8",
                    frame.clone(),
                ))
            >
                // The mark and word have the same sizes and gap as in the sidebar.
                <a
                    href=(&links.home)
                    aria-label="Telmoni"
                    class="flex shrink-0 items-center gap-3 hover:text-muted-foreground"
                >
                    <span
                        class="flex size-control shrink-0 items-center justify-center"
                    >
                        mark()
                    </span>
                    <span class="flex h-control items-center">wordmark()</span>
                </a>
                <nav
                    aria-label="Primary"
                    class="hidden flex-1 items-center gap-6 lg:flex"
                >
                    header_links(links: &links)
                </nav>
                // Open, it takes the screen below the header (site-shell.css).
                <details class="site-menu group/menu lg:hidden">
                    <summary
                        aria-label="Menu"
                        class="inline-flex size-control cursor-pointer list-none items-center justify-center rounded-sm text-muted-foreground transition-colors hover:text-foreground [&::-webkit-details-marker]:hidden"
                    >
                        icon(
                            data: MENU,
                            attrs: attributes! { class="size-icon group-open/menu:hidden" }
                        )
                        icon(
                            data: X,
                            attrs: attributes! { class="hidden size-icon group-open/menu:block" }
                        )
                    </summary>
                    <div
                        class="absolute inset-x-0 top-full h-[calc(100dvh-100%)] bg-background"
                    >
                        <div
                            class=(class!(
                                frame,
                                "scroll-fade flex h-full flex-col gap-6 overflow-y-auto overscroll-contain py-6 text-sm",
                            ))
                        >
                            <nav
                                aria-label="Primary"
                                class="flex flex-col gap-gutter text-lg font-medium"
                            >
                                header_links(links: &links, in_menu: true)
                            </nav>
                            (child)
                        </div>
                    </div>
                </details>
            </div>
        </header>
    })
}

/// The phone menu names GitHub on a row of its own; the header shows its icon.
#[component]
async fn header_links(cx: &Cx, links: &HeaderLinks, #[default] in_menu: bool) -> Result<impl View> {
    let link_class = if in_menu { MENU_LINK } else { BAR_LINK };
    Ok(view! {
        if let Some(docs) = &links.docs {
            <a href=(docs) target="_blank" rel="noreferrer" class=(link_class.clone())>
                "Docs"
            </a>
        }
        #[key(link.title.as_str())]
        for link in links.pages.iter().filter(|link| link.in_header) {
            <a href=(&link.href) class=(link_class.clone())>(&link.title)</a>
        }
        if in_menu {
            <a
                href=(REPO_URL)
                target="_blank"
                rel="noreferrer"
                class=(link_class.clone())
            >
                "GitHub"
            </a>
        }
        header_actions(links: links, in_menu: in_menu)
    })
}

/// The ways in, which stay if the console cannot be reached. For somebody
/// signed in, the console takes the place of Sign in, and Sign out of Sign up.
/// In the phone menu each fills a row.
#[component]
async fn header_actions(cx: &Cx, links: &HeaderLinks, in_menu: bool) -> Result<impl View> {
    let actions = [
        Some(("Sign in", &links.sign_in, false)),
        links.sign_up.as_ref().map(|href| ("Sign up", href, false)),
        Some(("Console", &links.console, true)),
        links.sign_out.as_ref().map(|href| ("Sign out", href, true)),
    ];
    Ok(view! {
        <div
            class=(class!(
                "flex gap-gutter",
                "w-full flex-col" if in_menu else "flex-wrap items-center lg:ml-auto",
            ))
        >
            if !in_menu {
                <a
                    href=(REPO_URL)
                    target="_blank"
                    rel="noreferrer"
                    aria-label="GitHub"
                    title="GitHub"
                    class="github-link inline-flex size-control shrink-0 items-center justify-center rounded-sm text-muted-foreground"
                >
                    icon(data: GITHUB, attrs: attributes! { class="size-5" })
                </a>
            }
            #[key(label)]
            for (label, href, for_signed_in) in actions.into_iter().flatten() {
                <a
                    href=(href)
                    data-signed-in=(if for_signed_in { "true" } else { "false" })
                    hidden=(for_signed_in != links.signed_in)
                    class=(SECONDARY_BUTTON)
                >
                    (label)
                </a>
            }
        </div>
    })
}
