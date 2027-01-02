//! Requests against a real router and Postgres, shared with deployment page tests.
pub mod cli;

use sqlx::PgPool;
use std::{
    path::Path,
    sync::OnceLock,
    time::{Duration, SystemTime},
};
use telmoni_auth::{
    Auth, Entitlements,
    test_support::{join, person},
};
use telmoni_mail::Mailer;
use telmoni_types::{PersonId, Role, TokenHash, WorkspaceId, dto::WorkspaceSummary};
use topcoat::{
    asset::AssetBundle,
    router::{Body, HeaderMap, Router, StatusCode, to_bytes},
    session::Token,
};

/// Exact routes and SDK operation IDs shared by all deployments.
pub const API: &[(&str, &str)] = &[
    ("DELETE /v1/auth/session", "endSession"),
    ("DELETE /v1/workspaces/{workspace}", "deleteWorkspace"),
    (
        "DELETE /v1/workspaces/{workspace}/api-keys/{key}",
        "revokeApiKey",
    ),
    ("GET /v1/auth/session", "getSession"),
    ("GET /v1/workspaces", "listWorkspaces"),
    ("GET /v1/workspaces/{workspace}", "getWorkspace"),
    ("GET /v1/workspaces/{workspace}/api-keys", "listApiKeys"),
    ("POST /v1/auth/browser-sign-ins", "startBrowserSignIn"),
    ("POST /v1/auth/device-codes", "startDeviceSignIn"),
    ("POST /v1/auth/token", "exchangeToken"),
    ("POST /v1/workspaces", "createWorkspace"),
    ("POST /v1/workspaces/{workspace}/api-keys", "issueApiKey"),
];

/// Every other route of the core, none of them a second API: the console, its
/// sign-in, MCP and OAuth.
const CONSOLE: &[&str] = &[
    "* /{*rest}",
    "GET /",
    "GET /.well-known/oauth-authorization-server",
    "GET /.well-known/oauth-protected-resource/mcp/{workspace}",
    "GET /auth",
    "GET /auth/callback",
    "GET /auth/logout",
    "GET /auth/refused",
    "GET /auth/sign-in",
    "GET /auth/status",
    "GET /device",
    "GET /device/browser",
    "GET /favicon.ico",
    "GET /invite/{token}",
    "GET /manifest.webmanifest",
    "GET /new",
    "GET /oauth/authorize",
    "GET /readyz",
    "GET /robots.txt",
    "GET /settings",
    "GET /settings/account",
    "GET /settings/notifications",
    "GET /settings/preferences",
    "GET /settings/privacy",
    "GET /settings/workspaces",
    "GET /workspaces/{workspace}",
    "GET /workspaces/{workspace}/audit-log",
    "GET /workspaces/{workspace}/audit-log/export.csv",
    "GET /workspaces/{workspace}/devices",
    "GET /workspaces/{workspace}/members",
    "GET /workspaces/{workspace}/settings",
    "POST /auth/logout",
    "POST /console/assistant",
    "POST /console/assistant/ask",
    "POST /console/assistant/delete",
    "POST /console/assistant/stop",
    "POST /console/inbox",
    "POST /device",
    "POST /device/browser",
    "POST /invite/{token}",
    "POST /mcp/{workspace}",
    "POST /new",
    "POST /oauth/authorize",
    "POST /oauth/register",
    "POST /oauth/token",
    "POST /preferences",
    "POST /preferences/remember",
    "POST /settings/account",
    "POST /settings/notifications",
    "POST /settings/privacy",
    "POST /settings/workspaces",
    "POST /workspaces/{workspace}",
    "POST /workspaces/{workspace}/members",
    "GET /workspaces/{workspace}/api-keys",
    "POST /workspaces/{workspace}/api-keys",
    "POST /workspaces/{workspace}/settings",
];

pub const DOCS: &[&str] = &[
    "GET /docs",
    "GET /docs/{*path}",
    "GET /llms.txt",
    "GET /llms-full.txt",
    "GET /sitemap.xml",
];

