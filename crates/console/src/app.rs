//! The route tree. Each module is a URL segment (`module_router!`); a module
//! named `_…` is a group, which shares a layout and adds no segment. Its
//! groups:
//!
//! ```text
//! /, the files machines read          app.rs
//! /auth, /preferences                 app/<segment>.rs
//! (signed in, console layout)         app/_console.rs
//!   /device, /new, /invite/{token},
//!   /oauth/authorize, /settings       app/_console/<segment>
//!   /workspaces/{workspace}/…         app/_console/workspaces/workspace (+ _sections)
//! any other path: not found           app.rs (`not_found!()`)
//! ```
//!
//! A workspace is named by its id. Every route above wins over the
//! catch-all, which serves only what none of them does.

pub mod _console;
pub mod auth;
pub mod preferences;

use telmoni_docs::brand::{APPLE_ICON, DESCRIPTION, FAVICON, ICON_SVG, site_metadata};
use topcoat::{
    Result,
    asset::{Asset, asset, asset_config},
    context::Cx,
    cookie::CookieLayer,
    router::{
        Method, PageFn, RouteFn, RouterBuilder, RouterBuilderDiscoverExt, Slot, StatusCode,
        content::Json,
        error::{InternalServerError, NotFoundError, SeeOther, see_other},
        layout, module_router, not_found, route,
    },
    runtime::RuntimeLayer,
    tailwind,
    view::{Unescaped, View, ViewExt, class, component, error_boundary, view},
};

use crate::{
    components::{BUTTON, Corners, GEIST_MONO, INTER, LetterKeys, LocalTime, Theme, message_page},
    links,
    notice::take_flash,
    pages::{footer_links, stylesheet},
};

const ICON_192: Asset = asset!("assets/brand/icon-192.png");
const ICON_512: Asset = asset!("assets/brand/icon-512.png");
const ICON_192_MASKABLE: Asset = asset!("assets/brand/icon-192-maskable.png");
const ICON_512_MASKABLE: Asset = asset!("assets/brand/icon-512-maskable.png");
/// Page-wide behaviour: keys, search, menus, local time (`console.js`).
const CONSOLE_JS: &str = include_str!("console.js");

pub fn router(site_at_root: bool, sign_up: bool) -> RouterBuilder {
    let mut router = module_router!()
        .discover()
        .layer(CookieLayer::new())
        // Runtime rerenders also need the cookie layer.
        .layer(RuntimeLayer::new())
        .layer(_console::invite::privacy());
    if sign_up {
        let route = RouteFn::new(Method::GET, "/auth/sign-up", auth::sign_in::sign_up);
        router = router.route(route);
    }
    if site_at_root {
        router
    } else {
        // A dedicated console origin also opens the sign-in page at its root.
        router.page(
            PageFn::new(Method::GET, "/", |cx, _| {
                view! { auth::dedicated_home() }.boxed()
            })
            .with(auth::metadata()),
        )
    }
}

// Every path nothing else serves, deep ones too, is a page here, so its 404
// is the root layout's branded one, not the router's plain text.
not_found!();

#[layout(with(site_metadata()))]
async fn root(cx: &Cx, slot: Slot<'_>) -> Result<impl View> {
    let css = stylesheet(cx).unwrap_or_else(|| tailwind::stylesheet!());
    Ok(view! {
        <!DOCTYPE html>
        <html
            lang="en"
            class=(class!(
                "font-sans",
                Theme::saved(cx).class(),
                Corners::saved(cx).class(),
            ))
            data-letter-keys=(LetterKeys::saved(cx).as_str())
            data-local-time=(LocalTime::saved(cx).as_str())
        >
            <head>
                topcoat::metadata::tags()
                <link rel="icon" href=(FAVICON) sizes="32x32">
                <link rel="icon" href=(ICON_SVG) type="image/svg+xml">
                <link rel="apple-touch-icon" href=(APPLE_ICON)>
                <link rel="manifest" href=(links::manifest(cx))>
                <link rel="stylesheet" href=(css)>
                topcoat::font::link(font: INTER)
                topcoat::font::link(font: GEIST_MONO)
                topcoat::runtime::script()
                // `topcoat dev`'s reload script: a debug build's alone.
                if cfg!(debug_assertions) {
                    topcoat::dev::script()
                }
                <script>(Unescaped::new_unchecked(CONSOLE_JS))</script>
            </head>
            <body>
                error_boundary(
                    fallback: |error| {
                        let not_found = error.downcast_ref::<NotFoundError>().is_some();
                        if !not_found
                            && error.downcast_ref::<InternalServerError>().is_none() {
                            return Err(error);
                        }
                        if !not_found {
                            // Topcoat keeps the cause inside: it is logged where
                            // it arose, and the request's own line says 500.
                            tracing::debug!(
                                event = "http.page_failed",
                                "a page failed: showing the error page",
                            );
                        }
                        // Taken before the view is built, as a page takes its own.
                        let flashed = take_flash(cx);
                        Ok(
                            view! {
                                if not_found {
                                    (StatusCode::NOT_FOUND)
                                    not_found_page(flashed: flashed)
                                } else {
                                    (StatusCode::INTERNAL_SERVER_ERROR)
                                    error_page(flashed: flashed)
                                }
                            },
                        )
                    },
                    (slot)
                )
            </body>
        </html>
    })
}

