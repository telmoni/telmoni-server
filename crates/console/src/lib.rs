//! Browser routes, controls and layout for the server-rendered console.
//! The host supplies services, deployment pages and typed links at assembly.

// Topcoat views are deeply nested types.
#![recursion_limit = "256"]

mod app;
mod assistant;
mod audit;
mod components;
mod guard;
mod links;
mod load;
mod notice;
mod pages;

pub use pages::{Pages, SettingsLink, Website};
use telmoni_mail::Mailer;
use telmoni_types::WorkspaceId;
use topcoat::{
    asset::AssetBundle,
    context::{BaseUrl, Cx},
    router::RouterBuilder,
    session::{SessionTokenStore, cookie::CookieTokenStore},
};

pub use links::{
    device_absolute, device_browser_absolute, device_code_absolute, oauth_authorize_absolute,
    oauth_issuer,
};

/// The same canonical resource parser is used for consent and token exchange.
pub struct ResourceLinks {
    pub absolute: fn(&Cx, WorkspaceId) -> String,
    pub workspace: fn(&Cx, &str) -> Option<WorkspaceId>,
}

/// Shared console controls and request helpers for pages added by a deployment.
pub mod ui {
    pub use crate::components::{BADGE, BUTTON, CARD, SECONDARY_BUTTON, message_page, page_header};
    pub use crate::guard::{auth, form_error, page_error, require_me};
    pub use crate::notice::form_notice;
}

/// Who sends mail, if anyone: invitations to an address are mailed when this
/// holds a mailer, and shown as a link to pass on when it does not.
#[derive(Clone, Default)]
pub struct Mail(pub Option<Mailer>);

/// Whether people can sign themselves up here. Where they can't, signing in
/// is the only way in: sign-up has no route and no link.
struct SignUp(bool);

pub fn mcp_guide(cx: &Cx) -> Option<String> {
    links::mcp_guide(cx)
}

/// Host setup for browser routes, including the session store used by the console.
pub fn builder(
    mail: Mail,
    mut pages: Pages,
    resources: ResourceLinks,
    assets: &AssetBundle,
    base: &BaseUrl,
    sign_up: bool,
) -> RouterBuilder {
    let mut router = pages.install_services(app::router(pages.site_at_root(), sign_up));
    if pages.site_at_root() {
        pages.use_local_sources(base);
    }
    if let Some(mount) = pages.local_site {
        router = telmoni_docs::mount_docs(
            router,
            assets,
            base,
            mount,
            sign_up,
            guard::reader,
            crate::pages::footer_links,
        );
    }
    router
        // The browser holds the token. The service stores only its hash.
        .with(SessionTokenStore::new(
            CookieTokenStore::new().name("telmoni_session"),
        ))
        .with(resources)
        .with(pages)
        .with(SignUp(sign_up))
        .with(mail)
}