/// Enumerate assets independently so unexpected paths under the asset prefix count too.
pub fn check_routes(router: &Router, bundle: AssetBundle, extra: &[&str]) {
    use topcoat::asset::RouterBuilderAssetExt;
    use topcoat::font::RouterBuilderFontExt;
    let assets = Router::builder().discover_fonts().assets(bundle).build();
    let mut expected = registered(&assets);
    expected.extend(API.iter().map(|(route, _)| (*route).to_owned()));
    expected.extend(CONSOLE.iter().chain(extra).map(|route| (*route).to_owned()));
    expected.sort_unstable();
    assert_eq!(registered(router), expected);
}

fn registered(router: &Router) -> Vec<String> {
    use std::fmt::Write as _;
    use topcoat::router::{Methods, PathSegment};
    let mut routes = Vec::new();
    for route in router.routes() {
        let mut path = String::new();
        for segment in route.path().segments() {
            if !matches!(segment, PathSegment::Group(_)) {
                write!(path, "/{segment}").unwrap();
            }
        }
        if path.is_empty() {
            path.push('/');
        }
        match route.methods() {
            Methods::Any => routes.push(format!("* {path}")),
            Methods::Only(methods) => {
                for method in methods {
                    routes.push(format!("{method} {path}"));
                }
            }
        }
    }
    routes.sort_unstable();
    routes
}

// The app as the tests reach it.

pub const BASE: &str = "http://127.0.0.1:3000";
pub const FORM: &str = "application/x-www-form-urlencoded";

/// `rest` under `workspace`'s address: ids are minted each run, so every
/// path is built from the one a test holds.
pub fn ws(workspace: impl std::fmt::Display, rest: &str) -> String {
    format!("/workspaces/{workspace}{rest}")
}

pub struct App {
    pub base: String,
    pub router: Router,
    pub auth: Auth,
    pub pool: PgPool,
}

/// The parts a router may have beyond the core's; each is off when `None`.
#[derive(Default)]
pub struct Extras {
    pub mail: Option<Mailer>,
    pub agent: Option<telmoni_agent::Agent>,
    pub proxies: telmoni_server::Proxies,
    pub pages: telmoni_server::Pages,
}

impl App {
    /// The real router with `extras`, and every other part off.
    pub fn with(assets: AssetBundle, auth: Auth, pool: PgPool, extras: Extras) -> Self {
        Self::at(assets, auth, pool, extras, BASE)
    }

    pub fn at(assets: AssetBundle, auth: Auth, pool: PgPool, extras: Extras, base: &str) -> Self {
        let router = telmoni_server::router(
            auth.clone(),
            assets,
            base,
            telmoni_server::Mail(extras.mail),
            extras
                .agent
                .unwrap_or_else(|| telmoni_agent::Agent::disabled(auth.clone())),
            extras.proxies,
            extras.pages,
        )
        .unwrap();
        Self {
            base: base.to_owned(),
            router,
            auth,
            pool,
        }
    }

    pub fn new(assets: AssetBundle, auth: Auth, pool: PgPool) -> Self {
        Self::with(assets, auth, pool, Extras::default())
    }

    pub async fn person(&self, name: &str) -> PersonId {
        person(&self.pool, name).await
    }

    pub async fn join(&self, workspace: WorkspaceId, person: PersonId, role: Role) {
        join(&self.pool, workspace, person, role).await;
    }

    /// A live session for `person`, as the cookie a browser would send.
    pub async fn session(&self, person: PersonId) -> String {
        self.session_through(person, None).await
    }

    /// A live session that the provider's own session `provider` began.
    pub async fn session_through(&self, person: PersonId, provider: Option<&str>) -> String {
        let token = Token::random();
        self.live_session(person, TokenHash::from(*token.hash()), provider)
            .await;
        format!("__Host-telmoni_session={}", token.encode())
    }

    /// An hour's session of `person`'s under `hash`, begun on the provider's
    /// session `provider`, if any.
    pub async fn live_session(&self, person: PersonId, hash: TokenHash, provider: Option<&str>) {
        self.auth
            .record_session(
                person,
                hash,
                SystemTime::now() + Duration::from_secs(3600),
                provider,
                None,
                None,
            )
            .await
            .unwrap();
    }

