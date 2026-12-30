//! Telmoni's public website on Topcoat: the home page and the docs. Every
//! page is rendered on the server, with only the site script; [`export`]
//! writes them all to files, with the assets they link, for a static host.

// Topcoat views are deeply nested types.
#![recursion_limit = "256"]

mod app;
mod components;
mod embedded;
mod environment;
mod export;
mod links;
mod settings;

pub use components::{
    GEIST_MONO, HeaderLinks, INTER, SPLASH_FRAME, brand, shared_icons, site_header,
};
pub use embedded::{Mount, SignedIn, mount_docs};
pub use environment::Preview;
pub use export::export;
pub use links::FooterLink;
pub use settings::{DEFAULT_CONSOLE_URL, DEFAULT_SITE_URL, Settings};
use topcoat::{
    asset::{AssetBundle, RouterBuilderAssetExt},
    router::{Router, request::Bytes},
};

/// The site, linking the assets in `assets`: the bundle `topcoat asset
/// bundle` writes beside the executable.
#[must_use]
pub fn router(assets: AssetBundle, settings: Settings) -> Router {
    app::router()
        .assets(assets)
        .with(settings.site)
        .with(settings.footer)
        .with(links::Console {
            base: settings.console,
            sign_up: true,
            hosted: true,
        })
        .build()
}

/// Render the assistant's export at the canonical site origin during the
/// server build. The text endpoint needs neither a listener nor bundled assets.
/// Every server bundles this text, so it leaves the hosted guide out.
pub async fn bundled_docs() -> std::io::Result<Bytes> {
    let settings =
        Settings::new(DEFAULT_SITE_URL, DEFAULT_CONSOLE_URL).map_err(std::io::Error::other)?;
    let site = app::router()
        .with(settings.site)
        .with(links::Console {
            base: settings.console,
            sign_up: true,
            hosted: false,
        })
        .build();
    export::fetch(&site, "/llms-full.txt", topcoat::router::StatusCode::OK).await
}
