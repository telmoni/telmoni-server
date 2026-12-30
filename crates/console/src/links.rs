//! Every internal URL, built with `href!` from the handler it points at, so a
//! moved module or a renamed parameter is a compile error, not a dead link.

use serde::{Deserialize, Serialize};
use telmoni_auth::session::BrowserSignIn;
use telmoni_docs::HeaderLinks;
use telmoni_types::{CredentialId, DeviceId, WorkspaceId};
use topcoat::{
    context::{BaseUrl, Cx, context},
    router::{error::bad_request, href, query_params, request},
    runtime::{link_attrs, prefetch_mode},
    view::{Attributes, attributes},
};

use crate::app::{
    _console::{
        device::{self, browser},
        invite::token,
        new,
        oauth::authorize,
        settings::{
            account as settings_account, notifications as settings_notifications,
            preferences as settings_preferences, privacy as settings_privacy,
            workspaces as settings_workspaces,
        },
        workspaces::workspace::{
            self as workspace,
            _sections::{self as sections, api_keys, audit_log, devices, members, settings},
        },
    },
    auth::{callback, logout, refused, sign_in},
    preferences,
};
use crate::components::cli_name;

pub const REPO_URL: &str = "https://github.com/telmoni/telmoni";

pub(crate) fn website_home(cx: &Cx) -> Option<String> {
    match context::<crate::Pages>(cx).local_site {
        Some(telmoni_docs::Mount::Website) => Some(root(cx)),
        Some(telmoni_docs::Mount::Preview) => Some(href!("/website").resolve(cx)),
        None => crate::pages::website(cx).map(|site| site.home.clone()),
    }
}

/// A link within the app, as attributes to spread on an `<a>` (`href`
/// included): the runtime opens it in place, without reloading the document,
/// and loads it ahead on a hover. Without a script it is an ordinary link.
pub fn nav(cx: &Cx, href: String) -> Attributes {
    link_attrs(cx, href, prefetch_mode(cx))
}

/// The public site is a separate document. Standalone consoles keep their local home.
pub(crate) fn brand_home(cx: &Cx, fallback: String) -> Attributes {
    if let Some(home) = website_home(cx) {
        attributes! { href=(home) rel="noreferrer" }
    } else {
        nav(cx, fallback)
    }
}

#[derive(Serialize)]
struct ReturnTo<'a> {
    return_to: &'a str,
}

fn base(cx: &Cx) -> &BaseUrl {
    context::<BaseUrl>(cx)
}

/// Whether the site is served over HTTPS, so its cookies are `Secure`.
pub fn https(cx: &Cx) -> bool {
    base(cx).as_str().starts_with("https://")
}

/// This request's path and query, as the browser asked for it.
pub fn here(cx: &Cx) -> String {
    request::uri(cx)
        .path_and_query()
        .map_or("/", |p| p.as_str())
        .to_owned()
}

pub(crate) fn docs(cx: &Cx) -> Option<String> {
    crate::pages::website(cx)
        .map(|site| site.docs.clone())
        .or_else(|| {
            context::<crate::Pages>(cx)
                .local_site
                .map(|_| href!("/docs").resolve(cx))
        })
}

pub(crate) fn mcp_guide(cx: &Cx) -> Option<String> {
    crate::pages::website(cx)
        .map(|site| site.mcp_guide.clone())
        .or_else(|| {
            context::<crate::Pages>(cx)
                .local_site
                .map(|_| href!("/docs/mcp").absolute().resolve(cx))
        })
}

/// The home page's header over a page served here, for a reader who is or
/// isn't signed in.
pub(crate) fn header(cx: &Cx, signed_in: bool) -> HeaderLinks {
    let sign_up = signup(cx);
    HeaderLinks {
        home: website_home(cx).unwrap_or_else(|| home(cx)),
        docs: docs(cx),
        pages: crate::pages::footer_links(cx),
        sign_in: login_plain(cx),
        // It stands where Sign up does, so only where that is.
        sign_out: sign_up.is_some().then(|| logout(cx)),
        sign_up,
        console: home(cx),
        signed_in,
        sign_in_status: None,
    }
}

