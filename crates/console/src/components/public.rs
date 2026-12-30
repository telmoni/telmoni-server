//! The public pages, on paper: the sign-in card, the one-message page, and
//! the splash page's footer below both. Its header is only for the pages a
//! deployment adds.

use std::borrow::Cow;

use topcoat::{
    Result,
    context::Cx,
    cookie::time::OffsetDateTime,
    view::{Child, View, class, component, view},
};

use telmoni_docs::site_header;

use super::{
    SPLASH_FRAME,
    brand::{mark, wordmark},
    classes::QUIET,
    preferences::{corners_toggle, theme_toggle},
};
use crate::{guard::reader, links, notice::toast, pages::footer_links};

/// The console rail's brand, drawn the same way: the mark in a control's
/// box, then the word.
#[component]
async fn console_logo(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <a
            (links::brand_home(cx, links::home(cx)))
            aria-label="Telmoni"
            class="flex shrink-0 items-center gap-3 hover:text-muted-foreground"
        >
            <span class="flex size-control shrink-0 items-center justify-center">
                mark()
            </span>
            <span class="flex h-control items-center">wordmark()</span>
        </a>
    })
}

/// A page with one thing to say on paper: what happened, in a sentence, and
/// the way on (`child`). `header` is for a page that the home page's header
/// links to, which keeps that header.
#[component]
pub async fn message_page(
    cx: &Cx,
    title: &'static str,
    #[into] text: Cow<'static, str>,
    #[default] header: bool,
    #[default] flashed: Option<String>,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        paper_shell(
            header: header,
            flashed: flashed,
            <main
                class=(class!(
                    SPLASH_FRAME,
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

/// The sign-in page, laid out as the identity provider's login (Dex's theme in
/// `dev/dex-theme`): one card in the middle of the page, the logo centred
/// above its heading, no header, and the splash page's footer.
#[component]
pub async fn card_page(
    cx: &Cx,
    title: &'static str,
    #[into] text: Cow<'static, str>,
    #[default] flashed: Option<String>,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        <div class="theme-paper flex min-h-svh flex-col bg-background">
            <div class="flex flex-1 p-4">
                <main
                    class="m-auto w-full max-w-92 rounded-sm bg-card p-6 shadow-surface"
                >
                    <div class="-mt-1 mb-5 flex justify-center">console_logo()</div>
                    <h1 class="mb-1 text-xl">(title)</h1>
                    <p class="text-muted-foreground">(text)</p>
                    (child)
                </main>
            </div>
            site_footer()
            if let Some(message) = flashed {
                toast(message: message)
            }
        </div>
    })
}

/// The page on paper, above the splash page's footer.
#[component]
async fn paper_shell(
    cx: &Cx,
    header: bool,
    #[default] flashed: Option<String>,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    let links = if header {
        Some(links::header(cx, reader(cx).await))
    } else {
        None
    };
    Ok(view! {
        <div
            class=(class!(
                "theme-paper relative flex min-h-svh flex-col bg-background",
                "site-shell" if header,
            ))
        >
            if let Some(links) = links {
                site_header(links: links)
            }
            <div class="flex min-w-0 flex-1 flex-col">(child)</div>
            site_footer()
            if let Some(message) = flashed {
                toast(message: message)
            }
        </div>
    })
}

/// The splash page's footer (the public site's `site_footer`): the mark and
/// copyright, the site's links and the deployment's, then the look's switches.
#[component]
async fn site_footer(cx: &Cx) -> Result<impl View> {
    let docs = links::docs(cx);
    let own = footer_links(cx);
    Ok(view! {
        <footer class="shrink-0">
            <div
                class=(class!(
                    SPLASH_FRAME,
                    "flex flex-wrap items-center justify-between gap-4 py-6",
                ))
            >
                <div class="flex items-center gap-3">
                    <a
                        (links::brand_home(cx, links::home(cx)))
                        aria-label="Telmoni"
                        class="flex h-control shrink-0 items-center transition-opacity hover:opacity-75"
                    >
                        mark()
                    </a>
                    <p class="text-xs text-muted-foreground">
                        "© "
                        (year())
                        " Telmoni"
                    </p>
                </div>
                <nav
                    aria-label="Footer"
                    class="flex flex-wrap items-center gap-gutter text-sm"
                >
                    if let Some(docs) = docs {
                        <a href=(docs) class=(QUIET)>"Docs"</a>
                    }
                    <a
                        href=(links::REPO_URL)
                        target="_blank"
                        rel="noreferrer"
                        class=(QUIET)
                    >
                        "GitHub"
                    </a>
                    #[key(link.title.as_str())]
                    for link in &own {
                        <a href=(&link.href) class=(QUIET)>(&link.title)</a>
                    }
                </nav>
                <div class="flex flex-wrap items-center gap-gutter">
                    theme_toggle()
                    corners_toggle()
                </div>
            </div>
        </footer>
    })
}

/// The year now (UTC), for the copyright line.
fn year() -> i32 {
    OffsetDateTime::now_utc().year()
}