    /// A workspace `name`, its owner, a member and an outsider, each
    /// signed in.
    pub async fn peopled(&self, name: &str) -> Peopled {
        let label = name.to_lowercase().replace(' ', "-");
        let owner = self.person(&format!("{label}-owner")).await;
        let member = self.person(&format!("{label}-member")).await;
        let outsider = self.person(&format!("{label}-outsider")).await;
        let workspace = self.auth.create_workspace(owner, name).await.unwrap();
        self.join(workspace.id, member, Role::Member).await;
        Peopled {
            owner_cookie: self.session(owner).await,
            member_cookie: self.session(member).await,
            outsider_cookie: self.session(outsider).await,
            workspace_id: workspace.id,
            owner,
            member,
        }
    }

    /// Ada, signed in, and the workspace Lab she founds: her id, its id and
    /// her session's cookie.
    pub async fn lab_of_ada(&self) -> (PersonId, WorkspaceId, String) {
        let ada = self.person("ada").await;
        let lab = self.auth.create_workspace(ada, "Lab").await.unwrap().id;
        (ada, lab, self.session(ada).await)
    }

    /// `count` more members of `workspace`, named `crowd-000` on.
    pub async fn crowd(&self, workspace: WorkspaceId, count: usize) -> Vec<PersonId> {
        let mut crowd = Vec::with_capacity(count);
        for n in 0..count {
            let person = self.person(&format!("crowd-{n:03}")).await;
            self.join(workspace, person, Role::Member).await;
            crowd.push(person);
        }
        crowd
    }

    /// The workspace made with `person`'s account, which their first visit
    /// to the console founds.
    pub async fn default_workspace(&self, person: PersonId) -> WorkspaceSummary {
        self.auth
            .workspaces(person)
            .await
            .unwrap()
            .into_iter()
            .find(WorkspaceSummary::is_own_default)
            .expect("the workspace made with the account")
    }

    /// `headers` as given, and `body` with its content type.
    pub async fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<(&str, &str)>,
    ) -> Reply {
        let mut request = http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base))
            .header("host", self.base.split_once("://").unwrap().1);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let body = match body {
            Some((kind, body)) => {
                request = request.header("content-type", kind);
                Body::from(body.to_owned())
            }
            None => Body::empty(),
        };
        Reply::read(self.router.handle(request.body(body).unwrap()).await).await
    }

    pub async fn get(&self, path: &str, cookie: Option<&str>) -> Reply {
        let headers: Vec<_> = cookie
            .map(|cookie| ("cookie", cookie))
            .into_iter()
            .collect();
        self.send("GET", path, &headers, None).await
    }

    /// A form posted from the site's own pages.
    pub async fn post(&self, path: &str, cookie: Option<&str>, form: &str) -> Reply {
        self.post_from(&self.base, path, cookie, form).await
    }

    /// A form posted from a page at `origin`.
    pub async fn post_from(
        &self,
        origin: &str,
        path: &str,
        cookie: Option<&str>,
        form: &str,
    ) -> Reply {
        let mut headers = vec![("origin", origin)];
        headers.extend(cookie.map(|cookie| ("cookie", cookie)));
        self.send("POST", path, &headers, Some((FORM, form))).await
    }
}

/// What [`App::peopled`] makes.
pub struct Peopled {
    pub workspace_id: WorkspaceId,
    pub owner: PersonId,
    pub member: PersonId,
    pub owner_cookie: String,
    pub member_cookie: String,
    pub outsider_cookie: String,
}

/// An answer, read whole.
#[must_use]
pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
}

impl Reply {
    pub async fn read(response: http::Response<Body>) -> Self {
        let status = response.status();
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        Self {
            status,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(|value| value.to_str().unwrap())
    }

    pub fn location(&self) -> Option<&str> {
        self.header("location")
    }

    pub fn cache_control(&self) -> Option<&str> {
        self.header("cache-control")
    }

    /// Each `set-cookie`, whole.
    pub fn cookies(&self) -> impl Iterator<Item = &str> {
        self.headers
            .get_all("set-cookie")
            .iter()
            .map(|value| value.to_str().unwrap())
    }

    /// `name=value` of the cookie `name` that this answer sets.
    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.cookies()
            .filter_map(|cookie| cookie.split(';').next())
            .find(|pair| pair.split_once('=').is_some_and(|(key, _)| key == name))
    }