/// The console entry opens the person's workspace or starts sign-in.
pub fn home(cx: &Cx) -> String {
    if context::<crate::Pages>(cx).site_at_root() {
        href!(crate::app::auth::home).resolve(cx)
    } else {
        root(cx)
    }
}

/// Return here when a provider leaves a notice for the browser.
pub fn home_absolute(cx: &Cx) -> String {
    if context::<crate::Pages>(cx).site_at_root() {
        href!(crate::app::auth::home).absolute().resolve(cx)
    } else {
        server_url(cx)
    }
}

pub fn root(cx: &Cx) -> String {
    href!("/").resolve(cx)
}

pub fn server_url(cx: &Cx) -> String {
    href!("/").absolute().resolve(cx)
}

pub fn new_workspace(cx: &Cx) -> String {
    href!(new::page).resolve(cx)
}

/// A side panel a console page opens over itself.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Create {
    Workspace,
    Invite,
    Key,
}

/// What a console page's query asks of the shell, as the links here write
/// it: a side panel over the page, and the assistant's window on a
/// conversation (an id, `history`, or anything else for a new one).
#[query_params(error = bad_request)]
#[derive(Serialize, Default)]
pub struct Console {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub create: Option<Create>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assistant: Option<String>,
}

/// This request's console query; none when it is not one, since the shell
/// around every console page must not fail.
pub fn console(cx: &Cx) -> Option<&Console> {
    query_params::<Console>(cx).ok()
}

/// A members list's search, as its form sends it: text to find in a name or
/// an address.
#[query_params(error = bad_request)]
#[derive(Serialize)]
pub struct Search {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub q: Option<String>,
}

/// What this page's list is searched for; nothing when it is not. No name or
/// address holds a control character, and Postgres takes no NUL in text.
pub fn search(cx: &Cx) -> topcoat::Result<&str> {
    let search = query_params::<Search>(cx)?.q.as_deref().unwrap_or_default();
    if search.chars().any(char::is_control) {
        return Err(bad_request("A search cannot hold control characters.").into());
    }
    Ok(search.trim())
}

/// A list's page (`path`, without a query) searched for `search`: the page
/// as it is, for nothing.
pub fn searched(path: &str, search: &str) -> String {
    with_query(
        path,
        &Search {
            q: (!search.is_empty()).then(|| search.to_owned()),
        },
    )
}

/// Sign-in, coming back to `return_to`.
pub fn login(cx: &Cx, return_to: &str) -> String {
    href!(sign_in::sign_in)
        .query(ReturnTo { return_to })
        .resolve(cx)
}

#[derive(Serialize)]
struct Again {
    again: bool,
}

/// A fresh sign-in, coming back to `return_to`: it goes to the provider even
/// while a session lasts, so the new session starts before the old one ends.
pub fn login_again(cx: &Cx, return_to: &str) -> String {
    href!(sign_in::sign_in)
        .query(ReturnTo { return_to })
        .query(Again { again: true })
        .resolve(cx)
}

/// Sign-in with no particular page to come back to.
pub fn login_plain(cx: &Cx) -> String {
    href!(sign_in::sign_in).resolve(cx)
}

/// Sign-in, opening on the provider's sign-up screen, where there is one. The
/// router adds that route by hand, so this spells out its path.
pub fn signup(cx: &Cx) -> Option<String> {
    let offered = context::<crate::SignUp>(cx).0;
    offered.then(|| href!("/auth/sign-up").resolve(cx))
}

pub fn refused(cx: &Cx) -> String {
    href!(refused::page).resolve(cx)
}

/// Where a person answers a CLI's sign-in.
pub fn device(cx: &Cx) -> String {
    href!(device::page).resolve(cx)
}

