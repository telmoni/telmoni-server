//! Every internal URL, built with `href!` from the handler it points at, so a
//! moved module or a renamed parameter is a compile error, not a dead link.

use serde::{Deserialize, Serialize};
use telmoni_types::{EvaluationId, MachineId, MemoryId, WorkspaceId};
use topcoat::{
    context::{BaseUrl, Cx, context},
    router::{
        error::{bad_request, not_found},
        href, query_params, request,
    },
    runtime::{link_attrs, prefetch_mode},
    view::Attributes,
};

use crate::app::{
    _console::{
        device,
        invite::token,
        new,
        oauth::{self, authorize},
        settings::{
            account as settings_account, billing as settings_billing,
            notifications as settings_notifications, preferences as settings_preferences,
            privacy as settings_privacy, workspaces as settings_workspaces,
        },
        workspaces::workspace::{
            self as workspace,
            _sections::{
                self as sections, audit_log, clients, evaluations, machines, members, memory,
                settings, usage,
            },
        },
    },
    _well_known,
    auth::{callback, login, logout, refused, signup},
    docs, mcp, preferences,
};

pub const REPO_URL: &str = "https://github.com/telmoni/telmoni";

/// A link within the app, as attributes to spread on an `<a>` (`href`
/// included): the runtime opens it in place, without reloading the document,
/// and loads it ahead on a hover. Without a script it is an ordinary link.
pub fn nav(cx: &Cx, href: String) -> Attributes {
    link_attrs(cx, href, prefetch_mode(cx))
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

/// A path on this site as a full URL, for files read by machines.
pub fn absolute(cx: &Cx, path: &str) -> String {
    base(cx).join(path)
}

/// This request's path and query, as the browser asked for it.
pub fn here(cx: &Cx) -> String {
    request::uri(cx)
        .path_and_query()
        .map_or("/", |p| p.as_str())
        .to_owned()
}

pub fn home(cx: &Cx) -> String {
    href!(crate::app::home).resolve(cx)
}

/// The public splash even when a session would otherwise enter the console.
pub fn splash(cx: &Cx) -> String {
    href!(crate::app::home)
        .query([("splash", true)])
        .resolve(cx)
}

/// The home page as a full URL, for a provider to send the browser back to.
pub fn home_absolute(cx: &Cx) -> String {
    href!(crate::app::home).absolute().resolve(cx)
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
    href!(login::login)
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
    href!(login::login)
        .query(ReturnTo { return_to })
        .query(Again { again: true })
        .resolve(cx)
}

/// Sign-in with no particular page to come back to.
pub fn login_plain(cx: &Cx) -> String {
    href!(login::login).resolve(cx)
}

/// Sign-in, opening on the provider's sign-up screen.
pub fn signup(cx: &Cx) -> String {
    href!(signup::signup).resolve(cx)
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

/// This page with the New workspace panel open over it.
pub fn create_workspace_here(cx: &Cx) -> String {
    with_query(request::uri(cx).path(), &panel(Create::Workspace))
}

/// This page with no panel open.
pub fn here_without_panel(cx: &Cx) -> String {
    request::uri(cx).path().to_owned()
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

pub fn memory(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(memory::page, workspace::workspace: workspace).resolve(cx)
}

/// The proposal the Memory page opens for its review: one version of a team
/// memory.
#[query_params(error = bad_request)]
#[derive(Serialize)]
pub struct Opened {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposal: Option<MemoryId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<i64>,
}

/// The Memory page opened on the proposal `version` of the team memory `id`:
/// that version whatever became of it, never the one after it.
pub fn proposal(cx: &Cx, workspace: WorkspaceId, id: MemoryId, version: i64) -> String {
    href!(memory::page, workspace::workspace: workspace)
        .query(Opened {
            proposal: Some(id),
            version: Some(version),
        })
        .resolve(cx)
}

/// The proposal this page was asked to open; none when it was not. A memory
/// named without its version names no proposal: "not found".
pub fn opened_proposal(cx: &Cx) -> topcoat::Result<Option<(MemoryId, i64)>> {
    let opened = query_params::<Opened>(cx)?;
    match (opened.proposal, opened.version) {
        (Some(id), Some(version)) => Ok(Some((id, version))),
        (Some(_), None) => Err(not_found().into()),
        (None, _) => Ok(None),
    }
}

pub fn evaluations(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(evaluations::page, workspace::workspace: workspace).resolve(cx)
}

/// The record the Evaluations page shows runs of side by side.
#[query_params(error = bad_request)]
#[derive(Serialize)]
pub struct Shown {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<EvaluationId>,
}

/// The Evaluations page showing `record`'s runs side by side.
pub fn evaluation(cx: &Cx, workspace: WorkspaceId, record: EvaluationId) -> String {
    href!(evaluations::page, workspace::workspace: workspace)
        .query(Shown {
            record: Some(record),
        })
        .resolve(cx)
}

/// The record this page was asked to show; none when it was not.
pub fn shown_record(cx: &Cx) -> topcoat::Result<Option<EvaluationId>> {
    Ok(query_params::<Shown>(cx)?.record)
}

pub fn machines(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(machines::page, workspace::workspace: workspace).resolve(cx)
}

pub fn clients(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(clients::page, workspace::workspace: workspace).resolve(cx)
}

pub fn usage(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(usage::page, workspace::workspace: workspace).resolve(cx)
}

/// The account's Billing page.
pub fn billing(cx: &Cx) -> String {
    href!(settings_billing::page).resolve(cx)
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

pub fn machine_session(cx: &Cx, id: MachineId) -> String {
    href!(settings_privacy::page).fragment(id).resolve(cx)
}

pub fn docs(cx: &Cx) -> String {
    href!(docs::index).resolve(cx)
}

pub fn plans(cx: &Cx) -> String {
    href!(crate::app::plans::page).resolve(cx)
}

pub fn doc_export(cx: &Cx, slug: &str, format: docs::Format) -> String {
    href!(docs::export)
        .query(docs::Edition {
            page: slug.to_owned(),
            format,
        })
        .resolve(cx)
}

pub fn doc_question(cx: &Cx) -> String {
    href!(docs::question).resolve(cx)
}

// ── MCP and its sign-in ─────────────────────────────────────────────────────

/// A workspace's MCP endpoint, as a full URL: the resource its tokens are
/// issued for.
pub fn mcp_absolute(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(mcp::serve, mcp::workspace: workspace)
        .absolute()
        .resolve(cx)
}

/// The workspace whose endpoint `resource` names, as a client sends it back
/// (RFC 8707): exactly [`mcp_absolute`]'s URL, or that with a trailing slash.
pub fn mcp_workspace(cx: &Cx, resource: &str) -> Option<WorkspaceId> {
    let resource = resource.strip_suffix('/').unwrap_or(resource);
    let id = resource.rsplit('/').next()?;
    let workspace = id.parse::<WorkspaceId>().ok()?;
    (mcp_absolute(cx, workspace) == resource).then_some(workspace)
}

/// Where a client learns how to sign in to a workspace's endpoint (RFC 9728).
pub fn protected_resource_absolute(cx: &Cx, workspace: WorkspaceId) -> String {
    href!(_well_known::protected_resource, _well_known::workspace: workspace)
        .absolute()
        .resolve(cx)
}

/// This site as an OAuth issuer: its address, without a trailing slash.
pub fn oauth_issuer(cx: &Cx) -> String {
    let home = home_absolute(cx);
    home.strip_suffix('/').map_or(home.clone(), str::to_owned)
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

pub fn oauth_token_absolute(cx: &Cx) -> String {
    href!(oauth::token).absolute().resolve(cx)
}

pub fn oauth_register_absolute(cx: &Cx) -> String {
    href!(oauth::register).absolute().resolve(cx)
}

/// A docs page as a full URL, for what machines read.
pub fn doc_absolute(cx: &Cx, slug: &str) -> String {
    debug_assert!(
        docs::PAGES.iter().any(|page| page.slug == slug),
        "no docs page {slug:?}"
    );
    href!(docs::article::page, docs::article::article: slug)
        .absolute()
        .resolve(cx)
}

/// A page of the docs by its slug in `docs::PAGES`; the empty slug is the
/// index.
pub fn doc(cx: &Cx, slug: &str) -> String {
    // A slug is not a handler, so the tests that render the docs check it.
    debug_assert!(
        docs::PAGES.iter().any(|page| page.slug == slug),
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

/// The web app manifest, for installing the site as an app.
pub fn manifest(cx: &Cx) -> String {
    href!(crate::app::manifest).resolve(cx)
}

/// The sitemap as a full URL, for robots.txt.
pub fn sitemap_absolute(cx: &Cx) -> String {
    href!(crate::app::sitemap).absolute().resolve(cx)
}

/// What robots.txt keeps crawlers out of: sign-in, new workspaces,
/// settings and invitations, by a page or the folder its pages share.
pub fn not_for_crawlers(cx: &Cx) -> [String; 4] {
    [
        folder(href!(login::login).resolve(cx)),
        href!(new::page).resolve(cx),
        href!(crate::app::_console::settings::open).resolve(cx),
        invite_folder(cx),
    ]
}

/// The folder invitations' pages share, each URL there holding a bearer
/// token.
pub fn invite_folder(cx: &Cx) -> String {
    folder(href!(token::page, token::token: "_").resolve(cx))
}