    /// Whether this answer leaves a one-time notice of `message`.
    pub fn flashed(&self, message: &str) -> bool {
        use topcoat::cookie::Cookie;
        self.cookie("telmoni_flash")
            .and_then(|wire| Cookie::parse_encoded(wire).ok())
            .is_some_and(|cookie| cookie.value() == message)
    }
}

/// The text between the first `start` and the next `end`.
pub fn between<'a>(body: &'a str, start: &str, end: &str) -> &'a str {
    let (_, after) = body
        .split_once(start)
        .unwrap_or_else(|| panic!("no {start:?} in the page"));
    after
        .split_once(end)
        .unwrap_or_else(|| panic!("no {end:?} after {start:?}"))
        .0
}

/// The text of the element whose start tag holds `attribute`.
pub fn element_text<'a>(body: &'a str, attribute: &str) -> &'a str {
    between(body, attribute, "</")
        .split_once('>')
        .unwrap_or_else(|| panic!("no end to the tag holding {attribute:?}"))
        .1
}

/// The whole start tag holding `attribute`: a spread's attributes may render
/// before it.
pub fn start_tag<'a>(body: &'a str, attribute: &str) -> &'a str {
    let at = body
        .find(attribute)
        .unwrap_or_else(|| panic!("no {attribute:?} in the page"));
    let open = body[..at]
        .rfind('<')
        .unwrap_or_else(|| panic!("no tag holds {attribute:?}"));
    let end = body[at..]
        .find('>')
        .unwrap_or_else(|| panic!("no end to the tag holding {attribute:?}"));
    &body[open..at + end]
}

/// This test executable's assets, bundled once a run into a directory of its
/// own under Cargo's, from the fonts `topcoat dev` cached.
pub fn assets(tmp: &str) -> AssetBundle {
    static ASSETS: OnceLock<AssetBundle> = OnceLock::new();
    ASSETS
        .get_or_init(|| {
            let tmp = Path::new(tmp);
            let dir = tmp.join(format!("router-test-assets-{}", std::process::id()));
            let exe = std::fs::read(std::env::current_exe().unwrap()).unwrap();
            let cache = tmp
                .parent()
                .expect("the target directory")
                .join("topcoat/cache/assets");
            topcoat_asset::Bundler::new(&topcoat_asset::BundlerConfig::new().cache_dir(cache))
                .bundle(&exe, &dir)
                .expect("bundling the test's assets");
            AssetBundle::load_dir(dir).unwrap()
        })
        .clone()
}

/// A model that answers with markup, or never answers at all.
pub struct DocumentationModel {
    pub answers: bool,
}

#[async_trait::async_trait]
impl telmoni_agent::model::Model for DocumentationModel {
    fn embedding_key(&self) -> String {
        "router-test-model".into()
    }
    async fn embed(
        &self,
        texts: &[String],
    ) -> Result<Vec<telmoni_agent::model::Embedding>, telmoni_types::Error> {
        let one = vec![1.0; telmoni_agent::DIMENSIONS];
        let embedding =
            telmoni_agent::model::Embedding::new(one).ok_or(telmoni_types::Error::Internal)?;
        Ok(texts.iter().map(|_| embedding.clone()).collect())
    }
    /// Markup, and a citation of each source given.
    async fn answer(
        &self,
        system: &str,
        _: &[telmoni_agent::model::Message],
        progress: tokio::sync::watch::Sender<String>,
    ) -> Result<telmoni_agent::model::Answer, telmoni_types::Error> {
        if !self.answers {
            std::future::pending::<()>().await;
        }
        let given = system.lines().filter(|line| line.starts_with('[')).count();
        let cited: Vec<usize> = (1..=given).collect();
        let text = format!("Answer <script>window.injected = true</script> {cited:?}");
        progress.send_replace(text.clone());
        Ok(telmoni_agent::model::Answer {
            text,
            limited: false,
        })
    }
}

pub struct RestrictedWorkspaces;

#[async_trait::async_trait]
impl Entitlements for RestrictedWorkspaces {
    fn workspace_creation_note(&self) -> Option<&'static str> {
        Some("Activation is required for new workspaces.")
    }

    async fn write_restriction(
        &self,
        _: &mut sqlx::PgConnection,
        _: WorkspaceId,
    ) -> Result<Option<String>, telmoni_types::Error> {
        Ok(Some("This workspace is read-only until activated.".into()))
    }
}