/// The device page as a full URL, for the CLI to show.
pub fn device_absolute(cx: &Cx) -> String {
    href!(device::page).absolute().resolve(cx)
}

#[derive(Serialize)]
struct UserCode<'a> {
    code: &'a str,
}

/// The device page with `code` filled in, as a full URL.
pub fn device_code_absolute(cx: &Cx, code: &str) -> String {
    href!(device::page)
        .query(UserCode { code })
        .absolute()
        .resolve(cx)
}

#[derive(Serialize)]
struct InBrowser<'a> {
    port: u16,
    code_challenge: &'a str,
    state: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    client: Option<&'a str>,
}

/// Where a person approves the sign-in of the CLI on their own computer, as a
/// full URL; a client not known by name goes unsaid.
pub fn device_browser_absolute(cx: &Cx, asked: &BrowserSignIn, user_agent: Option<&str>) -> String {
    href!(browser::page)
        .query(InBrowser {
            port: asked.port(),
            code_challenge: asked.challenge(),
            state: asked.state(),
            client: user_agent.filter(|_| cli_name(user_agent).is_some()),
        })
        .absolute()
        .resolve(cx)
}

/// `path` without its last segment: the folder a route is in.
fn parent(mut path: String) -> String {
    path.truncate(path.rfind('/').unwrap_or_default());
    path
}

/// The folder `path` is in, its closing slash kept.
fn folder(mut path: String) -> String {
    path.truncate(path.rfind('/').map_or(0, |slash| slash + 1));
    path
}

/// The folder sign-in's routes share: the only place its attempt's cookie
/// is sent.
pub fn auth_folder(cx: &Cx) -> String {
    parent(href!(callback::callback).resolve(cx))
}

pub fn logout(cx: &Cx) -> String {
    href!(logout::logout).resolve(cx)
}

pub fn preferences(cx: &Cx) -> String {
    href!(preferences::save).resolve(cx)
}

/// The workspace prefix has no page of its own. The catch-all renders the shared 404 here.
pub fn missing_workspace(cx: &Cx) -> String {
    topcoat::router::path_param!(*rest);
    href!(crate::app::not_found::not_found, rest: ["workspaces"]).resolve(cx)
}

pub fn workspace(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(sections::page, workspace::workspace: workspace).resolve(cx)
}

pub fn members(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(members::page, workspace::workspace: workspace).resolve(cx)
}

pub fn settings(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(settings::page, workspace::workspace: workspace).resolve(cx)
}

/// Where the assistant's window posts its forms without JavaScript: the
/// workspace's own page.
pub fn assistant_action(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(sections::assistant, workspace::workspace: workspace).resolve(cx)
}

/// `path` (a page's own, without a query) with `query`, written as `href!`
/// writes one: for this page, which no handler names here.
fn with_query(path: &str, query: &impl Serialize) -> String {
    match serde_urlencoded::to_string(query) {
        Ok(query) if !query.is_empty() => format!("{path}?{query}"),
        _ => path.to_owned(),
    }
}

/// `path` (a page's own, without a query) with the assistant's window open on
/// `opened` (a conversation, `history` or `new`).
pub fn with_assistant(path: &str, opened: &str) -> String {
    with_query(
        path,
        &Console {
            assistant: Some(opened.to_owned()),
            ..Console::default()
        },
    )
}

/// An invitation's full URL, scheme and host included: it is sent to someone.
pub fn invite_absolute(cx: &Cx, token: &str) -> String {
    href!(token::page, token::token: token)
        .absolute()
        .resolve(cx)
}

fn panel(create: Create) -> Console {
    Console {
        create: Some(create),
        ..Console::default()
    }
}

/// The members page with the Invite member panel open; an invitation made
/// or refused comes back to it.
pub fn create_invite(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(members::page, workspace::workspace: workspace)
        .query(panel(Create::Invite))
        .resolve(cx)
}

#[query_params(error = bad_request)]
#[derive(Serialize)]
struct KeyPage {
    after: Option<CredentialId>,
}

