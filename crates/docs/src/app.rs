//! The route tree. Each module is a URL segment (`module_router!`):
//!
//! ```text
//! /, the files machines read     app.rs
//! /docs, /docs/{article},
//!   /docs/export/{file}          app/docs.rs, app/docs/article.rs
//! any other path: not found      app.rs (`not_found!()`)
//! ```
//!
//! Every route above wins over the catch-all, which serves only what none
//! of them does.

pub mod docs;
mod splash;

use crate::brand::{APPLE_ICON, DESCRIPTION, FAVICON, ICON_SVG, site_metadata};
use topcoat::{
    Result,
    context::Cx,
    font::RouterBuilderFontExt,
    router::{
        RouterBuilder, Slot, StatusCode, content::sitemap::Sitemap, error::NotFoundError,
        header::CONTENT_TYPE, layout, module_router, not_found, page, response::IntoResponse,
        route,
    },
    tailwind,
    view::{Unescaped, View, component, error_boundary, view},
};

use crate::{
    components::{BUTTON, GEIST_MONO, INTER, message_page},
    links,
};

/// The same icon at `/favicon.ico`, where browsers ask whatever a page says:
/// a static host has no redirect to the bundled one.
const FAVICON_BYTES: &[u8] = include_bytes!("../assets/brand/favicon.ico");

/// Page-wide behaviour: the look's switches, the docs' tools, the scroll
/// fades (`docs.js`).
const DOCS_JS: &str = include_str!("docs.js");

pub fn router() -> RouterBuilder {
    module_router!().discover_fonts()
}

// Every path nothing else serves, deep ones too, is a page here, so its 404
// is the root layout's branded one, not the router's plain text.
not_found!();

#[layout(with(site_metadata()))]
async fn root(cx: &Cx, slot: Slot<'_>) -> Result<impl View> {
    Ok(view! {
        <!DOCTYPE html>
        <html lang="en" class="font-sans">
            <head>
                topcoat::metadata::tags()
                <link rel="icon" href=(FAVICON) sizes="32x32">
                <link rel="icon" href=(ICON_SVG) type="image/svg+xml">
                <link rel="apple-touch-icon" href=(APPLE_ICON)>
                <link rel="stylesheet" href=(tailwind::stylesheet!())>
                topcoat::font::link(font: INTER)
                topcoat::font::link(font: GEIST_MONO)
                if cfg!(debug_assertions) {
                    topcoat::dev::script()
                }
                // Before the body, so a saved theme is on the page before it is drawn.
                <script>(Unescaped::new_unchecked(DOCS_JS))</script>
            </head>
            <body>
                error_boundary(
                    fallback: |error| {
                        if error.downcast_ref::<NotFoundError>().is_none() {
                            return Err(error);
                        }
                        Ok(
                            view! {
                                (StatusCode::NOT_FOUND)
                                not_found_page()
                            },
                        )
                    },
                    (slot)
                )
            </body>
        </html>
    })
}

#[route(GET "./favicon.ico")]
async fn favicon(cx: &Cx) -> Result<impl IntoResponse> {
    Ok(([(CONTENT_TYPE, "image/x-icon")], FAVICON_BYTES))
}

/// Every page here is for search engines.
#[route(GET "./robots.txt")]
async fn robots(cx: &Cx) -> Result<String> {
    Ok(format!(
        "User-agent: *\nAllow: /\n\nSitemap: {}\n",
        links::sitemap_absolute(cx),
    ))
}

#[route(GET "./sitemap.xml")]
pub(crate) async fn sitemap(cx: &Cx) -> Result<Sitemap> {
    Ok(Sitemap::new()
        .url(links::home(cx))
        .urls(docs::pages(cx).map(|page| links::doc(cx, page.slug))))
}

/// For language models: what Telmoni is, and where its docs are.
#[route(GET "./llms.txt")]
async fn llms(cx: &Cx) -> Result<String> {
    use std::fmt::Write;
    let mut text = format!("# Telmoni\n\n> {DESCRIPTION}\n\n## Docs\n\n");
    for page in docs::pages(cx) {
        writeln!(
            text,
            "- [{}]({}): {}",
            page.title,
            links::absolute(cx, &links::doc(cx, page.slug)),
            page.summary
        )?;
    }
    Ok(text)
}

/// Every guide as text, including source URLs for the assistant. The docs'
/// search reads it too.
#[route(GET "./llms-full.txt")]
pub(crate) async fn llms_full(cx: &Cx) -> Result<String> {
    docs::full_text(cx).await
}

/// A page that is not there.
#[component]
async fn not_found_page(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        message_page(
            title: "Not found",
            text: "There is nothing at this address.",
            <p><a href=(links::home(cx)) class=(BUTTON)>"Go home"</a></p>
        )
    })
}

#[page]
pub async fn home(cx: &Cx) -> Result<impl View> {
    Ok(splash::content(cx))
}