/// Something failed on our side. The detail is in the log, never here.
#[component]
async fn error_page(cx: &Cx, flashed: Option<String>) -> Result<impl View> {
    Ok(view! {
        message_page(
            title: "Something went wrong",
            text: "That didn't work, and it's our fault, not yours. Try again in a moment; if it keeps happening, tell us what you were doing.",
            flashed: flashed,
            <p><a href=(links::root(cx)) class=(BUTTON)>"Go home"</a></p>
        )
    })
}

/// Browsers ask for `/favicon.ico` whatever the page says.
#[route(GET "./favicon.ico")]
async fn favicon(cx: &Cx) -> Result<SeeOther> {
    Ok(see_other(asset_config(cx).resolve(cx, FAVICON)))
}

#[derive(serde::Serialize)]
struct ManifestIcon {
    src: String,
    sizes: &'static str,
    r#type: &'static str,
    purpose: &'static str,
}

#[derive(serde::Serialize)]
struct Manifest {
    name: &'static str,
    short_name: &'static str,
    description: &'static str,
    start_url: String,
    display: &'static str,
    background_color: &'static str,
    theme_color: &'static str,
    icons: Vec<ManifestIcon>,
}

/// For installing it as an app: its name, colours and icons.
#[route(GET "./manifest.webmanifest")]
pub(crate) async fn manifest(cx: &Cx) -> Result<Json<Manifest>> {
    let icon = |asset: Asset, sizes, purpose| ManifestIcon {
        src: asset_config(cx).resolve(cx, asset),
        sizes,
        r#type: "image/png",
        purpose,
    };
    Ok(Json(Manifest {
        name: "Telmoni",
        short_name: "Telmoni",
        description: DESCRIPTION,
        start_url: links::home(cx),
        display: "standalone",
        background_color: "#FAFAFA",
        theme_color: "#0A0A0A",
        icons: vec![
            icon(ICON_192, "192x192", "any"),
            icon(ICON_512, "512x512", "any"),
            icon(ICON_192_MASKABLE, "192x192", "maskable"),
            icon(ICON_512_MASKABLE, "512x512", "maskable"),
        ],
    }))
}

/// Search engines may read the deployment's own public pages, and nothing else.
#[route(GET "./robots.txt")]
async fn robots(cx: &Cx) -> Result<String> {
    use std::fmt::Write;
    let mut text = "User-agent: *\n".to_owned();
    for link in footer_links(cx) {
        // A link elsewhere is for that site's own robots.txt.
        if link.href.starts_with('/') {
            writeln!(text, "Allow: {}", link.href)?;
        }
    }
    text.push_str("Disallow: /\n");
    Ok(text)
}

/// A page that is not there, or one the visitor may not know exists.
#[component]
async fn not_found_page(cx: &Cx, flashed: Option<String>) -> Result<impl View> {
    Ok(view! {
        message_page(
            title: "Not found",
            text: "There is nothing at this address, or you can't see it.",
            flashed: flashed,
            <p><a href=(links::root(cx)) class=(BUTTON)>"Go home"</a></p>
        )
    })
}