pub fn keys_after(cx: &Cx) -> topcoat::Result<Option<CredentialId>> {
    Ok(query_params::<KeyPage>(cx)?.after)
}

pub fn api_keys(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(api_keys::page, workspace::workspace: workspace).resolve(cx)
}

pub fn more_keys(cx: &Cx, workspace: WorkspaceId, after: CredentialId) -> String {
    href!(api_keys::page, workspace::workspace: workspace)
        .query(KeyPage { after: Some(after) })
        .resolve(cx)
}

pub fn create_key(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(api_keys::page, workspace::workspace: workspace)
        .query(panel(Create::Key))
        .resolve(cx)
}

/// This page with the New workspace panel open over it.
pub fn create_workspace_here(cx: &Cx) -> String {
    with_query(request::uri(cx).path(), &panel(Create::Workspace))
}

/// This page with no panel open.
pub fn here_without_panel(cx: &Cx) -> String {
    request::uri(cx).path().to_owned()
}

/// The page itself, whatever the shell has open over it, with the part of its
/// list it shows: console.js starts each at its top.
pub fn page(cx: &Cx) -> String {
    match console(cx) {
        Some(Console {
            create: None,
            assistant: None,
        }) => here(cx),
        _ => here_without_panel(cx),
    }
}

/// A path a browser asked to come back to, if it is one on this site, without
/// its query or fragment: the page as it stands, with nothing open over it.
pub fn return_path(raw: &str) -> Option<String> {
    telmoni_auth::session::safe_return_to(raw)
        .map(|path| path.split(['?', '#']).next().unwrap_or("/").to_owned())
}

pub fn is_new_workspace(cx: &Cx) -> bool {
    href!(new::page).is_current(cx)
}

pub fn audit_log(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(audit_log::page, workspace::workspace: workspace).resolve(cx)
}

pub fn audit_log_export(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(audit_log::csv, workspace::workspace: workspace).resolve(cx)
}

pub fn devices(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(devices::page, workspace::workspace: workspace).resolve(cx)
}

/// Every workspace the person belongs to, to manage.
pub fn settings_workspaces(cx: &Cx) -> String {
    href!(settings_workspaces::page).resolve(cx)
}

pub fn settings_account(cx: &Cx) -> String {
    href!(settings_account::page).resolve(cx)
}

pub fn settings_notifications(cx: &Cx) -> String {
    href!(settings_notifications::page).resolve(cx)
}

pub fn settings_preferences(cx: &Cx) -> String {
    href!(settings_preferences::page).resolve(cx)
}

pub fn settings_privacy(cx: &Cx) -> String {
    href!(settings_privacy::page).resolve(cx)
}

pub fn device_session(cx: &Cx, id: DeviceId) -> String {
    href!(settings_privacy::page).fragment(id).resolve(cx)
}

// ── MCP and its sign-in ─────────────────────────────────────────────────────

/// This site as an OAuth issuer: its address, without a trailing slash.
pub fn oauth_issuer(cx: &Cx) -> String {
    base(cx).as_str().to_owned()
}

/// The consent page, as its own form posts to it.
pub fn oauth_authorize(cx: &Cx) -> String {
    href!(authorize::page).resolve(cx)
}

/// The consent page for the request `asked`, as a client sends a person to it.
pub fn oauth_authorize_with(cx: &Cx, asked: &impl Serialize) -> String {
    href!(authorize::page).query(asked).resolve(cx)
}

pub fn oauth_authorize_absolute(cx: &Cx) -> String {
    href!(authorize::page).absolute().resolve(cx)
}

/// The web app manifest, for installing the site as an app.
pub fn manifest(cx: &Cx) -> String {
    href!(crate::app::manifest).resolve(cx)
}

/// The folder invitations' pages share, each URL there holding a bearer
/// token.
pub fn invite_folder(cx: &Cx) -> String {
    folder(href!(token::page, token::token: "_").resolve(cx))
}
