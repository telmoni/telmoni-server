//! Every URL the site writes. Its own pages are built with `href!` from the
//! handler they point at, so a moved module is a compile error, not a dead
//! link; the console's come from `CONSOLE_URL`, and a deployment's own from
//! its [`FooterLink`]s.

use topcoat::{
    context::{BaseUrl, Cx, context, try_context},
    router::{Uri, href},
};

use crate::app::docs::{self, Format};
use crate::components::HeaderLinks;
use crate::embedded::{self, embedded, preview, self_hosted};

pub const CLAUDE: &str = "https://claude.ai/new";
pub const GEMINI: &str = "https://gemini.google.com/app";

pub const REPO_URL: &str = "https://github.com/telmoni/telmoni";
/// The Telmoni console that Sign in and Sign up open (`CONSOLE_URL`).
pub struct Console {
    pub base: BaseUrl,
    /// Whether people can sign themselves up there: the published site's can.
    pub sign_up: bool,
    /// Include the hosted service's guides on the standalone site only.
    pub hosted: bool,
}

/// A public page of the deployment's own, linked in the footer of every
/// public page.
#[derive(Clone)]
pub struct FooterLink {
    pub title: String,
    pub href: String,
    /// Also show this page in the home page navigation.
    pub in_header: bool,
}

/// The footer's extra links: those of the console this site is mounted in,
/// or the publisher's.
pub fn footer(cx: &Cx) -> &[FooterLink] {
    embedded::footer(cx)
        .or_else(|| try_context::<Vec<FooterLink>>(cx).map(Vec::as_slice))
        .unwrap_or_default()
}

/// The home page header's links.
pub fn header(cx: &Cx) -> HeaderLinks {
    HeaderLinks {
        home: home(cx),
        docs: Some(docs(cx)),
        pages: footer(cx).to_vec(),
        sign_in: login(cx),
        sign_up: signup(cx),
        console: console_home(cx),
        sign_out: logout(cx),
        signed_in: embedded::signed_in(cx),
        sign_in_status: sign_in_status(cx),
    }
}

/// Make the site's paths absolute and keep links to other sites intact.
pub fn absolute(cx: &Cx, href: &str) -> String {
    if href.starts_with('/') {
        context::<BaseUrl>(cx).join(href)
    } else {
        href.to_owned()
    }
}

pub fn home(cx: &Cx) -> String {
    if preview(cx) {
        href!("/website").resolve(cx)
    } else {
        href!(crate::app::home).resolve(cx)
    }
}

pub fn docs(cx: &Cx) -> String {
    href!(docs::index).resolve(cx)
}

/// A page of the docs this site lists (`docs::pages`), by its slug; the
/// empty slug is the index.
pub fn doc(cx: &Cx, slug: &str) -> String {
    // A slug is not a handler, so the tests that render the docs check it.
    debug_assert!(
        docs::pages(cx).any(|page| page.slug == slug),
        "no docs page {slug:?}"
    );
    if slug.is_empty() {
        return docs(cx);
    }
    href!(docs::article::page, docs::article::article: slug).resolve(cx)
}

/// Whether the docs page `slug` (as [`doc`] takes it) is the one being served.
pub fn is_doc(cx: &Cx, slug: &str) -> bool {
    if slug.is_empty() {
        return href!(docs::index).is_current(cx);
    }
    href!(docs::article::page, docs::article::article: slug).is_current(cx)
}

/// A docs page as text or Markdown, a file of its own.
pub fn doc_export(cx: &Cx, slug: &str, format: Format) -> String {
    href!(docs::export, docs::file: format.file(slug)).resolve(cx)
}

// Chat services cannot open a guide on the reader's own machine.
fn published_site(cx: &Cx) -> Option<&str> {
    // Never put a self-hosted console address in a third-party chat link.
    if embedded(cx) {
        return None;
    }
    let site = context::<BaseUrl>(cx).as_str();
    let uri = site.parse::<Uri>().ok()?;
    let host = uri.host()?.trim_end_matches('.');
    let local = host.rsplit('.').next()?.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| {
                let ip = ip.to_canonical();
                ip.is_loopback() || ip.is_unspecified()
            });
    (uri.scheme_str() == Some("https") && !local).then_some(site)
}

/// `ChatGPT` uses the published Markdown even in previews. Claude uses the
/// clipboard in previews so a reader can ask about unpublished edits.
pub fn guide_chats(cx: &Cx, slug: &str) -> (String, Option<String>) {
    let published = published_site(cx);
    let site = published.unwrap_or(crate::DEFAULT_SITE_URL);
    let markdown = doc_export(cx, slug, Format::Markdown);
    let prompt = format!("Read from {site}{markdown} so I can ask questions about it.");
    let path = href!("/")
        .relative()
        .query([("hints", "search"), ("q", &prompt)])
        .resolve(cx);
    let chatgpt = format!("https://chatgpt.com{path}");

    let claude = published.map(|site| {
        let guide = doc(cx, slug);
        let prompt = format!("Read {site}{guide} so I can ask questions about this Telmoni guide.");
        let path = href!("/new").relative().query([("q", prompt)]).resolve(cx);
        format!("https://claude.ai{path}")
    });
    (chatgpt, claude)
}

/// Every guide as text, which search reads to find words inside them.
pub fn guides_text(cx: &Cx) -> String {
    href!(crate::app::llms_full).resolve(cx)
}

/// The sitemap as a full URL, for robots.txt.
pub fn sitemap_absolute(cx: &Cx) -> String {
    href!(crate::app::sitemap).absolute().resolve(cx)
}

fn console(cx: &Cx) -> &BaseUrl {
    &context::<Console>(cx).base
}

/// Whether this site lists the hosted service's guides.
pub fn hosted(cx: &Cx) -> bool {
    context::<Console>(cx).hosted
}

pub fn console_home(cx: &Cx) -> String {
    console(cx).join(if self_hosted(cx) { "/auth" } else { "/" })
}

pub fn sign_in_status(cx: &Cx) -> Option<String> {
    (!embedded(cx)).then(|| console(cx).join("/auth/status"))
}

/// Signing out, which stands where Sign up does for somebody signed in, so
/// only where that is. The console asks before it posts the sign-out.
pub fn logout(cx: &Cx) -> Option<String> {
    let console = context::<Console>(cx);
    console.sign_up.then(|| console.base.join("/auth/logout"))
}

/// The console's sign-in.
pub fn login(cx: &Cx) -> String {
    console(cx).join("/auth/sign-in")
}

/// The console's sign-in, opening on the provider's sign-up screen, where
/// there is one.
pub fn signup(cx: &Cx) -> Option<String> {
    let console = context::<Console>(cx);
    console.sign_up.then(|| console.base.join("/auth/sign-up"))
}
