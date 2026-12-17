//! The web layer in-process: requests go through the real router
//! (`Router::handle`) against a real Postgres. The opt-in CLI test also serves it on loopback.
//! Fast checks of what the browser suite would be slow to cover: redirects,
//! status codes, refusals, titles.
//!
//! Pages render the stylesheet and fonts from an asset bundle. The bundle a
//! binary uses is made for that exact build, so these tests bundle their own
//! executable, once per run.

use std::{
    fmt::Write as _,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, SystemTime},
};

use sqlx::PgPool;
use telmoni_auth::test_support::{ALL, NoAuditLog, auth, join, open_invites, person};
use telmoni_auth::{Auth, Billing, BillingStatus, Entitlements, NoLimits, Plan, SyncingMachine};
use telmoni_auth_provider::{Attempt, Email, Identity, Screen, SignIn};
use telmoni_log::test_support::Capture;
use telmoni_mail::{MailError, MailSender, Mailer};
use telmoni_types::{
    MachineId, PersonId, Role, TokenHash, WorkspaceId, dto::WorkspaceSummary, name::MAX_LEN,
};
use topcoat::{
    asset::AssetBundle,
    router::{Body, HeaderMap, Router, StatusCode, to_bytes},
    session::Token,
};
use uuid::Uuid;

// The app as the tests reach it.

const BASE: &str = "http://127.0.0.1:3000";
/// The cache rule for an answer that holds a secret or a one-time link.
const NO_STORE: &str = "no-store, max-age=0";
/// An open side panel.
const PANEL: &str = "data-slot=\"side-panel\"";
const FORM: &str = "application/x-www-form-urlencoded";

/// `rest` under `workspace`'s address: ids are minted each run, so every
/// path is built from the one a test holds.
fn ws(workspace: impl std::fmt::Display, rest: &str) -> String {
    format!("/workspaces/{workspace}{rest}")
}

struct App {
    base: String,
    router: Router,
    auth: Auth,
    pool: PgPool,
}

/// The parts a router may have beyond the core's; each is off when `None`.
#[derive(Default)]
struct Extras {
    mail: Option<Mailer>,
    agent: Option<telmoni_agent::Agent>,
    proxies: telmoni_web::Proxies,
}

impl App {
    /// The real router with `extras`, and every other part off.
    fn with(auth: Auth, pool: PgPool, extras: Extras) -> Self {
        Self::at(auth, pool, extras, BASE)
    }

    fn at(auth: Auth, pool: PgPool, extras: Extras, base: &str) -> Self {
        let router = telmoni_web::router(
            auth.clone(),
            assets(),
            base,
            telmoni_web::Mail(extras.mail),
            extras
                .agent
                .unwrap_or_else(|| telmoni_agent::Agent::disabled(auth.clone())),
            extras.proxies,
        )
        .unwrap();
        Self {
            base: base.to_owned(),
            router,
            auth,
            pool,
        }
    }

    fn new(auth: Auth, pool: PgPool) -> Self {
        Self::with(auth, pool, Extras::default())
    }

    async fn person(&self, name: &str) -> PersonId {
        person(&self.pool, name).await
    }

    async fn join(&self, workspace: WorkspaceId, person: PersonId, role: Role) {
        join(&self.pool, workspace, person, role).await;
    }

    /// A live session for `person`, as the cookie a browser would send.
    async fn session(&self, person: PersonId) -> String {
        self.session_through(person, None).await
    }

    /// A live session that the provider's own session `provider` began.
    async fn session_through(&self, person: PersonId, provider: Option<&str>) -> String {
        let token = Token::random();
        self.live_session(person, TokenHash::from(*token.hash()), provider)
            .await;
        format!("__Host-telmoni_session={}", token.encode())
    }

    /// An hour's session of `person`'s under `hash`, begun on the provider's
    /// session `provider`, if any.
    async fn live_session(&self, person: PersonId, hash: TokenHash, provider: Option<&str>) {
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
    async fn peopled(&self, name: &str) -> Peopled {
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
    async fn lab_of_ada(&self) -> (PersonId, WorkspaceId, String) {
        let ada = self.person("ada").await;
        let lab = self.auth.create_workspace(ada, "Lab").await.unwrap().id;
        (ada, lab, self.session(ada).await)
    }

    /// `count` more members of `workspace`, named `crowd-000` on.
    async fn crowd(&self, workspace: WorkspaceId, count: usize) -> Vec<PersonId> {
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
    async fn default_workspace(&self, person: PersonId) -> WorkspaceSummary {
        self.auth
            .workspaces(person)
            .await
            .unwrap()
            .into_iter()
            .find(WorkspaceSummary::is_own_default)
            .expect("the workspace made with the account")
    }

    /// `headers` as given, and `body` with its content type.
    async fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<(&str, &str)>,
    ) -> Reply {
        let mut request = http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base))
            .header("host", self.base.strip_prefix("http://").unwrap());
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

    async fn get(&self, path: &str, cookie: Option<&str>) -> Reply {
        let headers: Vec<_> = cookie
            .map(|cookie| ("cookie", cookie))
            .into_iter()
            .collect();
        self.send("GET", path, &headers, None).await
    }

    /// A form posted from the site's own pages.
    async fn post(&self, path: &str, cookie: Option<&str>, form: &str) -> Reply {
        self.post_from(&self.base, path, cookie, form).await
    }

    /// A form posted from a page at `origin`.
    async fn post_from(&self, origin: &str, path: &str, cookie: Option<&str>, form: &str) -> Reply {
        let mut headers = vec![("origin", origin)];
        headers.extend(cookie.map(|cookie| ("cookie", cookie)));
        self.send("POST", path, &headers, Some((FORM, form))).await
    }
}

/// What [`App::peopled`] makes.
struct Peopled {
    workspace_id: WorkspaceId,
    owner: PersonId,
    member: PersonId,
    owner_cookie: String,
    member_cookie: String,
    outsider_cookie: String,
}

/// An answer, read whole.
#[must_use]
struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Reply {
    async fn read(response: http::Response<Body>) -> Self {
        let status = response.status();
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        Self {
            status,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(|value| value.to_str().unwrap())
    }

    fn location(&self) -> Option<&str> {
        self.header("location")
    }

    fn cache_control(&self) -> Option<&str> {
        self.header("cache-control")
    }

    /// Each `set-cookie`, whole.
    fn cookies(&self) -> impl Iterator<Item = &str> {
        self.headers
            .get_all("set-cookie")
            .iter()
            .map(|value| value.to_str().unwrap())
    }

    /// `name=value` of the cookie `name` that this answer sets.
    fn cookie(&self, name: &str) -> Option<&str> {
        self.cookies()
            .filter_map(|cookie| cookie.split(';').next())
            .find(|pair| pair.split_once('=').is_some_and(|(key, _)| key == name))
    }

    /// Whether this answer leaves a one-time notice of `message`.
    fn flashed(&self, message: &str) -> bool {
        use topcoat::cookie::Cookie;
        self.cookie("telmoni_flash")
            .and_then(|wire| Cookie::parse_encoded(wire).ok())
            .is_some_and(|cookie| cookie.value() == message)
    }
}

/// The text between the first `start` and the next `end`.
fn between<'a>(body: &'a str, start: &str, end: &str) -> &'a str {
    let (_, after) = body
        .split_once(start)
        .unwrap_or_else(|| panic!("no {start:?} in the page"));
    after
        .split_once(end)
        .unwrap_or_else(|| panic!("no {end:?} after {start:?}"))
        .0
}

/// The text of the element whose start tag holds `attribute`.
fn element_text<'a>(body: &'a str, attribute: &str) -> &'a str {
    between(body, attribute, "</")
        .split_once('>')
        .unwrap_or_else(|| panic!("no end to the tag holding {attribute:?}"))
        .1
}

/// The whole start tag holding `attribute`: a spread's attributes may render
/// before it.
fn start_tag<'a>(body: &'a str, attribute: &str) -> &'a str {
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
fn assets() -> AssetBundle {
    static ASSETS: OnceLock<AssetBundle> = OnceLock::new();
    ASSETS
        .get_or_init(|| {
            let tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
            let dir = tmp.join(format!("web-test-assets-{}", std::process::id()));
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

fn app(pool: PgPool) -> App {
    App::new(auth(&pool), pool)
}

fn app_billing(pool: PgPool, billing: Arc<FakeBilling>) -> App {
    let auth = auth(&pool).with_billing(billing);
    App::new(auth, pool)
}

/// The app with `sign_in` as its provider.
fn app_signing_in(pool: PgPool, sign_in: Arc<dyn SignIn>) -> App {
    App::new(
        Auth::new(pool.clone(), Some(sign_in), Arc::new(NoLimits)),
        pool,
    )
}

// Seam doubles, in neutral words.

/// A model that answers with markup, or never answers at all.
struct DocumentationModel {
    answers: bool,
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
    async fn answer(
        &self,
        _: &str,
        _: &[telmoni_agent::model::Message],
        progress: tokio::sync::watch::Sender<String>,
    ) -> Result<telmoni_agent::model::Answer, telmoni_types::Error> {
        if !self.answers {
            std::future::pending::<()>().await;
        }
        progress.send_replace("Answer <script>window.injected = true</script> [1]".into());
        Ok(telmoni_agent::model::Answer {
            text: "Answer <script>window.injected = true</script> [1]".into(),
            limited: false,
        })
    }
}

struct RestrictedWorkspaces;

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

/// Refuses one machine's sync, and keeps what each sync asked: whose, where,
/// and which machine, with how many the person had registered and whether it
/// was their oldest.
#[derive(Default)]
struct MachinePolicy {
    refused: Mutex<Option<MachineId>>,
    asked: Mutex<Vec<(PersonId, WorkspaceId, SyncingMachine)>>,
}

/// What [`MachinePolicy`] says to the machine it refuses.
const MACHINE_REFUSED: &str = "This machine may not sync on this plan.";

#[async_trait::async_trait]
impl Entitlements for MachinePolicy {
    async fn sync_restriction(
        &self,
        _: &mut sqlx::PgConnection,
        person: PersonId,
        workspace: WorkspaceId,
        machine: SyncingMachine,
    ) -> Result<Option<String>, telmoni_types::Error> {
        self.asked
            .lock()
            .unwrap()
            .push((person, workspace, machine));
        let refused = *self.refused.lock().unwrap() == Some(machine.id);
        Ok(refused.then(|| MACHINE_REFUSED.to_owned()))
    }
}

/// Answers each send with the next outcome, and keeps where each was sent.
struct Recording {
    sent_to: Mutex<Vec<String>>,
    texts: Mutex<Vec<String>>,
    outcomes: Mutex<Vec<Result<(), MailError>>>,
}

#[async_trait::async_trait]
impl MailSender for Recording {
    async fn send(&self, mail: &telmoni_mail::Mail) -> Result<(), MailError> {
        self.sent_to.lock().unwrap().push(mail.to.clone());
        self.texts.lock().unwrap().push(mail.text.clone());
        self.outcomes.lock().unwrap().remove(0)
    }
}

/// A provider that only says which screen it was asked for.
struct Screens;

#[async_trait::async_trait]
impl SignIn for Screens {
    fn authorize_url(
        &self,
        attempt: &Attempt,
        screen: Screen,
        email: Option<&str>,
    ) -> Result<String, telmoni_types::Error> {
        let mut url = format!(
            "https://provider.test/authorize?state={}&screen={screen:?}",
            attempt.state
        );
        if let Some(email) = email {
            let _ = write!(url, "&email={email}");
        }
        Ok(url)
    }

    async fn finish(
        &self,
        _code: String,
        _attempt: &Attempt,
    ) -> Result<Identity, telmoni_types::Error> {
        Err(telmoni_types::Error::Internal)
    }
}

/// A provider whose every code signs up the same new person.
struct SigningUp;

#[async_trait::async_trait]
impl SignIn for SigningUp {
    fn authorize_url(
        &self,
        attempt: &Attempt,
        screen: Screen,
        email: Option<&str>,
    ) -> Result<String, telmoni_types::Error> {
        Screens.authorize_url(attempt, screen, email)
    }

    async fn finish(&self, _: String, _: &Attempt) -> Result<Identity, telmoni_types::Error> {
        Ok(Identity {
            issuer: "provider.test".into(),
            subject: "new-person".into(),
            email: Some(Email::Verified("Alex+signup@example.com".into())),
            name: Some("Provider display name".into()),
            provider_session: Some("provider-session".into()),
        })
    }

    fn logout_url(&self, _: &str, _: &str) -> Option<String> {
        Some("https://provider.test/logout".into())
    }
}

/// A billing double: two plans, made-up addresses to send the browser to, and
/// a record of what it was told.
#[derive(Default)]
struct FakeBilling {
    deleting: Mutex<Vec<PersonId>>,
    /// Whose plan, then whose payments, it was last asked for.
    asked: Mutex<Vec<PersonId>>,
}

#[async_trait::async_trait]
impl Billing for FakeBilling {
    fn public_plans(&self) -> Vec<Plan> {
        [("a", "Plan A"), ("b", "Plan B")]
            .into_iter()
            .map(|(key, name)| Plan {
                key: key.into(),
                name: name.into(),
                price: format!("{name} price"),
                current: false,
            })
            .collect()
    }

    async fn status(&self, person: PersonId) -> Result<BillingStatus, telmoni_types::Error> {
        self.asked.lock().unwrap().push(person);
        let mut plans = self.public_plans();
        plans.first_mut().unwrap().current = true;
        Ok(BillingStatus {
            plans,
            note: Some("A note.".into()),
            manageable: true,
        })
    }

    async fn change_plan(
        &self,
        payer: &telmoni_types::dto::Me,
        plan: &str,
        back: &str,
    ) -> Result<String, telmoni_types::Error> {
        if plan != "b" {
            return Err(telmoni_types::Error::Invalid("No such plan.".into()));
        }
        Ok(format!(
            "https://elsewhere.test/{plan}?for={}&back={back}",
            payer.label
        ))
    }

    async fn manage(&self, person: PersonId, _back: &str) -> Result<String, telmoni_types::Error> {
        self.asked.lock().unwrap().push(person);
        Ok("https://elsewhere.test/manage".into())
    }

    async fn person_deleting(&self, person: PersonId) -> Result<(), telmoni_types::Error> {
        self.deleting.lock().unwrap().push(person);
        Ok(())
    }

    async fn notify(
        &self,
        headers: &[(String, String)],
        body: &str,
    ) -> Result<(), telmoni_types::Error> {
        let signed = headers
            .iter()
            .any(|(name, value)| name == "x-signature" && value == "good");
        if !signed {
            return Err(telmoni_types::Error::Unauthenticated);
        }
        assert_eq!(body, "{\"notice\":1}");
        Ok(())
    }
}

// The tests.

const QUESTIONS_PER_HOUR: u16 = 60;

/// The assistant's router, an owner and an admin of Assistant lab, which
/// the window's forms post to, and its id.
async fn assistant(
    pool: PgPool,
    answers: bool,
) -> (App, String, String, telmoni_agent::Agent, WorkspaceId) {
    let auth = auth(&pool);
    let model = Arc::new(DocumentationModel { answers });
    let agent = telmoni_agent::Agent::with_model(auth.clone(), model, QUESTIONS_PER_HOUR);
    let app = App::with(
        auth,
        pool,
        Extras {
            agent: Some(agent.clone()),
            ..Extras::default()
        },
    );
    let owner = app.person("assistant-owner").await;
    let other = app.person("assistant-other").await;
    let workspace = app
        .auth
        .create_workspace(owner, "Assistant lab")
        .await
        .unwrap();
    app.join(workspace.id, other, Role::Admin).await;
    let (owner, other) = (app.session(owner).await, app.session(other).await);
    (app, owner, other, agent, workspace.id)
}

fn question_form(lab: WorkspaceId, question: &str) -> String {
    let id = telmoni_types::RequestId::generate();
    format!(
        "intent=ask&request={id}&question={}&return_to={}",
        query_value(question),
        query_value(&ws(lab, "/members"))
    )
}

/// Asks from `lab`'s Members page; where the answer is shown.
async fn ask(app: &App, cookie: &str, lab: WorkspaceId) -> String {
    let form = question_form(lab, "Who sees members?");
    let sent = app.post(&ws(lab, ""), Some(cookie), &form).await;
    assert_eq!(sent.status, StatusCode::SEE_OTHER, "{}", sent.body);
    sent.location().unwrap().to_owned()
}

/// The assistant's page states this installation's limits.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_assistant_docs_state_the_installations_limits(pool: PgPool) {
    let (app, ..) = assistant(pool, true).await;
    let docs = app.get("/docs/assistant", None).await;
    assert_eq!(docs.status, StatusCode::OK);
    assert!(docs.body.contains(&format!(
        "This installation allows {QUESTIONS_PER_HOUR} questions per person in a rolling hour"
    )));
    assert!(
        docs.body
            .contains("There is no installation-wide daily question cap.")
    );
}

/// The window has no address of its own, opens on any page, and caps a question as the server does.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_assistant_window_opens_over_any_page(pool: PgPool) {
    let (app, cookie, .., lab) = assistant(pool, true).await;
    for method in ["GET", "POST"] {
        let gone = app
            .send(
                method,
                &ws(lab, "/assistant"),
                &[("cookie", &cookie), ("origin", BASE)],
                Some((FORM, "")),
            )
            .await;
        assert_eq!(gone.status, StatusCode::NOT_FOUND, "{method}");
    }
    let closed = app.get(&ws(lab, ""), Some(&cookie)).await;
    assert_eq!(closed.status, StatusCode::OK);
    assert!(!closed.body.contains("Ask the assistant"));
    let initial = app.get(&ws(lab, "?assistant=new"), Some(&cookie)).await;
    assert_eq!(initial.status, StatusCode::OK);
    assert!(initial.body.contains("Ask the assistant"));
    let utf16_limit = "😀"
        .repeat(telmoni_agent::QUESTION_MAX_CHARS)
        .encode_utf16()
        .count();
    assert!(
        initial
            .body
            .contains(&format!("maxlength=\"{utf16_limit}\""))
    );
}

/// The assistant and the page behind it must not display each other's errors.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_refusal_stays_with_the_form_that_sent_it(pool: PgPool) {
    fn window(reply: &Reply) -> &str {
        between(&reply.body, r#"id="assistant-window""#, "</section>")
    }
    let (app, cookie, .., lab) = assistant(pool, true).await;
    let question = "x".repeat(telmoni_agent::QUESTION_MAX_CHARS + 1);
    let ask = app
        .post(&ws(lab, ""), Some(&cookie), &question_form(lab, &question))
        .await;
    assert_eq!(ask.status, StatusCode::OK);
    assert!(window(&ask).contains("Ask the assistant"));
    assert!(window(&ask).contains(&format!(">{question}</textarea>")));
    let reason = "Write a question between";
    assert!(window(&ask).contains(reason));
    assert_eq!(ask.body.matches(reason).count(), 1);

    let invite = app
        .post(
            &ws(lab, "/members?create=invite&assistant=new"),
            Some(&cookie),
            &format!(
                "intent=invite&request={}&email=++bad++&role=member",
                telmoni_types::RequestId::generate()
            ),
        )
        .await;
    assert_eq!(invite.status, StatusCode::OK);
    assert!(window(&invite).contains("Ask the assistant"));
    assert!(invite.body.contains(r#"value="bad""#));
    let reason = "That is not an email address.";
    assert!(!window(&invite).contains(reason));
    assert_eq!(invite.body.matches(reason).count(), 1);
}

/// A question from elsewhere is refused; one from here is answered, escaped, and replayed once.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_question_is_answered_escaped_and_asked_once(pool: PgPool) {
    let (app, cookie, .., lab) = assistant(pool, true).await;
    let form = question_form(lab, "Who sees members?");
    let refused = app
        .post_from(
            "https://elsewhere.invalid",
            &ws(lab, ""),
            Some(&cookie),
            &form,
        )
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    let sent = app.post(&ws(lab, ""), Some(&cookie), &form).await;
    assert_eq!(sent.status, StatusCode::SEE_OTHER);
    let target = sent.location().unwrap().to_owned();
    assert!(
        target.starts_with(&ws(lab, "/members?assistant=")),
        "{target}"
    );
    let completed = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let page = app.get(&target, Some(&cookie)).await;
            if page.body.contains("data-assistant-state=\"complete\"") {
                break page;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert!(completed.body.contains("&lt;script&gt;"));
    assert!(!completed.body.contains("<script>window.injected"));
    assert!(completed.body.contains("aria-label=\"Sources\""));
    let again = app.post(&ws(lab, ""), Some(&cookie), &form).await;
    assert_eq!(again.location(), Some(target.as_str()));
}

/// A conversation is its asker's: another member of the workspace neither sees nor deletes it.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_conversation_is_its_askers_alone(pool: PgPool) {
    let (app, cookie, other, _, lab) = assistant(pool, true).await;
    let target = ask(&app, &cookie, lab).await;
    assert!(
        target.starts_with(&ws(lab, "/members?assistant=")),
        "{target}"
    );
    let theirs = app.get(&target, Some(&other)).await;
    let mine = app.get(&target, Some(&cookie)).await;
    assert_eq!(mine.status, StatusCode::OK);
    assert!(mine.body.contains("Who sees members?"));
    assert_eq!(theirs.status, StatusCode::OK);
    assert!(!theirs.body.contains("Who sees members?"));
    let conversation = target.split_once("assistant=").unwrap().1;
    let refused = app
        .post(
            &ws(lab, ""),
            Some(&other),
            &format!("intent=delete&conversation={conversation}"),
        )
        .await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);
    let deleted = app
        .post(
            &ws(lab, ""),
            Some(&cookie),
            &format!(
                "intent=delete&conversation={conversation}&return_to={}",
                query_value(&ws(lab, "/members"))
            ),
        )
        .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    assert_eq!(
        deleted.location(),
        Some(ws(lab, "/members?assistant=history").as_str())
    );
    let gone = app.get(&target, Some(&cookie)).await;
    assert_eq!(gone.status, StatusCode::OK);
    assert!(!gone.body.contains("Who sees members?"));
}

/// A running answer stops when its asker says so, and shows as stopped.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_running_answer_is_stopped(pool: PgPool) {
    let (app, cookie, _, agent, lab) = assistant(pool, false).await;
    let target = ask(&app, &cookie, lab).await;
    let conversation = target.split_once("assistant=").unwrap().1;
    let stopped = app
        .post(
            &ws(lab, ""),
            Some(&cookie),
            &format!(
                "intent=stop&conversation={conversation}&return_to={}",
                query_value(&ws(lab, "/members"))
            ),
        )
        .await;
    assert_eq!(stopped.status, StatusCode::SEE_OTHER);
    assert_eq!(stopped.location(), Some(target.as_str()));
    let page = app.get(&target, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("data-assistant-state=\"stopped\""),
        "{}",
        page.body
    );
    agent.shutdown().await;
}

/// `value` as a query string's value: everything but the unreserved
/// characters percent-encoded.
fn query_value(value: &str) -> String {
    value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// A refusal as the CLI's lane words it.
fn refusal(message: &str) -> String {
    format!("{{\"error\":\"{message}\"}}")
}

// The CLI's sign-in: its lane, `/cli/v1`, and the device page.

/// What the CLI's requests say they are, and what the pages call it.
const CLI_AGENT: &str = "telmoni-cli/0.3.0 (linux; x86_64)";
const CLI_NAME: &str = "Telmoni CLI 0.3.0 on linux (x86_64)";
/// The device page's refusal of a code no sign-in waits on.
const NO_SIGN_IN: &str = "No sign-in is waiting for that code. Check it against your terminal.";

/// A CLI's sign-in begun on its lane: the answer, its device code, and its
/// user code as the CLI shows it.
async fn start_cli_sign_in(app: &App) -> (Reply, String, String) {
    let reply = app
        .send("POST", "/cli/v1/device", &[("user-agent", CLI_AGENT)], None)
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let device_code = between(&reply.body, "\"device_code\":\"", "\"").to_owned();
    let user_code = between(&reply.body, "\"user_code\":\"", "\"").to_owned();
    (reply, device_code, user_code)
}

/// `POST /cli/v1/token` with `body`, as the CLI polls.
async fn poll_raw(app: &App, body: &str) -> Reply {
    let json = Some(("application/json", body));
    app.send("POST", "/cli/v1/token", &[], json).await
}

/// The CLI's poll for `device_code`, its last poll put an hour back: no test
/// waits out an interval.
async fn poll(app: &App, device_code: &str) -> Reply {
    sqlx::query("UPDATE device_authorizations SET polled_at = polled_at - interval '1 hour'")
        .execute(&app.pool)
        .await
        .unwrap();
    poll_raw(app, &format!("{{\"device_code\":\"{device_code}\"}}")).await
}

/// The device page's Continue, as `cookie`'s browser sends it: looks `typed` up.
async fn look(app: &App, cookie: &str, typed: &str) -> Reply {
    let form = format!("intent=look&code={}", query_value(typed));
    app.post("/device", Some(cookie), &form).await
}

/// The device page's Approve, as `cookie`'s browser sends it, for `typed`.
async fn approve(app: &App, cookie: &str, typed: &str) -> Reply {
    let form = format!("intent=approve&code={}", query_value(typed));
    app.post("/device", Some(cookie), &form).await
}

/// `GET /cli/v1/me` with `authorization` as its one header of that name.
async fn cli_me(app: &App, authorization: &str) -> Reply {
    app.send(
        "GET",
        "/cli/v1/me",
        &[("authorization", authorization)],
        None,
    )
    .await
}

/// A live browser session of `person`'s, by its token's hash: what approves a code.
async fn browser_of(app: &App, person: PersonId) -> TokenHash {
    let hash = TokenHash::from(*Token::random().hash());
    app.live_session(person, hash, None).await;
    hash
}

/// A CLI signed in as `person` through the service: its token.
async fn signed_in_cli(app: &App, person: PersonId) -> String {
    signed_in_cli_as(app, person, Some(CLI_AGENT)).await
}

/// The same, by a client saying it is `agent`.
async fn signed_in_cli_as(app: &App, person: PersonId, agent: Option<&str>) -> String {
    use telmoni_auth::service::DevicePoll;
    let started = app.auth.start_device_sign_in(agent).await.unwrap();
    let browser = browser_of(app, person).await;
    app.auth
        .answer_device_request(person, browser, &started.user_code, true, None)
        .await
        .unwrap();
    let token = match app
        .auth
        .poll_device_sign_in(&started.device_code, None)
        .await
    {
        Ok(DevicePoll::SignedIn(session, _)) => session.secret().to_owned(),
        _ => panic!("the approved sign-in was not handed over"),
    };
    // Only the CLI's session is left behind.
    sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
        .bind(browser.as_bytes())
        .execute(&app.pool)
        .await
        .unwrap();
    token
}

/// Whether every answer on the CLI's lane is kept from caches, sniffing and indexes.
fn cli_headers(reply: &Reply) -> bool {
    reply.cache_control() == Some(NO_STORE)
        && reply.header("x-content-type-options") == Some("nosniff")
        && reply.header("x-robots-tag") == Some("noindex, nofollow")
        && reply.cookies().next().is_none()
}

/// The built client signs in as the browser's person and lists its workspaces across processes.
#[sqlx::test(migrations = "../auth/migrations")]
#[ignore = "requires TELMONI_CLI_BIN pointing to the built CLI"]
async fn built_cli_signs_in_and_lists_its_workspaces(pool: PgPool) {
    use std::{path::PathBuf, process::Stdio};
    use tokio::io::{AsyncBufReadExt as _, BufReader};

    struct Home(PathBuf);
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let binary = PathBuf::from(std::env::var_os("TELMONI_CLI_BIN").expect("set TELMONI_CLI_BIN"));
    assert!(binary.is_absolute(), "TELMONI_CLI_BIN must be absolute");
    let path = std::env::temp_dir().join(format!("telmoni-cli-{}", Uuid::now_v7()));
    let mut directory = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut directory, 0o700);
    directory.create(&path).unwrap();
    let home = Home(path);
    let command = |args: &[&str]| {
        let mut cmd = tokio::process::Command::new(&binary);
        cmd.args(args)
            .env_clear()
            .env("HOME", &home.0)
            .env("TELMONI_CONFIG_DIR", home.0.join("config"))
            .current_dir(&home.0)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let app = App::at(auth(&pool), pool, Extras::default(), &endpoint);
    let world = app.peopled("Lab").await;
    let server = topcoat::router::internal_serve(
        listener,
        app.router.clone().into(),
        std::future::pending(),
    );
    let exercise = async {
        let mut login = command(&["login", "--endpoint", &endpoint])
            .spawn()
            .unwrap();
        let mut stderr = BufReader::new(login.stderr.take().unwrap()).lines();
        let prefix = format!("To sign in, open {endpoint}/device and enter the code ");
        let line = loop {
            let line = stderr
                .next_line()
                .await
                .unwrap()
                .expect("the CLI sign-in prompt");
            if line.starts_with("To sign in, open ") {
                break line;
            }
        };
        let code = line
            .strip_prefix(&prefix)
            .and_then(|s| s.strip_suffix('.'))
            .expect("the CLI displayed the plain device address and a separate code");
        let review = look(&app, &world.member_cookie, code).await;
        assert_eq!(review.status, StatusCode::OK);
        assert!(element_text(&review.body, "data-user-code") == code);
        let approved = approve(&app, &world.member_cookie, code).await;
        assert_eq!(approved.status, StatusCode::OK);
        assert!(approved.body.contains("Approved: the CLI signs in as"));
        assert!(login.wait_with_output().await.unwrap().status.success());

        let who = command(&["whoami"]).output().await.unwrap();
        assert!(who.status.success());
        assert!(
            std::str::from_utf8(&who.stdout)
                .unwrap()
                .lines()
                .any(|line| line == "Signed in as lab-member (lab-member@example.com)")
        );

        let id = world.workspace_id.to_string();
        for mark in [" ", "*"] {
            if mark == "*" {
                let selected = command(&["config", "set", "workspace", &id])
                    .output()
                    .await
                    .unwrap();
                assert!(selected.status.success());
            }
            let listed = command(&["workspaces"]).output().await.unwrap();
            assert!(listed.status.success(), "listing the workspaces failed");
            let lab = format!("{mark} {id}  Lab");
            assert!(
                std::str::from_utf8(&listed.stdout)
                    .unwrap()
                    .lines()
                    .any(|line| line == lab),
                "the member's workspace has the expected selection mark"
            );
        }

        let logout = command(&["logout"]).output().await.unwrap();
        assert!(logout.status.success());
        assert!(logout.stdout == b"Signed out\n");
        let signed_out = command(&["whoami"]).output().await.unwrap();
        assert_eq!(signed_out.status.code(), Some(4));
        assert!(signed_out.stdout.is_empty());
        let still_signed_in: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM sessions WHERE person_id = $1 AND kind = 'cli')",
        )
        .bind(world.member.0)
        .fetch_one(&app.pool)
        .await
        .unwrap();
        assert!(!still_signed_in, "logout must also end the server session");
    };
    tokio::select! {
        _ = server => panic!("the loopback server stopped during the CLI flow"),
        result = tokio::time::timeout(Duration::from_secs(45), exercise) => {
            result.expect("the CLI flow timed out");
        }
    }
}

/// A code approved on the device page signs the CLI in once, as its approver, for 90 days, until it signs out; no code or token is ever logged.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_cli_signs_in_once_with_a_code_approved_on_the_device_page(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    let cookie = app.session(ada).await;
    let log = Capture::start();
    let (started, device_code, user_code) = start_cli_sign_in(&app).await;
    assert_eq!(
        started.body,
        format!(
            "{{\"device_code\":\"{device_code}\",\"user_code\":\"{user_code}\",\"verification_uri\":\"{BASE}/device\",\"verification_uri_complete\":\"{BASE}/device?code={user_code}\",\"expires_in\":600,\"interval\":5}}"
        )
    );
    assert!(cli_headers(&started));
    let url_safe = |text: &str| {
        text.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    assert!(device_code.len() == 43 && url_safe(&device_code));
    let letters =
        |half: &str| half.len() == 4 && half.bytes().all(|b| b"BCDFGHJKLMNPQRSTVWXZ".contains(&b));
    assert!(
        user_code
            .split_once('-')
            .is_some_and(|(first, last)| letters(first) && letters(last)),
        "{user_code}"
    );
    let stored: (Option<String>, f64) = sqlx::query_as(
        "SELECT user_agent, extract(epoch FROM expires_at - created_at)::float8 FROM device_authorizations",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(stored, (Some(CLI_AGENT.into()), 600.0));

    let pending = poll(&app, &device_code).await;
    assert_eq!(pending.status, StatusCode::BAD_REQUEST);
    assert_eq!(pending.body, refusal("authorization_pending"));
    assert!(cli_headers(&pending));

    // As a person might type it: in small letters, a space for its hyphen.
    let typed = user_code.to_lowercase().replace('-', " ");
    let linked = app
        .get(
            &format!("/device?code={}", query_value(&typed)),
            Some(&cookie),
        )
        .await;
    assert_eq!(linked.status, StatusCode::OK);
    assert!(
        linked.body.contains(&format!("value=\"{user_code}\"")),
        "filled in"
    );
    assert!(!linked.body.contains("value=\"approve\""), "not looked up");
    let page = look(&app, &cookie, &typed).await;
    assert_eq!(page.status, StatusCode::OK, "shown in place");
    assert_eq!(element_text(&page.body, "data-user-code"), user_code);
    for shown in [
        CLI_NAME,
        "less than a minute ago",
        "Only approve a code your own terminal shows you.",
        "value=\"approve\"",
        "value=\"deny\"",
    ] {
        assert!(page.body.contains(shown), "{shown}");
    }
    assert!(!page.body.contains(CLI_AGENT), "named, never echoed");
    let approved = approve(&app, &cookie, &user_code).await;
    assert_eq!(approved.status, StatusCode::OK, "said in place");
    assert!(
        approved.body.contains(
            "Approved: the CLI signs in as <bdi>ada@example.com</bdi> within two minutes. You can close this tab."
        )
    );

    let signed_in = poll(&app, &device_code).await;
    assert_eq!(signed_in.status, StatusCode::OK);
    assert!(cli_headers(&signed_in));
    let token = between(&signed_in.body, "\"access_token\":\"", "\"").to_owned();
    assert_eq!(
        signed_in.body,
        format!(
            "{{\"access_token\":\"{token}\",\"token_type\":\"Bearer\",\"expires_in\":7776000}}"
        )
    );
    assert!(
        token
            .strip_prefix("tmc_")
            .is_some_and(|secret| secret.len() == 43 && url_safe(secret))
    );
    assert_eq!(
        poll(&app, &device_code).await.body,
        refusal("invalid_grant"),
        "handed over once"
    );
    let session: (String, Option<String>, Option<String>, f64) = sqlx::query_as(
        "SELECT kind, user_agent, provider_session,
                extract(epoch FROM expires_at - created_at)::float8 / 86400
         FROM sessions WHERE person_id = $1 AND kind = 'cli'",
    )
    .bind(ada.0)
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(session, ("cli".into(), Some(CLI_AGENT.into()), None, 90.0));

    let bearer = format!("Bearer {token}");
    let me = cli_me(&app, &bearer).await;
    assert_eq!(me.status, StatusCode::OK);
    assert!(cli_headers(&me));
    let (person, left) = me.body.split_once(",\"expires_in\":").unwrap();
    assert_eq!(
        person,
        format!(
            "{{\"id\":\"{ada}\",\"email\":\"ada@example.com\",\"name\":\"ada\",\"display_name\":null"
        )
    );
    let left: i64 = left.trim_end_matches('}').parse().unwrap();
    assert!((7_775_000..=7_776_000).contains(&left), "{left}");

    let out = app
        .send(
            "POST",
            "/cli/v1/logout",
            &[("authorization", &bearer)],
            None,
        )
        .await;
    assert_eq!(
        (out.status, out.body.as_str()),
        (StatusCode::NO_CONTENT, "")
    );
    assert!(cli_headers(&out));
    let refused = cli_me(&app, &bearer).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    assert_eq!(refused.body, refusal("A valid CLI session is required."));
    assert_eq!(refused.header("www-authenticate"), Some("Bearer"));
    assert!(cli_headers(&refused));
    assert_eq!(
        app.send(
            "POST",
            "/cli/v1/logout",
            &[("authorization", &bearer)],
            None
        )
        .await
        .status,
        StatusCode::NO_CONTENT,
        "nothing said of a session that is gone"
    );

    let text = log.text();
    for event in [
        "auth.cli_sign_in.approved",
        "auth.cli_sign_in.completed",
        "auth.cli_signed_out",
    ] {
        assert!(
            text.lines()
                .any(|line| line.contains(&format!("event=\"{event}\""))
                    && line.contains(&format!("person_id={ada}"))),
            "{event} is logged by who: {text}"
        );
    }
    for private in [
        device_code.as_str(),
        &user_code,
        &user_code.replace('-', ""),
        &typed,
        &token,
        &token[4..],
        "ada@example.com",
    ] {
        assert!(!text.contains(private), "{private} was logged");
    }
}

/// Each poll sooner than its interval since the last is slowed down, and adds five seconds to that interval.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_cli_polling_too_soon_is_slowed_down_five_seconds_at_a_time(pool: PgPool) {
    let app = app(pool);
    let (_, device_code, _) = start_cli_sign_in(&app).await;
    let body = format!("{{\"device_code\":\"{device_code}\"}}");
    let interval = async || -> i32 {
        sqlx::query_scalar("SELECT poll_interval FROM device_authorizations")
            .fetch_one(&app.pool)
            .await
            .unwrap()
    };
    let polled_ago = async |seconds: f64| {
        sqlx::query(
            "UPDATE device_authorizations SET polled_at = now() - make_interval(secs => $1)",
        )
        .bind(seconds)
        .execute(&app.pool)
        .await
        .unwrap();
    };
    assert_eq!(
        poll_raw(&app, &body).await.body,
        refusal("authorization_pending"),
        "the first poll waits for nothing"
    );
    for grown in [10, 15] {
        let slowed = poll_raw(&app, &body).await;
        assert_eq!(slowed.status, StatusCode::BAD_REQUEST);
        assert_eq!(slowed.body, refusal("slow_down"));
        assert_eq!(interval().await, grown);
    }
    polled_ago(14.0).await;
    assert_eq!(poll_raw(&app, &body).await.body, refusal("slow_down"));
    assert_eq!(interval().await, 20);
    polled_ago(21.0).await;
    assert_eq!(
        poll_raw(&app, &body).await.body,
        refusal("authorization_pending")
    );
    assert_eq!(interval().await, 20);
    // A minute at most: an approval lapses in two.
    sqlx::query("UPDATE device_authorizations SET poll_interval = 58")
        .execute(&app.pool)
        .await
        .unwrap();
    for _ in 0..2 {
        assert_eq!(poll_raw(&app, &body).await.body, refusal("slow_down"));
        assert_eq!(interval().await, 60);
    }
}

/// A poll too soon is slowed down even once the code is answered, and the answer follows the wait.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_poll_too_soon_after_an_answer_waits_for_it(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    for (approve, answer) in [(true, None), (false, Some("access_denied"))] {
        let (_, device_code, user_code) = start_cli_sign_in(&app).await;
        let body = format!("{{\"device_code\":\"{device_code}\"}}");
        assert_eq!(
            poll_raw(&app, &body).await.body,
            refusal("authorization_pending")
        );
        let browser = browser_of(&app, ada).await;
        app.auth
            .answer_device_request(ada, browser, &user_code, approve, None)
            .await
            .unwrap();
        assert_eq!(poll_raw(&app, &body).await.body, refusal("slow_down"));
        let waited = poll(&app, &device_code).await;
        match answer {
            None => assert!(waited.body.contains("\"access_token\":\"tmc_")),
            Some(code) => assert_eq!(waited.body, refusal(code)),
        }
    }
}

/// Approving or cancelling a code that is no code at all costs no miss.
#[sqlx::test(migrations = "../auth/migrations")]
async fn answering_a_malformed_code_costs_no_miss(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    let cookie = app.session(ada).await;
    for intent in ["approve", "deny"] {
        for code in ["hello", "", "BCDF-GHJ"] {
            let reply = app
                .post(
                    "/device",
                    Some(&cookie),
                    &format!("intent={intent}&code={code}"),
                )
                .await;
            assert!(reply.body.contains(NO_SIGN_IN), "{intent} {code:?}");
        }
    }
    let misses: i64 = sqlx::query_scalar("SELECT count(*) FROM device_code_misses")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(misses, 0);
}

/// A code approved by an account deleted before the CLI takes it up signs nobody in.
#[sqlx::test(migrations = "../auth/migrations")]
async fn an_approval_goes_with_its_approvers_account(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    let (_, device_code, user_code) = start_cli_sign_in(&app).await;
    let browser = browser_of(&app, ada).await;
    app.auth
        .answer_device_request(ada, browser, &user_code, true, None)
        .await
        .unwrap();
    app.auth
        .delete_account(
            ada,
            "",
            "delete",
            &telmoni_auth::test_support::deletion_phrases(&app.auth, ada).await,
        )
        .await
        .unwrap();
    assert_eq!(
        poll(&app, &device_code).await.body,
        refusal("invalid_grant")
    );
}

/// The CLI no longer lists a workspace its person was removed from.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_cli_lists_no_workspace_its_person_was_removed_from(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Acme").await;
    let token = signed_in_cli(&app, world.member).await;
    let listed = async || {
        cli_json(&app, "GET", "/cli/v1/workspaces", &token, None)
            .await
            .body
    };
    assert_eq!(
        listed().await,
        format!(
            "{{\"workspaces\":[{{\"id\":\"{}\",\"name\":\"Acme\",\"default\":false}}]}}",
            world.workspace_id
        )
    );
    app.auth
        .remove_member(world.owner, world.workspace_id, world.member)
        .await
        .unwrap();
    assert_eq!(listed().await, "{\"workspaces\":[]}");
}

/// A session's location is a trusted proxy's place headers, cleaned, taken at sign-in or the CLI's redeeming poll; with no proxy trusted, a sent one is ignored.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_sessions_location_comes_only_from_a_trusted_proxy(pool: PgPool) {
    let place = [
        ("x-forwarded-for", "203.0.113.9"),
        ("x-city", "  Lis\u{202e}bon\t"),
        ("x-country", "PT"),
    ];
    let polled = [("x-city", "Porto"), ("x-country", "PT")];
    for (hops, signed_in_at, polled_at) in
        [(0, None, None), (1, Some("Lisbon, PT"), Some("Porto, PT"))]
    {
        sqlx::query("TRUNCATE persons CASCADE")
            .execute(&pool)
            .await
            .unwrap();
        let app = App::with(
            Auth::new(pool.clone(), Some(Arc::new(SigningUp)), Arc::new(NoLimits)),
            pool.clone(),
            Extras {
                proxies: telmoni_web::Proxies {
                    hops,
                    location_headers: vec![
                        http::HeaderName::from_static("x-city"),
                        http::HeaderName::from_static("x-country"),
                    ],
                },
                ..Extras::default()
            },
        );
        let state = app
            .auth
            .begin_login(Screen::SignUp, None)
            .await
            .unwrap()
            .state;
        let cookie = format!("telmoni_login={state}");
        let mut headers = vec![("cookie", cookie.as_str())];
        headers.extend(place);
        let path = format!("/auth/callback?code=success&state={state}");
        let signed_in = app.send("GET", &path, &headers, None).await;
        assert_eq!(signed_in.status, StatusCode::SEE_OTHER, "{hops}");

        let (_, device_code, user_code) = start_cli_sign_in(&app).await;
        let person: Uuid = sqlx::query_scalar("SELECT id FROM persons")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        let browser: Vec<u8> = sqlx::query_scalar("SELECT token_hash FROM sessions")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        app.auth
            .answer_device_request(
                PersonId(person),
                TokenHash::from(<[u8; 32]>::try_from(browser).unwrap()),
                &user_code,
                true,
                None,
            )
            .await
            .unwrap();
        sqlx::query("UPDATE device_authorizations SET polled_at = polled_at - interval '1 hour'")
            .execute(&app.pool)
            .await
            .unwrap();
        let body = format!("{{\"device_code\":\"{device_code}\"}}");
        let redeemed = app
            .send(
                "POST",
                "/cli/v1/token",
                &polled,
                Some(("application/json", &body)),
            )
            .await;
        assert_eq!(redeemed.status, StatusCode::OK, "{}", redeemed.body);
        let located: Vec<(String, Option<String>)> =
            sqlx::query_as("SELECT kind, location FROM sessions ORDER BY kind")
                .fetch_all(&app.pool)
                .await
                .unwrap();
        let at = |place: Option<&str>| place.map(str::to_owned);
        assert_eq!(
            located,
            [
                ("browser".to_owned(), at(signed_in_at)),
                ("cli".to_owned(), at(polled_at))
            ],
            "{hops}"
        );
        let session = signed_in
            .cookie("__Host-telmoni_session")
            .unwrap()
            .to_owned();
        let page = app.get("/settings/privacy", Some(&session)).await;
        assert_eq!(page.body.contains("Porto, PT"), hops == 1, "shown");
    }
}

/// Signing in from the device page comes back to it with its code filled in.
#[sqlx::test(migrations = "../auth/migrations")]
async fn signing_in_comes_back_to_the_device_page_and_its_code(pool: PgPool) {
    let app = app_signing_in(pool, Arc::new(SigningUp));
    let out = app.get("/device?code=BCDF-GHJK", None).await;
    let login = out.location().unwrap().to_owned();
    let (state, cookie) = begun(&app.get(&login, None).await);
    let callback = app
        .get(
            &format!("/auth/callback?code=success&state={state}"),
            Some(&cookie),
        )
        .await;
    assert_eq!(callback.location(), Some("/device?code=BCDF-GHJK"));
    let session = callback
        .cookie("__Host-telmoni_session")
        .unwrap()
        .to_owned();
    let page = app.get("/device?code=BCDF-GHJK", Some(&session)).await;
    assert!(page.body.contains("value=\"BCDF-GHJK\""));
}

/// Ending one browser session, from Privacy or by signing out, refuses the person's approved codes no CLI has taken up.
#[sqlx::test(migrations = "../auth/migrations")]
async fn ending_a_browser_session_refuses_its_persons_approvals(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    let cookie = app.session(ada).await;
    let (_, ended, ended_code) = start_cli_sign_in(&app).await;
    let other = browser_of(&app, ada).await;
    app.auth
        .answer_device_request(ada, other, &ended_code, true, None)
        .await
        .unwrap();
    let reply = app
        .post(
            "/settings/privacy",
            Some(&cookie),
            &format!("intent=end&session={other}"),
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(poll(&app, &ended).await.body, refusal("access_denied"));

    let (_, signed_out, signed_out_code) = start_cli_sign_in(&app).await;
    let leaving = app.session(ada).await;
    let approved = approve(&app, &leaving, &signed_out_code).await;
    assert!(approved.body.contains("Approved: the CLI signs in as"));
    let out = app.post("/auth/logout", Some(&leaving), "").await;
    assert_eq!(out.status, StatusCode::SEE_OTHER);
    assert_eq!(poll(&app, &signed_out).await.body, refusal("access_denied"));
}

/// A code cancelled on the device page denies the CLI once, and signs nobody in.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_cli_sign_in_cancelled_on_the_device_page_is_denied_once(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    let cookie = app.session(ada).await;
    let (_, device_code, user_code) = start_cli_sign_in(&app).await;
    let denied = app
        .post(
            "/device",
            Some(&cookie),
            &format!("intent=deny&code={user_code}"),
        )
        .await;
    assert_eq!(denied.status, StatusCode::OK);
    assert!(
        denied
            .body
            .contains("The CLI was not signed in. You can close this tab.")
    );
    assert_eq!(
        poll(&app, &device_code).await.body,
        refusal("access_denied")
    );
    assert_eq!(
        poll(&app, &device_code).await.body,
        refusal("invalid_grant")
    );
    let again = approve(&app, &cookie, &user_code).await;
    assert!(
        again.body.contains(NO_SIGN_IN),
        "a denied code is answered once"
    );
    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE kind = 'cli'")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(sessions, 0);
}

/// After ten minutes a sign-in has expired: the CLI is told so, the page finds its code no more, and the next sign-in forgets it.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_cli_sign_in_expires_after_ten_minutes(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    let cookie = app.session(ada).await;
    let (_, device_code, user_code) = start_cli_sign_in(&app).await;
    sqlx::query("UPDATE device_authorizations SET expires_at = now() - interval '1 second'")
        .execute(&app.pool)
        .await
        .unwrap();
    assert_eq!(
        poll(&app, &device_code).await.body,
        refusal("expired_token")
    );
    let page = look(&app, &cookie, &user_code).await;
    assert!(page.body.contains(NO_SIGN_IN) && page.body.contains("name=\"code\""));
    assert!(!page.body.contains("value=\"approve\""));
    let approved = approve(&app, &cookie, &user_code).await;
    assert!(approved.body.contains(NO_SIGN_IN));
    assert_eq!(
        poll(&app, &device_code).await.body,
        refusal("expired_token"),
        "never approved"
    );
    let _ = start_cli_sign_in(&app).await;
    assert_eq!(
        poll(&app, &device_code).await.body,
        refusal("invalid_grant")
    );
    let waiting: i64 = sqlx::query_scalar("SELECT count(*) FROM device_authorizations")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(waiting, 1);
}

/// The token lane answers invalid_grant to anything but a device code that waits: none, an unknown one, or a body that is no such object.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_token_lane_refuses_anything_but_a_waiting_device_code(pool: PgPool) {
    let app = app(pool);
    let (_, device_code, _) = start_cli_sign_in(&app).await;
    for body in [
        String::new(),
        "{}".into(),
        "null".into(),
        "[]".into(),
        "\"x\"".into(),
        "{\"device_code\":1}".into(),
        "{\"device_code\":null}".into(),
        format!(
            "{{\"device_code\":\"{}\"}}",
            telmoni_auth_provider::new_token()
        ),
        format!("{{\"device_code\":\"{}\"}}", &device_code[1..]),
        format!("[\"{device_code}\"]"),
        format!("device_code={device_code}"),
    ] {
        let reply = poll_raw(&app, &body).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(reply.body, refusal("invalid_grant"), "{body}");
        assert!(cli_headers(&reply));
    }
    assert_eq!(
        poll(&app, &device_code).await.body,
        refusal("authorization_pending"),
        "none of those touched it"
    );
}

/// A start reads no body and keeps 400 characters of a User-Agent, as a browser session does; starts from one network are bounded as a browser's are, refused in the lane's JSON.
#[sqlx::test(migrations = "../auth/migrations")]
async fn cli_sign_ins_from_one_network_are_bounded(pool: PgPool) {
    let replica = app(pool.clone());
    let app = app(pool);
    let long = format!("telmoni-cli/{}", "9".repeat(500));
    let first = app
        .send(
            "POST",
            "/cli/v1/device",
            &[("user-agent", &long)],
            Some(("application/json", "{\"device_code\":\"x\"}")),
        )
        .await;
    assert_eq!(first.status, StatusCode::OK);
    let kept: String = sqlx::query_scalar("SELECT user_agent FROM device_authorizations")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(kept, long[..400]);
    for _ in 1..60 {
        let _ = start_cli_sign_in(&app).await;
    }
    let limited = replica
        .send("POST", "/cli/v1/device", &[("user-agent", CLI_AGENT)], None)
        .await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        limited.body,
        refusal("Too many sign-ins from this network. Try again in a minute.")
    );
    assert!(
        limited
            .header("retry-after")
            .unwrap()
            .parse::<u8>()
            .unwrap()
            <= 60
    );
    assert!(cli_headers(&limited));
    let waiting: i64 = sqlx::query_scalar("SELECT count(*) FROM device_authorizations")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(waiting, 60);
}

/// The CLI's lane takes one bearer CLI session and nothing else: no browser's cookie or token; and the console takes no CLI's.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_cli_lane_takes_only_a_cli_session_and_nothing_else_takes_one(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Lane lab").await;
    let token = signed_in_cli(&app, world.owner).await;
    let bearer = format!("Bearer {token}");
    let browser_token = world.owner_cookie.split_once('=').unwrap().1.to_owned();
    // A browser's session under the hash a CLI token would have.
    let forged = format!("tmc_{}", telmoni_auth_provider::new_token());
    let forged_hash = telmoni_auth::session::hash(&forged);
    app.live_session(world.owner, TokenHash::from(forged_hash), None)
        .await;
    for (headers, expected) in [
        (vec![("authorization", bearer.clone())], StatusCode::OK),
        (
            vec![("authorization", format!("bearer {token}"))],
            StatusCode::OK,
        ),
        (
            vec![
                ("authorization", bearer.clone()),
                ("authorization", bearer.clone()),
            ],
            StatusCode::UNAUTHORIZED,
        ),
        (
            vec![("authorization", format!("Basic {token}"))],
            StatusCode::UNAUTHORIZED,
        ),
        (
            vec![("authorization", format!("Bearer {token} "))],
            StatusCode::UNAUTHORIZED,
        ),
        (
            vec![("authorization", format!("Bearer {}", &token[4..]))],
            StatusCode::UNAUTHORIZED,
        ),
        (
            vec![("authorization", format!("Bearer {browser_token}"))],
            StatusCode::UNAUTHORIZED,
        ),
        (
            vec![("authorization", format!("Bearer {forged}"))],
            StatusCode::UNAUTHORIZED,
        ),
        (
            vec![("cookie", world.owner_cookie.clone())],
            StatusCode::UNAUTHORIZED,
        ),
        (vec![], StatusCode::UNAUTHORIZED),
    ] {
        let headers: Vec<_> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let reply = app.send("GET", "/cli/v1/me", &headers, None).await;
        assert_eq!(reply.status, expected, "{headers:?}");
        assert!(cli_headers(&reply));
        assert!(!reply.body.contains(&token[4..]));
        if expected == StatusCode::UNAUTHORIZED {
            assert_eq!(reply.header("www-authenticate"), Some("Bearer"));
            assert_eq!(reply.body, refusal("A valid CLI session is required."));
        }
    }

    // Signing out with anything else ends nothing.
    for headers in [
        vec![("authorization", format!("Bearer {forged}"))],
        vec![("cookie", world.owner_cookie.clone())],
        vec![],
    ] {
        let headers: Vec<_> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let reply = app.send("POST", "/cli/v1/logout", &headers, None).await;
        assert_eq!(reply.status, StatusCode::NO_CONTENT, "{headers:?}");
    }
    assert_eq!(cli_me(&app, &bearer).await.status, StatusCode::OK);
    assert_eq!(
        app.get("/settings/privacy", Some(&world.owner_cookie))
            .await
            .status,
        StatusCode::OK
    );
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE token_hash = $1")
        .bind(forged_hash.as_slice())
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(kept, 1, "a browser's session is not the CLI's to end");

    // The console takes no CLI session, even under a cookie's hash.
    let cli_cookie = Token::random();
    sqlx::query(
        "INSERT INTO sessions (token_hash, person_id, expires_at, kind, machine_id)
         VALUES ($1, $2, now() + interval '1 hour', 'cli', gen_random_uuid())",
    )
    .bind((*cli_cookie.hash()).as_slice())
    .bind(world.owner.0)
    .execute(&app.pool)
    .await
    .unwrap();
    let cookie = format!("__Host-telmoni_session={}", cli_cookie.encode());
    for path in ["/settings/privacy", "/device", "/new"] {
        let reply = app.get(path, Some(&cookie)).await;
        assert_eq!(reply.status, StatusCode::TEMPORARY_REDIRECT, "{path}");
        assert!(
            reply
                .location()
                .is_some_and(|to| to.starts_with("/auth/login")),
            "{path}"
        );
    }

    // An expired CLI session reads nobody.
    sqlx::query("UPDATE sessions SET expires_at = now() - interval '1 second' WHERE kind = 'cli'")
        .execute(&app.pool)
        .await
        .unwrap();
    assert_eq!(cli_me(&app, &bearer).await.status, StatusCode::UNAUTHORIZED);
}

/// The device page sends a signed-out visitor to sign in and back to the code; signed in, it asks for a code, and refuses a form from elsewhere.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_device_page_needs_a_sign_in_and_comes_back_to_the_code(pool: PgPool) {
    let app = app(pool);
    let out = app.get("/device?code=BCDF-GHJK", None).await;
    assert_eq!(out.status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(
        out.location(),
        Some("/auth/login?return_to=%2Fdevice%3Fcode%3DBCDF-GHJK")
    );
    let ada = app.person("ada").await;
    let cookie = app.session(ada).await;
    let page = app.get("/device", Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    for shown in [
        "<title>Sign in the CLI · Telmoni</title>",
        ">Sign in the CLI</h1>",
        "noindex",
        "Only approve a code your own terminal shows you.",
        "name=\"code\"",
    ] {
        assert!(page.body.contains(shown), "{shown}");
    }
    let (_, device_code, user_code) = start_cli_sign_in(&app).await;
    let answer = format!("intent=approve&code={user_code}");
    let forged = app
        .post_from("https://evil.example", "/device", Some(&cookie), &answer)
        .await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);
    let nobody = app.post("/device", None, &answer).await;
    assert!(
        nobody
            .location()
            .is_some_and(|to| to.starts_with("/auth/login"))
    );
    // On with a GET: the sign-in page takes no post.
    assert_eq!(nobody.status, StatusCode::SEE_OTHER);
    assert_eq!(
        app.post(
            "/device",
            Some(&cookie),
            &format!("intent=explode&code={user_code}")
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        poll(&app, &device_code).await.body,
        refusal("authorization_pending"),
        "none of those answered it"
    );
}

/// Past ten codes that name no sign-in in ten minutes, the page refuses every code a person types for a while; others keep their own allowance, and a malformed code costs nothing.
#[sqlx::test(migrations = "../auth/migrations")]
async fn wrong_codes_on_the_device_page_are_bounded_per_person(pool: PgPool) {
    const TOO_MANY: &str = "Too many wrong codes. Try again within ten minutes.";
    let app = app(pool);
    let (ada, grace) = (app.person("ada").await, app.person("grace").await);
    let (ada_cookie, grace_cookie) = (app.session(ada).await, app.session(grace).await);
    let (_, device_code, user_code) = start_cli_sign_in(&app).await;
    let look = async |cookie: &str, code: &str| look(&app, cookie, code).await.body;
    let log = Capture::start();
    assert!(look(&ada_cookie, "hello").await.contains(NO_SIGN_IN));
    let wrong: Vec<String> = "BCDFGHJKLMN"
        .chars()
        .map(|letter| letter.to_string().repeat(8))
        .filter(|code| *code != user_code.replace('-', ""))
        .take(10)
        .collect();
    for code in &wrong {
        assert!(look(&ada_cookie, code).await.contains(NO_SIGN_IN), "{code}");
    }
    let limited = look(&ada_cookie, &user_code).await;
    assert!(limited.contains(TOO_MANY) && !limited.contains("value=\"approve\""));
    let refused = approve(&app, &ada_cookie, &user_code).await;
    assert!(refused.body.contains(TOO_MANY));
    assert_eq!(
        poll(&app, &device_code).await.body,
        refusal("authorization_pending"),
        "not approved"
    );
    assert!(
        look(&grace_cookie, &user_code)
            .await
            .contains("value=\"approve\"")
    );
    assert!(log.text().lines().any(
        |line| line.contains("event=\"auth.cli_sign_in.too_many_codes\"")
            && line.contains(&format!("person_id={ada}"))
    ));
    sqlx::query("UPDATE device_code_misses SET missed_at = missed_at - interval '10 minutes'")
        .execute(&app.pool)
        .await
        .unwrap();
    assert!(
        look(&ada_cookie, &user_code)
            .await
            .contains("value=\"approve\""),
        "ten minutes on"
    );
}

/// A link to the device page only fills its code in, however often: no lookup, no miss, and no other text; a lookup takes this site's own form.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_link_only_fills_the_device_code_in(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    let cookie = app.session(ada).await;
    let (_, device_code, user_code) = start_cli_sign_in(&app).await;
    for _ in 0..11 {
        let page = app.get("/device?code=bbbb%20bbbb", Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(page.body.contains("value=\"BBBB-BBBB\""));
        assert!(!page.body.contains(NO_SIGN_IN) && !page.body.contains("value=\"approve\""));
    }
    let lure = app
        .get("/device?code=Approved%20by%20IT", Some(&cookie))
        .await;
    assert!(!lure.body.contains("Approved by IT"), "no other text");
    let forged = app
        .post_from(
            "https://evil.example",
            "/device",
            Some(&cookie),
            &format!("intent=look&code={user_code}"),
        )
        .await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);
    let misses: i64 = sqlx::query_scalar("SELECT count(*) FROM device_code_misses")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(misses, 0);
    let page = look(&app, &cookie, &user_code).await;
    assert!(
        page.body.contains("value=\"approve\""),
        "looked up once sent"
    );
    assert_eq!(
        poll(&app, &device_code).await.body,
        refusal("authorization_pending")
    );
}

/// The device page refuses frames, caches and referrers: asked for, showing a sign-in, and sending a signed-out visitor to sign in.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_device_page_refuses_every_frame(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    let cookie = app.session(ada).await;
    let (_, _, user_code) = start_cli_sign_in(&app).await;
    let asked = app.get("/device", Some(&cookie)).await;
    let shown = look(&app, &cookie, &user_code).await;
    assert!(shown.body.contains("value=\"approve\""));
    let out = app.get("/device?code=BCDF-GHJK", None).await;
    let posted = app
        .post("/device", None, &format!("intent=look&code={user_code}"))
        .await;
    for reply in [&out, &posted] {
        assert!(
            reply
                .location()
                .is_some_and(|to| to.starts_with("/auth/login"))
        );
    }
    assert_eq!(
        (out.status, posted.status),
        (StatusCode::TEMPORARY_REDIRECT, StatusCode::SEE_OTHER)
    );
    for reply in [asked, shown, out, posted] {
        assert_eq!(
            reply.header("content-security-policy"),
            Some("frame-ancestors 'none'")
        );
        assert_eq!(reply.header("x-frame-options"), Some("DENY"));
        let cached: Vec<_> = reply.headers.get_all("cache-control").iter().collect();
        assert_eq!(cached, [NO_STORE]);
        assert_eq!(reply.header("referrer-policy"), Some("no-referrer"));
    }
}

/// An approved code lapses two minutes on if no CLI takes it up, sooner if it would anyway; Sign out of all devices refuses one at once, and nobody else's.
#[sqlx::test(migrations = "../auth/migrations")]
async fn an_approval_lapses_soon_and_signing_out_everywhere_refuses_it(pool: PgPool) {
    let app = app(pool);
    let (ada, grace) = (app.person("ada").await, app.person("grace").await);
    let left = async |device_code: &str| -> f64 {
        sqlx::query_scalar(
            "SELECT extract(epoch FROM expires_at - now())::float8
             FROM device_authorizations WHERE device_code_hash = $1",
        )
        .bind(telmoni_auth::session::hash(device_code))
        .fetch_one(&app.pool)
        .await
        .unwrap()
    };
    let approve = async |person: PersonId, user_code: &str| {
        let browser = browser_of(&app, person).await;
        app.auth
            .answer_device_request(person, browser, user_code, true, None)
            .await
            .unwrap();
    };
    let (_, soon, soon_code) = start_cli_sign_in(&app).await;
    approve(ada, &soon_code).await;
    let lasts = left(&soon).await;
    assert!((110.0..=120.0).contains(&lasts), "{lasts}");
    let (_, sooner, sooner_code) = start_cli_sign_in(&app).await;
    sqlx::query(
        "UPDATE device_authorizations SET expires_at = now() + interval '1 minute'
         WHERE device_code_hash = $1",
    )
    .bind(telmoni_auth::session::hash(&sooner))
    .execute(&app.pool)
    .await
    .unwrap();
    approve(ada, &sooner_code).await;
    assert!(left(&sooner).await <= 60.0, "never longer");
    sqlx::query(
        "UPDATE device_authorizations SET expires_at = now() - interval '1 second'
         WHERE device_code_hash = $1",
    )
    .bind(telmoni_auth::session::hash(&soon))
    .execute(&app.pool)
    .await
    .unwrap();
    assert_eq!(poll(&app, &soon).await.body, refusal("expired_token"));

    let (_, adas, adas_code) = start_cli_sign_in(&app).await;
    let (_, graces, graces_code) = start_cli_sign_in(&app).await;
    let (_, waiting, _) = start_cli_sign_in(&app).await;
    approve(ada, &adas_code).await;
    approve(grace, &graces_code).await;
    let cookie = app.session(ada).await;
    let everywhere = app
        .post("/settings/privacy", Some(&cookie), "intent=end_all")
        .await;
    assert_eq!(everywhere.status, StatusCode::SEE_OTHER);
    assert_eq!(poll(&app, &adas).await.body, refusal("access_denied"));
    assert_eq!(poll(&app, &sooner).await.body, refusal("access_denied"));
    assert_eq!(
        poll(&app, &graces).await.status,
        StatusCode::OK,
        "Grace's own"
    );
    assert_eq!(
        poll(&app, &waiting).await.body,
        refusal("authorization_pending")
    );
}

/// Privacy lists a CLI's session as the Telmoni CLI with what it said it was, and signs it out, alone or with every other.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_privacy_page_lists_the_cli_and_signs_it_out(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    let cookie = app.session(ada).await;
    let first = signed_in_cli(&app, ada).await;
    let page = app.get("/settings/privacy", Some(&cookie)).await;
    for shown in [
        CLI_NAME,
        ">Current</span>",
        "Sign the CLI out? It will need to sign in again.",
        "<td class=\"px-gutter py-gutter align-middle\">—</td>",
        "less than a minute ago",
    ] {
        assert!(page.body.contains(shown), "{shown}");
    }
    assert!(!page.body.contains(CLI_AGENT), "named, never echoed");
    let id: String =
        sqlx::query_scalar("SELECT encode(token_hash, 'hex') FROM sessions WHERE kind = 'cli'")
            .fetch_one(&app.pool)
            .await
            .unwrap();
    let ended = app
        .post(
            "/settings/privacy",
            Some(&cookie),
            &format!("intent=end&session={id}"),
        )
        .await;
    assert_eq!(ended.status, StatusCode::SEE_OTHER);
    assert!(ended.flashed("That Telmoni session ended."));
    assert_eq!(
        cli_me(&app, &format!("Bearer {first}")).await.status,
        StatusCode::UNAUTHORIZED
    );
    let second = signed_in_cli(&app, ada).await;
    let everywhere = app
        .post("/settings/privacy", Some(&cookie), "intent=end_all")
        .await;
    assert_eq!(everywhere.location(), Some("/"));
    assert_eq!(
        cli_me(&app, &format!("Bearer {second}")).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert!(
        app.get("/settings/privacy", Some(&cookie))
            .await
            .location()
            .is_some_and(|l| l.starts_with("/auth/login")),
        "this browser goes too"
    );
}

/// The device page and Privacy name a client only by the CLI's own User-Agent, and never echo another, though it is kept.
#[sqlx::test(migrations = "../auth/migrations")]
async fn only_the_clis_own_user_agent_is_named_and_no_other_is_echoed(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    let cookie = app.session(ada).await;
    let lure = "telmoni-cli/0.3.0 (linux; x86_64) Approved by your IT team";
    for (agent, named) in [
        (Some(CLI_AGENT), CLI_NAME),
        (Some(lure), "an unknown client"),
        (Some("curl/8.5.0"), "an unknown client"),
        (None, "an unknown client"),
    ] {
        let headers: Vec<_> = agent
            .map(|agent| ("user-agent", agent))
            .into_iter()
            .collect();
        let started = app.send("POST", "/cli/v1/device", &headers, None).await;
        let user_code = between(&started.body, "\"user_code\":\"", "\"");
        let page = look(&app, &cookie, user_code).await;
        assert!(page.body.contains(&format!(" by {named}.")), "{agent:?}");
        assert!(!page.body.contains("IT team") && !page.body.contains("curl/"));
    }
    let kept: i64 =
        sqlx::query_scalar("SELECT count(*) FROM device_authorizations WHERE user_agent = $1")
            .bind(lure)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(kept, 1, "kept as sent");
    let _ = signed_in_cli_as(&app, ada, Some(lure)).await;
    let privacy = app.get("/settings/privacy", Some(&cookie)).await;
    assert!(privacy.body.contains(">Telmoni CLI<"));
    assert!(!privacy.body.contains("IT team"));
}

// The CLI's lane acting as its person: their workspaces.

/// `method` on `path` as the CLI sends it: `token` as its bearer and `json`,
/// if any, as its body.
async fn cli_json(app: &App, method: &str, path: &str, token: &str, json: Option<&str>) -> Reply {
    let bearer = format!("Bearer {token}");
    let body = json.map(|json| ("application/json", json));
    app.send(method, path, &[("authorization", &bearer)], body)
        .await
}

/// The CLI lists the workspaces its person belongs to, whatever their role, oldest membership first; none they do not belong to.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_cli_lists_the_workspaces_its_person_belongs_to(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Acme").await;
    let (owner, member) = (world.owner, world.member);
    // Joined in neither the order they were made nor their names' order.
    let alpha = app.auth.create_workspace(owner, "Alpha").await.unwrap();
    let beta = app.auth.create_workspace(owner, "Beta").await.unwrap();
    app.join(beta.id, member, Role::Admin).await;
    app.join(alpha.id, member, Role::Member).await;
    let zeta = app.auth.create_workspace(member, "Zeta").await.unwrap();
    let entry = |id: WorkspaceId, name: &str| {
        format!("{{\"id\":\"{id}\",\"name\":\"{name}\",\"default\":false}}")
    };
    let acme = entry(world.workspace_id, "Acme");
    let alpha = entry(alpha.id, "Alpha");
    let beta = entry(beta.id, "Beta");
    let outsider = app.person("stranger").await;
    for (person, listed) in [
        (
            member,
            [
                acme.clone(),
                beta.clone(),
                alpha.clone(),
                entry(zeta.id, "Zeta"),
            ]
            .join(","),
        ),
        (owner, [acme.clone(), alpha, beta].join(",")),
        (outsider, String::new()),
    ] {
        let token = signed_in_cli(&app, person).await;
        let reply = cli_json(&app, "GET", "/cli/v1/workspaces", &token, None).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(cli_headers(&reply));
        assert_eq!(reply.body, format!("{{\"workspaces\":[{listed}]}}"));
    }
}

/// The CLI's lanes for a person take one bearer CLI session and nothing else: no browser cookie.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_cli_lanes_for_a_person_take_no_cookie(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Bearer lab").await;
    let token = signed_in_cli(&app, world.member).await;
    let bearer = format!("Bearer {token}");
    let memories = format!("/cli/v1/workspaces/{}/memories", world.workspace_id);
    let evaluations = format!("/cli/v1/workspaces/{}/evaluations", world.workspace_id);
    for (method, path) in [
        ("GET", "/cli/v1/workspaces"),
        ("GET", "/cli/v1/me"),
        ("GET", memories.as_str()),
        ("POST", memories.as_str()),
        ("GET", evaluations.as_str()),
        ("POST", evaluations.as_str()),
    ] {
        for headers in [
            vec![],
            vec![
                ("authorization", bearer.as_str()),
                ("authorization", bearer.as_str()),
            ],
            vec![("cookie", world.member_cookie.as_str()), ("origin", BASE)],
        ] {
            let reply = app.send(method, path, &headers, None).await;
            assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{method} {path}");
            assert_eq!(reply.header("www-authenticate"), Some("Bearer"));
            assert_eq!(reply.body, refusal("A valid CLI session is required."));
            assert!(cli_headers(&reply));
        }
    }
}

/// The CLI's requests go by ids in every log line: never the session's token or its person's name.
#[sqlx::test(migrations = "../auth/migrations")]
async fn cli_requests_log_ids_only(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Quiet lab").await;
    let token = signed_in_cli(&app, world.member).await;
    let log = Capture::start();
    let listed = cli_json(&app, "GET", "/cli/v1/workspaces", &token, None).await;
    let me = cli_json(&app, "GET", "/cli/v1/me", &token, None).await;
    assert_eq!([listed.status, me.status], [StatusCode::OK, StatusCode::OK]);
    let text = log.text();
    for private in [token.as_str(), &token[4..], "quiet-lab-member"] {
        assert!(!text.contains(private), "{private} was logged");
    }
}

/// Admins rename a workspace, whose address stays the same for every member;
/// members and outsiders are not told its settings exist.
#[sqlx::test(migrations = "../auth/migrations")]
async fn admins_rename_a_workspace_and_its_address_stays(pool: PgPool) {
    let app = app(pool);
    let Peopled {
        workspace_id: workspace,
        owner,
        owner_cookie,
        member_cookie,
        outsider_cookie,
        ..
    } = app.peopled("Lab").await;
    let admin = app.person("admin").await;
    app.join(workspace, admin, Role::Admin).await;
    let admin_cookie = app.session(admin).await;
    let path: &str = &ws(workspace, "/settings");
    let name = async || app.auth.workspace(owner, workspace).await.unwrap().name;

    for cookie in [&owner_cookie, &admin_cookie] {
        let page = app.get(path, Some(cookie)).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(page.body.contains(r#"aria-label="Workspace name""#));
    }

    for cookie in [&member_cookie, &outsider_cookie] {
        assert_eq!(
            app.post(path, Some(cookie), "intent=rename&name=Changed")
                .await
                .status,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(name().await, "Lab");

    let renamed = app
        .post(path, Some(&admin_cookie), "intent=rename&name=Research+Lab")
        .await;
    assert_eq!(renamed.status, StatusCode::OK);
    assert_eq!(name().await, "Research Lab");
    for (cookie, settings) in [
        (&owner_cookie, StatusCode::OK),
        (&admin_cookie, StatusCode::OK),
        (&member_cookie, StatusCode::NOT_FOUND),
    ] {
        let home = ws(workspace, "");
        assert_eq!(app.get(&home, Some(cookie)).await.status, StatusCode::OK);
        assert_eq!(app.get(path, Some(cookie)).await.status, settings);
    }
}

/// A name in a sentence or a list is isolated, so a mark that turns text cannot turn its neighbours.
#[sqlx::test(migrations = "../auth/migrations")]
async fn names_are_isolated_from_the_words_around_them(pool: PgPool) {
    let app = app(pool);
    let owner = app.person("bidi-owner").await;
    let member = app.person("bidi-member").await;
    let workspace = app.auth.create_workspace(owner, "Bidi lab").await.unwrap();
    app.join(workspace.id, member, Role::Member).await;
    sqlx::query("UPDATE persons SET display_name = $1 WHERE id = $2")
        .bind("Eve\u{202e}lin")
        .bind(member.0)
        .execute(&app.pool)
        .await
        .unwrap();
    let page = app
        .get(
            &ws(workspace.id, "/members"),
            Some(&app.session(owner).await),
        )
        .await
        .body;
    assert!(page.contains("Remove \u{2068}Eve\u{202e}lin\u{2069}? They lose access"));
    assert!(page.contains("<bdi>Eve\u{202e}lin</bdi>"));
    // And where the log records it in a sentence.
    app.auth
        .change_role(owner, workspace.id, member, Role::Admin)
        .await
        .unwrap();
    let (_, log) = app
        .auth
        .audit_log(owner, workspace.id, Some(1))
        .await
        .unwrap();
    assert_eq!(
        log.events().unwrap()[0].detail,
        "\u{2068}Eve\u{202e}lin\u{2069}, to admin"
    );
}

/// The Members page offers roles and removal to those who manage it, never for the owner or oneself; a member's forged change is refused with its reason, and a stranger's is not found.
#[sqlx::test(migrations = "../auth/migrations")]
async fn member_controls_follow_the_role(pool: PgPool) {
    const SETS_ROLE: &str = r#"name="intent" value="role""#;
    const REMOVES: &str = r#"name="intent" value="remove""#;
    let app = app(pool);
    let world = app.peopled("Lab").await;
    let admin = app.person("admin").await;
    app.join(world.workspace_id, admin, Role::Admin).await;
    app.auth
        .create_invite(
            world.owner,
            world.workspace_id,
            Role::Member,
            Some("new@example.com"),
        )
        .await
        .unwrap();
    let path: &str = &ws(world.workspace_id, "/members");

    // The owner: a role and a removal for each of the other two, none of their own.
    let owners = app.get(path, Some(&world.owner_cookie)).await;
    assert_eq!(owners.body.matches(SETS_ROLE).count(), 2);
    assert_eq!(owners.body.matches(REMOVES).count(), 2);
    assert!(owners.body.contains("Pending invitations"));

    // An admin: the member's role and removal; nothing on the owner's row, and only Leave on their own.
    let admins = app.get(path, Some(&app.session(admin).await)).await.body;
    assert_eq!(admins.matches(SETS_ROLE).count(), 1);
    assert_eq!(
        admins.matches(REMOVES).count(),
        2,
        "the member's, and their own Leave"
    );
    let row =
        |email: &str| between(&admins, &format!("data-email=\"{email}\""), "</li>").to_owned();
    assert!(!row("lab-owner@example.com").contains(r#"name="intent""#));
    let own = row("admin@example.com");
    assert!(!own.contains(SETS_ROLE) && own.contains(REMOVES) && own.contains("Leave"));

    // A member: no role to set, nobody to remove but themselves, no invitation to read.
    let members = app.get(path, Some(&world.member_cookie)).await;
    assert_eq!(members.status, StatusCode::OK);
    assert!(!members.body.contains(SETS_ROLE));
    assert_eq!(members.body.matches(REMOVES).count(), 1, "their own Leave");
    assert!(!members.body.contains("Pending invitations"));
    assert!(!members.body.contains("new@example.com"));

    let promote = format!("intent=role&person={}&role=admin", world.member);
    let remove = format!("intent=remove&person={admin}");
    for (form, reason) in [
        (&promote, "Only an owner or admin can change roles."),
        (&remove, "Only an owner or admin can remove people."),
    ] {
        let refused = app.post(path, Some(&world.member_cookie), form).await;
        assert_eq!(refused.status, StatusCode::OK);
        assert!(
            between(&refused.body, "role=\"alert\"", "</p>").contains(reason),
            "{reason}"
        );
        assert_eq!(
            app.post(path, Some(&world.outsider_cookie), form)
                .await
                .status,
            StatusCode::NOT_FOUND
        );
    }
    let role = async |person| {
        app.auth
            .workspace(person, world.workspace_id)
            .await
            .unwrap()
            .role
    };
    assert_eq!(role(world.member).await, Role::Member);
    assert_eq!(role(admin).await, Role::Admin);
}

/// A role change is confirmed to its sender and noticed by its member, who alone may dismiss it.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_role_change_confirms_to_the_sender_and_notifies_only_the_member(pool: PgPool) {
    let app = app(pool);
    let Peopled {
        workspace_id: workspace,
        member,
        owner_cookie,
        member_cookie,
        ..
    } = app.peopled("Role lab").await;
    let reply = app
        .post(
            &ws(workspace, "/members"),
            Some(&owner_cookie),
            &format!("intent=role&person={member}&role=admin"),
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let flash = reply.cookie("telmoni_flash").unwrap();
    let landed = app
        .get(
            &ws(workspace, "/members"),
            Some(&format!("{owner_cookie}; {flash}")),
        )
        .await;
    assert!(landed.body.contains("data-toast"));
    assert!(landed.body.contains("Role changed."));
    let changes = app.auth.inbox(member).await.unwrap().changes;
    assert_eq!(changes.len(), 1);
    let inbox = app
        .get("/settings/notifications", Some(&member_cookie))
        .await;
    assert!(inbox.body.contains("Your role in"));
    assert!(inbox.body.contains("Notifications, 1 waiting"));
    let owners = app
        .get("/settings/notifications", Some(&owner_cookie))
        .await;
    assert!(!owners.body.contains("Your role in"));
    let form = format!("intent=dismiss_role_change&change={}", changes[0].id);
    let cross_origin = app
        .post_from(
            "https://elsewhere.invalid",
            "/settings/notifications",
            Some(&member_cookie),
            &form,
        )
        .await;
    assert_eq!(cross_origin.status, StatusCode::FORBIDDEN);
    // Another's notice is no one else's to dismiss: the answer is the same, and nothing goes.
    let not_theirs = app
        .post("/settings/notifications", Some(&owner_cookie), &form)
        .await;
    assert_eq!(not_theirs.status, StatusCode::SEE_OTHER);
    assert!(not_theirs.flashed("Notification dismissed."));
    assert_eq!(app.auth.inbox(member).await.unwrap().changes.len(), 1);
    let dismissed = app
        .post("/settings/notifications", Some(&member_cookie), &form)
        .await;
    assert_eq!(dismissed.status, StatusCode::SEE_OTHER);
    let inbox = app
        .get("/settings/notifications", Some(&member_cookie))
        .await;
    assert!(!inbox.body.contains("Your role in"));
    assert!(!inbox.body.contains("data-inbox-count"));
}

/// Each page the router serves under `/workspaces/{workspace}`, in workspace
/// `workspace`.
fn workspace_pages(router: &Router, workspace: WorkspaceId) -> Vec<String> {
    use topcoat::router::{Method, Methods, PathSegment};
    let mut pages = Vec::new();
    for route in router.routes() {
        let reads = match route.methods() {
            Methods::Any => true,
            Methods::Only(methods) => methods.contains(&Method::GET),
        };
        let mut segments = route
            .path()
            .segments()
            .filter(|segment| !matches!(segment, PathSegment::Group(_)));
        let place = (segments.next(), segments.next());
        if !reads
            || !matches!(
                place,
                (
                    Some(PathSegment::Static("workspaces")),
                    Some(PathSegment::Param("workspace"))
                )
            )
        {
            continue;
        }
        let mut path = ws(workspace, "");
        for segment in segments {
            match segment {
                PathSegment::Static(word) => {
                    path.push('/');
                    path.push_str(word);
                }
                _ => panic!("{} names more than its place", route.path()),
            }
        }
        pages.push(path);
    }
    pages.sort();
    pages.dedup();
    for page in ["/settings", "/machines"] {
        assert!(pages.contains(&ws(workspace, page)), "{pages:?}");
    }
    pages
}

/// Every console page sends a signed-out visitor to sign in, and back to it after.
#[sqlx::test(migrations = "../auth/migrations")]
async fn signed_out_console_pages_send_you_to_sign_in_and_back(pool: PgPool) {
    let app = app(pool);
    let owner = app.person("owner").await;
    let acme = app.auth.create_workspace(owner, "Acme").await.unwrap().id;
    let mut pages = workspace_pages(&app.router, acme);
    pages.push("/new".into());
    for path in pages {
        let reply = app.get(&path, None).await;
        assert_eq!(reply.status, StatusCode::TEMPORARY_REDIRECT, "{path}");
        assert_eq!(
            reply.location(),
            Some(format!("/auth/login?return_to={}", path.replace('/', "%2F")).as_str()),
            "{path}"
        );
    }
}

/// A path nothing serves, however deep, is the branded 404 without a sign-in;
/// signed out, any id in a workspace's place, real, made up or misspelt, is
/// sent to sign in alike.
#[sqlx::test(migrations = "../auth/migrations")]
async fn unknown_paths_are_not_found_and_any_workspace_id_asks_for_a_sign_in(pool: PgPool) {
    let app = app(pool);
    let owner = app.person("owner").await;
    let lab = app.auth.create_workspace(owner, "Lab").await.unwrap().id;
    // `/favicon.ico` and `/robots.txt` are the app's own; a browser's other
    // idle requests ask nobody to sign in.
    for path in [
        "/apple-touch-icon.png".to_owned(),
        "/acme/x.y".into(),
        "/ab/c.d".into(),
        "/workspaces".into(),
        "/nope".into(),
        "/nope/deeper".into(),
        ws(lab, "/nope"),
    ] {
        let reply = app.get(&path, None).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(reply.location(), None, "{path}");
        assert!(
            reply.body.contains("Not found") && reply.body.contains("<html"),
            "{path}"
        );
    }
    let real = lab.to_string();
    let pages = workspace_pages(&app.router, lab);
    for id in [
        real.clone(),
        WorkspaceId::generate().to_string(),
        real.to_uppercase(),
        real.replace('-', ""),
        "favicon.ico".into(),
    ] {
        for page in &pages {
            let path = page.replace(&real, &id);
            let reply = app.get(&path, None).await;
            assert_eq!(reply.status, StatusCode::TEMPORARY_REDIRECT, "{path}");
            assert_eq!(
                reply.location(),
                Some(format!("/auth/login?return_to={}", query_value(&path)).as_str()),
                "{path}"
            );
        }
    }
    let owner = app.session(owner).await;
    // Membership would open the page if transport decoding accepted a second spelling.
    for alias in [
        real.to_uppercase(),
        real.replace('-', ""),
        format!("urn:uuid:{real}"),
        real.replacen('-', "%2D", 1),
    ] {
        if alias != real {
            let reply = app.get(&ws(&alias, ""), Some(&owner)).await;
            assert_workspace_missing(&reply, &alias);
        }
    }
}

/// Every page of a workspace is the branded 404 to a stranger, the same as
/// for an id nobody holds or one spelled otherwise.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_stranger_gets_the_branded_404_and_nothing_else(pool: PgPool) {
    let app = app(pool);
    let (ada, grace) = (app.person("ada").await, app.person("grace").await);
    let secret = app
        .auth
        .create_workspace(ada, "Secret Lab")
        .await
        .unwrap()
        .id;
    let grace = app.session(grace).await;
    let real = secret.to_string();
    for path in workspace_pages(&app.router, secret) {
        let reply = app.get(&path, Some(&grace)).await;
        assert_workspace_missing(&reply, &path);
        assert!(
            !reply.body.contains("Secret Lab"),
            "{path}: nothing about the workspace"
        );
        for id in [
            WorkspaceId::generate().to_string(),
            real.to_uppercase(),
            real.replace('-', ""),
        ] {
            let other = path.replace(&real, &id);
            let alike = app.get(&other, Some(&grace)).await;
            assert_eq!(alike.status, reply.status, "{other}");
            // The path asked for is the request's own: the look's forms return to it.
            let alike = alike.body.replace(&id, &real);
            assert_eq!(words(&alike), words(&reply.body), "{other}");
        }
    }
}

/// A form's success: sent on to `to`, with `message` flashed there.
fn assert_flashed_to(reply: &Reply, to: &str, message: &str) {
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{message}");
    assert_eq!(reply.location(), Some(to), "{message}");
    assert!(reply.flashed(message), "{message}");
}

fn assert_workspace_missing(reply: &Reply, path: &str) {
    assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
    assert_eq!(reply.location(), None, "{path}");
    assert_eq!(reply.header("content-disposition"), None, "{path}");
    assert!(
        reply.body.contains("<html") && reply.body.contains("There is nothing at this address"),
        "{path}"
    );
}

/// Every workspace form checks who is asking before acting on its fields.
#[sqlx::test(migrations = "../auth/migrations")]
async fn workspace_forms_share_the_pages_access_boundary(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Private Lab").await;
    let real = world.workspace_id.to_string();
    let item = Uuid::now_v7();
    let forms = [
        ("", format!("intent=ask&request={item}&question=Hello")),
        ("", format!("intent=stop&conversation={item}")),
        ("", format!("intent=delete&conversation={item}")),
        (
            "/members",
            format!("intent=invite&request={item}&role=member&email=invalid"),
        ),
        ("/members", format!("intent=revoke&invite={item}")),
        ("/members", format!("intent=role&person={item}&role=owner")),
        ("/members", format!("intent=remove&person={item}")),
        ("/settings", "intent=rename&name=".into()),
        ("/settings", "intent=delete&confirm=unused".into()),
        (
            "/memory",
            format!("intent=accept&memory={item}&base=1&request={item}"),
        ),
        (
            "/memory",
            format!("intent=amend&memory={item}&base=1&request={item}&fact=Hello&reason="),
        ),
        (
            "/memory",
            format!("intent=decline&memory={item}&base=1&request={item}"),
        ),
    ];
    for id in [
        real.clone(),
        WorkspaceId::generate().to_string(),
        real.to_uppercase(),
        real.replace('-', ""),
    ] {
        for (suffix, form) in &forms {
            let path = ws(&id, suffix);
            let reply = app.post(&path, Some(&world.outsider_cookie), form).await;
            assert_workspace_missing(&reply, &path);
            assert!(!reply.body.contains("Private Lab"), "{path}");
            let reply = app.post(&path, None, form).await;
            assert_eq!(reply.status, StatusCode::SEE_OTHER, "{path}");
            assert_eq!(
                reply.location(),
                Some(format!("/auth/login?return_to={}", query_value(&path)).as_str()),
                "{path}"
            );
        }
    }
}

/// The assistant's browser calls use the same workspace boundary as its forms.
#[sqlx::test(migrations = "../auth/migrations")]
async fn assistant_procedures_check_the_workspace_before_the_conversation(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Private Lab").await;
    let item = Uuid::now_v7().to_string();
    let real = world.workspace_id.to_string();
    for id in [
        real.clone(),
        WorkspaceId::generate().to_string(),
        real.to_uppercase(),
        real.replace('-', ""),
    ] {
        for (path, args) in [
            (
                "/console/assistant/ask",
                format!(r#"["{id}","{item}","","Hello"]"#),
            ),
            ("/console/assistant/stop", format!(r#"["{id}","{item}"]"#)),
            ("/console/assistant/delete", format!(r#"["{id}","{item}"]"#)),
        ] {
            let payload = Some(("application/json", args.as_str()));
            let reply = app
                .send(
                    "POST",
                    path,
                    &[("origin", BASE), ("cookie", &world.outsider_cookie)],
                    payload,
                )
                .await;
            assert_workspace_missing(&reply, path);
            assert!(!reply.body.contains("Private Lab"));
            let reply = app.send("POST", path, &[("origin", BASE)], payload).await;
            assert_eq!(reply.status, StatusCode::SEE_OTHER, "{path}");
            assert_eq!(
                reply.location(),
                Some("/auth/login?return_to=%2F"),
                "{path}"
            );
        }
    }
}

/// The window can redraw itself independently of the page that first opened it.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_assistant_window_checks_its_workspace_even_when_closed(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Private Lab").await;
    let path = "/console/assistant";
    let real = world.workspace_id.to_string();
    let request = |id: &str, open: bool| {
        format!(
            r#"{{"args":[
            {{"t":"Record","v":{{"workspace":"{id}","workspace_name":"Private Lab","here":"/"}}}},
            {{"t":"Signal","id":"1","v":{open}}},
            {{"t":"Signal","id":"2","v":""}},
            {{"t":"Signal","id":"3","v":false}},
            {{"t":"Signal","id":"4","v":""}}
        ]}}"#
        )
    };
    for open in [false, true] {
        for id in [
            &real,
            &WorkspaceId::generate().to_string(),
            &format!("{{{real}}}"),
        ] {
            let body = request(id, open);
            let json = Some(("application/json", body.as_str()));
            let reply = app
                .send(
                    "POST",
                    path,
                    &[("origin", BASE), ("cookie", &world.outsider_cookie)],
                    json,
                )
                .await;
            assert_workspace_missing(&reply, path);
            assert!(!reply.body.contains("Private Lab"));
            let reply = app.send("POST", path, &[("origin", BASE)], json).await;
            assert_eq!(reply.status, StatusCode::SEE_OTHER);
            assert_eq!(reply.location(), Some("/auth/login?return_to=%2F"));
        }
    }
    for (id, words) in [(real.as_str(), "Private Lab"), ("", "Open a workspace")] {
        let body = request(id, true);
        let reply = app
            .send(
                "POST",
                path,
                &[("origin", BASE), ("cookie", &world.owner_cookie)],
                Some(("application/json", body.as_str())),
            )
            .await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(reply.body.contains(words));
    }
}

/// `body`'s words, sorted: a spread's attributes render in no set order, so
/// two answers are compared by what they hold.
fn words(body: &str) -> Vec<&str> {
    let mut words: Vec<_> = body
        .split(|c: char| c.is_whitespace() || c == '<' || c == '>')
        .filter(|word| !word.is_empty())
        .collect();
    words.sort_unstable();
    words
}

/// Home sends a signed-in person to their console, in the workspace made with their account unless they chose another, and shows a visitor the splash.
#[sqlx::test(migrations = "../auth/migrations")]
async fn home_sends_signed_in_people_into_the_console(pool: PgPool) {
    let app = app(pool);
    let (ada, grace) = (app.person("ada").await, app.person("grace").await);
    let lab = app.auth.create_workspace(ada, "Lab").await.unwrap().id;
    let ada_cookie = app.session(ada).await;
    let landed = app.get("/", Some(&ada_cookie)).await;
    let made = app.default_workspace(ada).await.id;
    assert_eq!(landed.location(), Some(ws(made, "").as_str()));
    app.auth.set_home_workspace(ada, Some(lab)).await.unwrap();
    assert_eq!(
        app.get("/", Some(&ada_cookie)).await.location(),
        Some(ws(lab, "").as_str())
    );
    let landed = app.get("/", Some(&app.session(grace).await)).await;
    let made = app.default_workspace(grace).await.id;
    assert_eq!(landed.location(), Some(ws(made, "").as_str()));
    let splash = app.get("/", None).await;
    assert_eq!(splash.status, StatusCode::OK);
    assert!(splash.body.contains("Sign in"));
    assert!(splash.body.contains(r#"href="/auth/signup""#));
    let header = between(&splash.body, "<header", "</header>");
    assert!(!header.contains("docs-site-menu"));
    let brand = between(header, r#"aria-label="Telmoni""#, "</a>");
    assert!(brand.contains("translate(1316.1 0)"), "the full wordmark");
    assert_eq!(header.matches(r#"aria-label="Primary""#).count(), 2);
    for nav in header.split(r#"aria-label="Primary""#).skip(1) {
        let nav = nav.split("</nav>").next().unwrap();
        let (docs, rest) = nav.split_once(">Docs</a>").unwrap();
        assert!(docs.contains(r#"href="/docs""#));
        let (_, rest) = rest.split_once(">GitHub</a>").unwrap();
        let (plans, _) = rest.split_once(">Plans</a>").unwrap();
        assert!(plans.contains(r#"href="/plans""#));
    }
    let hero = between(&splash.body, "<main", "</main>");
    let heading = between(hero, "<h1", "</h1>");
    assert_eq!(between(heading, ">", "<"), "Every coding agent, ");
    assert_eq!(element_text(heading, "<span"), "one terminal.");
    assert!(start_tag(hero, ">Create an account</a>").contains(r#"href="/auth/signup""#));
    assert!(start_tag(hero, ">Set up the CLI</a>").contains(r#"href="/docs/cli""#));
    let example = between(hero, "<fieldset", "</fieldset>");
    for step in ["fix", "handoff", "resume"] {
        let control = start_tag(example, &format!(r#"id="chat-{step}""#));
        assert!(control.contains(r#"type="radio""#));
        assert!(control.contains(&format!(r#"aria-controls="{step}-example""#)));
        assert_eq!(control.contains(" checked"), step == "handoff");
        assert!(example.contains(&format!(r#"id="{step}-example""#)));
    }
    // The example shows planned steps, and says so.
    assert!(hero.contains("Example terminal session · coming"));
    // Each promise says whether it works yet; only what ships says Available.
    let offering = between(hero, r#"aria-labelledby="what-telmoni-does""#, "</section>");
    for pillar in ["one-terminal", "side-by-side", "evaluation", "memory"] {
        assert!(
            offering.contains(&format!(r#"data-pillar="{pillar}""#)),
            "{pillar}"
        );
    }
    let lines: Vec<&str> = offering.split("<li").skip(1).collect();
    assert_eq!(lines.len(), 16);
    for line in &lines {
        assert_eq!(line.matches("data-status=").count(), 1, "{line}");
    }
    let available: Vec<&str> = lines
        .iter()
        .filter(|line| line.contains(r#"data-status="available""#))
        .map(|line| between(line, "<span", "</span>"))
        .collect();
    assert_eq!(available.len(), 2, "{available:?}");
    assert!(available[0].contains("Chat with an installed coding agent in your terminal"));
    assert!(available[1].contains("Invite teammates to a workspace"));
    let footer = between(&splash.body, "<footer", "</footer>");
    let navigation = between(footer, r#"aria-label="Footer""#, "</nav>");
    let (docs, rest) = navigation.split_once(">Documentation</a>").unwrap();
    assert!(docs.contains(r#"href="/docs""#));
    let (_, rest) = rest.split_once(">GitHub</a>").unwrap();
    let (plans, _) = rest.split_once(">Plans</a>").unwrap();
    assert!(plans.contains(r#"href="/plans""#));
    for field in ["theme", "corners"] {
        assert!(footer.contains(&format!(r#"data-preference="{field}""#)));
    }
}

/// Stale actions report a refusal without exposing another person's resources.
#[sqlx::test(migrations = "../auth/migrations")]
async fn stale_actions_return_notices_without_exposing_private_resources(pool: PgPool) {
    let app = app(pool);
    let owner = app.person("owner").await;
    let recipient = app.person("recipient").await;
    let outsider = app.person("outsider").await;
    let workspace = app.auth.create_workspace(owner, "Lab").await.unwrap();
    app.auth
        .create_invite(
            owner,
            workspace.id,
            Role::Member,
            Some("recipient@example.com"),
        )
        .await
        .unwrap();
    let invite = app.auth.my_invites(recipient).await.unwrap()[0].id;
    app.auth
        .revoke_invite(owner, workspace.id, invite)
        .await
        .unwrap();
    app.join(workspace.id, recipient, Role::Member).await;
    app.auth
        .remove_member(owner, workspace.id, recipient)
        .await
        .unwrap();
    let cookie = app.session(owner).await;
    let recipient_cookie = app.session(recipient).await;
    let outsider_cookie = app.session(outsider).await;
    let members: &str = &ws(workspace.id, "/members");
    let ended = TokenHash::from([8; 32]);
    app.live_session(owner, ended, None).await;
    app.auth
        .end_session(owner, ended, TokenHash::from([0; 32]))
        .await
        .unwrap();
    for (path, session, form, message) in [
        (
            members,
            &cookie,
            format!("intent=revoke&invite={invite}"),
            "That invitation is no longer open.",
        ),
        (
            members,
            &cookie,
            format!("intent=remove&person={recipient}"),
            "That membership is no longer available.",
        ),
        (
            "/settings/notifications",
            &recipient_cookie,
            format!("intent=accept_invite&invite={invite}"),
            "That invitation is no longer available.",
        ),
        (
            "/settings/notifications",
            &recipient_cookie,
            format!("intent=decline_invite&invite={invite}"),
            "That invitation is no longer available.",
        ),
        (
            "/settings/privacy",
            &cookie,
            format!("intent=end&session={ended}"),
            "That session has already ended.",
        ),
    ] {
        let response = app.post(path, Some(session), &form).await;
        assert_eq!(response.status, StatusCode::OK, "{path}: {form}");
        assert!(response.body.contains(message), "{path}: missing {message}");
    }
    assert_eq!(
        app.post(
            members,
            Some(&outsider_cookie),
            &format!("intent=revoke&invite={invite}")
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    let private_session = app
        .auth
        .sessions(outsider, TokenHash::from([0; 32]))
        .await
        .unwrap()[0]
        .id;
    let response = app
        .post(
            "/settings/privacy",
            Some(&cookie),
            &format!("intent=end&session={private_session}"),
        )
        .await;
    assert_eq!(response.status, StatusCode::OK);
    assert!(response.body.contains("That session has already ended."));
    let malformed = app
        .post("/settings/privacy", Some(&cookie), "intent=end&session=bad")
        .await;
    assert_eq!(malformed.status, StatusCode::NOT_FOUND);
    assert_eq!(
        app.auth
            .sessions(outsider, TokenHash::from([0; 32]))
            .await
            .unwrap()
            .len(),
        1
    );
}

/// Inviting is a panel that shows its link once, keeps it out of caches, and never offers itself to members.
#[sqlx::test(migrations = "../auth/migrations")]
async fn inviting_is_a_panel_that_shows_its_link_once(pool: PgPool) {
    const LINK: &str = "data-invite-link=\"\"";
    const INVITE: &str = "intent=invite&request=00000000-0000-0000-0000-000000000001&email=Grace%40Example.com&role=member";
    let app = app(pool);
    let ada = app.person("ada").await;
    let grace = app.person("grace").await;
    let lab = app.auth.create_workspace(ada, "Lab").await.unwrap().id;
    let panel: &str = &ws(lab, "/members?create=invite");
    let link_to_it = format!("href=\"{panel}\"");
    let token = app
        .auth
        .create_invite(ada, lab, Role::Member, None)
        .await
        .unwrap();
    app.auth.accept_invite(grace, &token).await.unwrap();
    let session = app.session(ada).await;

    let page = app.get(&ws(lab, "/members"), Some(&session)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(!page.body.contains("Invite people"), "no card for it");
    assert!(page.body.contains(&link_to_it), "a link opens it");
    assert!(!page.body.contains(PANEL), "closed until asked");

    let open = app.get(panel, Some(&session)).await;
    assert!(open.body.contains(PANEL));
    assert!(open.body.contains("name=\"intent\" value=\"invite\""));
    assert!(!open.body.contains(LINK));

    let made = app.post(panel, Some(&session), INVITE).await;
    assert_eq!(made.status, StatusCode::OK);
    assert!(made.body.contains(PANEL), "still open");
    assert!(made.body.contains(LINK), "the link, once");
    assert_eq!(
        made.cache_control(),
        Some(NO_STORE),
        "a bearer link is kept out of caches"
    );
    assert!(
        made.body
            .contains("Mail isn't set up here: send this link to grace@example.com yourself."),
        "named as stored, not as typed"
    );
    assert!(made.body.contains("Invitation created"));
    assert!(made.body.contains(">Done</a>"));
    assert!(!made.body.contains("id=\"invite-email\""));
    assert!(!made.body.contains("id=\"invite-role\""));
    assert!(!made.body.contains("name=\"intent\" value=\"invite\""));

    let replay = app.post(panel, Some(&session), INVITE).await;
    assert!(replay.body.contains("already created"));
    assert!(!replay.body.contains(LINK));
    assert_eq!(open_invites(&app.auth, ada, lab).await.len(), 1);

    let later = app.get(&ws(lab, "/members"), Some(&session)).await;
    assert!(!later.body.contains(LINK), "never again");
    assert!(later.body.contains("Pending invitations"));
    assert!(later.body.contains("Invitation to grace@example.com"));

    let refused = app
        .post(
            panel,
            Some(&session),
            "intent=invite&request=00000000-0000-0000-0000-000000000002&email=not-an-address&role=member",
        )
        .await;
    assert!(refused.body.contains(PANEL));
    assert_eq!(
        refused.body.matches("role=\"alert\"").count(),
        1,
        "said once, in the panel"
    );
    assert!(refused.body.contains("That is not an email address."));

    // The role picked comes back with the address, so fixing the address
    // alone never changes whom it makes an admin.
    let as_admin = app
        .post(
            panel,
            Some(&session),
            "intent=invite&request=00000000-0000-0000-0000-000000000003&email=not-an-address&role=admin",
        )
        .await;
    let role = between(&as_admin.body, "id=\"invite-role\"", "</select>");
    assert!(start_tag(role, "value=\"admin\"").contains("selected"));
    assert!(!start_tag(role, "value=\"member\"").contains("selected"));

    let member = app.session(grace).await;
    let theirs = app.get(panel, Some(&member)).await;
    assert!(!theirs.body.contains(PANEL), "a member may not invite");
    assert!(!theirs.body.contains(&link_to_it), "nor is offered it");
}

/// The mail goes to the address as stored, and the panel says whether it went, didn't, or may not have.
#[sqlx::test(migrations = "../auth/migrations")]
async fn an_invitation_is_mailed_as_stored_and_says_what_became_of_it(pool: PgPool) {
    let mail = Arc::new(Recording {
        sent_to: Mutex::default(),
        texts: Mutex::default(),
        outcomes: Mutex::new(vec![
            Ok(()),
            Err(MailError::Refused {
                reason: "it was refused",
                code: Some(550),
            }),
            Err(MailError::Uncertain {
                reason: "it timed out",
            }),
            Err(MailError::Misconfigured {
                reason: "its login was refused",
                code: Some(535),
            }),
        ]),
    });
    let app = App::with(
        auth(&pool),
        pool,
        Extras {
            mail: Some(Mailer::new(mail.clone())),
            ..Extras::default()
        },
    );
    let (_, lab, session) = app.lab_of_ada().await;
    for (request, typed, said) in [
        (1, "Grace%40Example.com", "Sent to grace@example.com."),
        (
            2,
            "lin%40example.com",
            "The mail didn't go: send this link to lin@example.com yourself.",
        ),
        (
            3,
            "kay%40example.com",
            "The mail to kay@example.com may not have gone",
        ),
        (
            4,
            "max%40example.com",
            "The mail didn't go: send this link to max@example.com yourself.",
        ),
    ] {
        let made = app
            .post(
                &ws(lab, "/members?create=invite"),
                Some(&session),
                &format!(
                    "intent=invite&request=00000000-0000-0000-0000-00000000000{request}&email={typed}&role=member"
                ),
            )
            .await;
        assert!(made.body.contains(said), "{said}");
    }
    assert_eq!(
        *mail.sent_to.lock().unwrap(),
        [
            "grace@example.com",
            "lin@example.com",
            "kay@example.com",
            "max@example.com"
        ]
    );
}

/// The rail leads with the workspace's dashboard, then its agents' pages and the pages that run it, each under its heading; Settings' own rail needs none.
/// The page being served, and only it, is marked current, whatever panel is open over it.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_rail_names_whose_pages_it_lists(pool: PgPool) {
    let app = app(pool);
    let (_, lab, session) = app.lab_of_ada().await;
    let rail = |body: &str| between(body, "aria-label=\"Main\"", "</nav>").to_owned();
    // The current row, its whole link: its handler's `=>` ends no tag here.
    let current = |rail: &str, path: &str| {
        assert_eq!(rail.matches("aria-current=\"page\"").count(), 1, "{path}");
        let at = rail.find("aria-current=\"page\"").unwrap();
        let open = rail[..at].rfind("<a ").unwrap();
        let row = &rail[open..at + rail[at..].find("</a>").unwrap()];
        assert!(row.contains(&format!("href=\"{path}\"")), "{path}: {row}");
    };
    for (asked, path) in [
        ("", ""),
        ("/members", "/members"),
        ("/memory", "/memory"),
        ("/machines", "/machines"),
        ("/members?create=invite", "/members"),
        ("/settings", "/settings"),
    ] {
        let (asked, path) = (ws(lab, asked), ws(lab, path));
        let page = app.get(&asked, Some(&session)).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        let rail = rail(&page.body);
        current(&rail, &path);
        let at = |what: &str| {
            rail.find(what)
                .unwrap_or_else(|| panic!("{path}: {what} in {rail}"))
        };
        let order = [
            at(&format!("href=\"{}\"", ws(lab, ""))),
            at(">Agents</p>"),
            at(&ws(lab, "/memory")),
            at(&ws(lab, "/evaluations")),
            at(&ws(lab, "/machines")),
            at(&ws(lab, "/clients")),
            at(">Manage</p>"),
            at(&ws(lab, "/members")),
            at(&ws(lab, "/settings")),
        ];
        assert!(order.is_sorted(), "{path}: {rail}");
        assert!(!rail.contains(">Workspace</p>"), "{path}");
        assert!(!rail.contains("/guard"), "{path}: {rail}");
    }
    let settings = app.get("/settings/account", Some(&session)).await;
    let rail = rail(&settings.body);
    let key = rail.find(r#"data-key="b""#).unwrap();
    let open = rail[..key].rfind("<a ").unwrap();
    let link = &rail[open..key + rail[key..].find("</a>").unwrap()];
    assert!(link.contains(r#"href="/""#), "{link}");
    assert!(link.contains(">Console</span>"), "{link}");
    assert!(rail.contains("Notifications"), "its own rail is there");
    current(&rail, "/settings/account");
    assert!(!rail.contains(">Agents</p>") && !rail.contains(">Manage</p>"));
}

/// The Settings row is its owner's and admins', as the page is: a member has
/// neither.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_settings_row_is_its_owners_and_admins(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Lab").await;
    let settings = ws(world.workspace_id, "/settings");
    let link = format!(r#"href="{settings}""#);
    let rail_for = async |cookie: &str| {
        let page = app.get(&ws(world.workspace_id, ""), Some(cookie)).await;
        between(&page.body, "aria-label=\"Main\"", "</nav>").to_owned()
    };
    assert!(rail_for(&world.owner_cookie).await.contains(&link));
    let rail = rail_for(&world.member_cookie).await;
    assert!(!rail.contains(&link), "{rail}");
    assert_eq!(
        app.get(&settings, Some(&world.member_cookie)).await.status,
        StatusCode::NOT_FOUND
    );
}

/// The account menu's Appearance row opens the look's switches, the theme's
/// and the corners', the only ones on a console page, with the saved choices
/// pressed; the sidebar holds none.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_account_menu_holds_the_look_switches(pool: PgPool) {
    let app = app(pool);
    let (_, lab, session) = app.lab_of_ada().await;
    let saved = format!("{session}; telmoni_theme=dark; telmoni_corners=sharp");
    let console = app.get(&ws(lab, ""), Some(&saved)).await;
    assert_eq!(console.status, StatusCode::OK);
    let sidebar = between(&console.body, r#"id="console-sidebar""#, "</aside>");
    assert!(!sidebar.contains("data-preference"));
    let menu = between(&console.body, r#"id="account-menu""#, "Sign out");
    assert!(menu.contains(r#"popovertarget="appearance-menu""#));
    let submenu = menu.split_once(r#"id="appearance-menu""#).unwrap().1;
    for (field, value, pressed) in [
        ("theme", "system", false),
        ("theme", "light", false),
        ("theme", "dark", true),
        ("corners", "rounded", false),
        ("corners", "sharp", true),
    ] {
        let form = between(submenu, &format!(r#"data-preference="{field}""#), "</form>");
        let button = form
            .split("<button")
            .find(|button| button.contains(&format!(r#"value="{value}""#)))
            .unwrap_or_else(|| panic!("no {value} {field} in the submenu"));
        assert!(
            button.contains(&format!(r#"aria-pressed="{pressed}""#)),
            "{field} {value}"
        );
    }
    for field in ["theme", "corners"] {
        let form = format!(r#"data-preference="{field}""#);
        assert_eq!(console.body.matches(&form).count(), 1, "{field}");
    }
}

/// The account menu's Home page link opens the splash, still signed in.
#[sqlx::test(migrations = "../auth/migrations")]
async fn account_menu_home_opens_the_splash_without_ending_the_session(pool: PgPool) {
    let app = app(pool);
    let (ada, lab, session) = app.lab_of_ada().await;
    let console = app.get(&ws(lab, ""), Some(&session)).await;
    assert_eq!(console.status, StatusCode::OK);
    let home = between(&console.body, "id=\"account-menu\"", "Home page")
        .rsplit("<a ")
        .next()
        .unwrap();
    let href = between(home, "href=\"", "\"");
    let splash = app.get(href, Some(&session)).await;
    assert_eq!(splash.status, StatusCode::OK);
    assert!(splash.location().is_none());
    assert!(splash.body.contains("theme-paper"));
    assert!(!splash.body.contains("id=\"console-main\""));
    let hero = between(&splash.body, "<main", "</main>");
    assert!(start_tag(hero, ">Open console</a>").contains(r#"href="/""#));
    let header = between(&splash.body, "<header", "</header>");
    assert_eq!(header.matches("aria-label=\"Primary\"").count(), 2);
    for navigation in header.split("aria-label=\"Primary\"").skip(1) {
        let navigation = navigation.split("</nav>").next().unwrap();
        assert!(navigation.contains("Console"));
        assert!(navigation.contains(r#"href="/""#));
        let sign_out = between(navigation, "<form ", "</form>");
        assert!(sign_out.contains(r#"method="post""#));
        assert!(sign_out.contains(r#"action="/auth/logout""#));
        assert!(sign_out.contains("Sign out"));
        assert!(!navigation.contains(r#"href="/auth/login""#));
        assert!(!navigation.contains(r#"href="/auth/signup""#));
    }
    assert!(
        splash
            .cookies()
            .all(|cookie| !cookie.starts_with("__Host-telmoni_session="))
    );
    let landed = app.get("/", Some(&session)).await;
    assert_eq!(
        landed.location(),
        Some(ws(app.default_workspace(ada).await.id, "").as_str()),
        "the workspace made with the account"
    );
    let logout = app.post("/auth/logout", Some(&session), "").await;
    assert_eq!(logout.status, StatusCode::SEE_OTHER);
    assert_eq!(logout.location(), Some("/"));
    let signed_out = app.get(href, Some(&session)).await;
    assert_eq!(signed_out.status, StatusCode::OK);
    let header = between(&signed_out.body, "<header", "</header>");
    assert_eq!(header.matches("aria-label=\"Primary\"").count(), 2);
    for navigation in header.split("aria-label=\"Primary\"").skip(1) {
        let navigation = navigation.split("</nav>").next().unwrap();
        assert!(!navigation.contains("Console"));
        assert!(!navigation.contains("Sign out"));
        assert!(!navigation.contains(r#"action="/auth/logout""#));
        assert!(navigation.contains(r#"href="/auth/login""#));
        assert!(navigation.contains(r#"href="/auth/signup""#));
    }
}

/// The splash, asked for, makes no workspace for a signed-in person who has none.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_splash_provisions_nothing(pool: PgPool) {
    let app = app(pool);
    let grace = app.person("grace").await;
    let session = app.session(grace).await;
    let splash = app.get("/?splash=true", Some(&session)).await;
    assert_eq!(splash.status, StatusCode::OK);
    assert!(splash.location().is_none());
    let workspaces: i64 = sqlx::query_scalar("SELECT count(*) FROM workspaces")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(workspaces, 0);
}

/// A visitor can still read the public splash when their session cannot be checked.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_public_splash_survives_a_failed_session_lookup(pool: PgPool) {
    let app = app(pool.clone());
    let person = app.person("visitor").await;
    let session = app.session(person).await;
    pool.close().await;
    let splash = app.get("/?splash=true", Some(&session)).await;
    assert_eq!(splash.status, StatusCode::OK);
    let hero = between(&splash.body, "<main", "</main>");
    assert!(start_tag(hero, ">Create an account</a>").contains(r#"href="/auth/signup""#));
}

/// Sign-in and sign-up open the provider's matching screens, and a signed-in person may sign in again.
#[sqlx::test(migrations = "../auth/migrations")]
async fn sign_up_opens_the_providers_sign_up_screen(pool: PgPool) {
    let app = app_signing_in(pool, Arc::new(Screens));
    for (path, screen) in [("/auth/login", "SignIn"), ("/auth/signup", "SignUp")] {
        let reply = app.get(path, None).await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{path}");
        let location = reply.location().unwrap();
        assert!(
            location.ends_with(&format!("&screen={screen}")),
            "{path} went to {location}"
        );
    }
    assert!(
        app.get("/auth/signup?email=ada%40example.com", None)
            .await
            .location()
            .unwrap()
            .ends_with("&email=ada@example.com")
    );
    assert!(
        !app.get("/auth/signup?email=invalid", None)
            .await
            .location()
            .unwrap()
            .contains("&email=")
    );
    assert!(
        !app.get("/auth/login?email=ada%40example.com", None)
            .await
            .location()
            .unwrap()
            .contains("&email=")
    );
    // Signed in, a sign-in comes straight back, unless it is asked for again:
    // the session warning's way to a fresh session before this one ends.
    let session = app.session(app.person("renewing").await).await;
    let back = app
        .get("/auth/login?return_to=%2Fnew", Some(&session))
        .await;
    assert_eq!(back.location(), Some("/new"));
    let again = app
        .get("/auth/login?return_to=%2Fnew&again=true", Some(&session))
        .await;
    assert_eq!(again.status, StatusCode::SEE_OTHER);
    assert!(
        again.location().unwrap().ends_with("&screen=SignIn"),
        "on to the provider"
    );
    let console = app.get("/new", Some(&session)).await.body;
    assert!(
        console.contains("href=\"/auth/login?return_to=%2Fnew&amp;again=true\""),
        "the warning's link signs in again"
    );
}

/// Sign-in and sign-up share one limit, and a signed-in person skips the provider.
#[sqlx::test(migrations = "../auth/migrations")]
async fn sign_in_entry_limits_are_shared_and_signed_in_people_skip_the_provider(pool: PgPool) {
    let replica = app_signing_in(pool.clone(), Arc::new(Screens));
    let app = app_signing_in(pool, Arc::new(Screens));
    for i in 0..60 {
        let path = if i % 2 == 0 {
            "/auth/login"
        } else {
            "/auth/signup"
        };
        let reply = app.get(path, None).await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER);
        assert_eq!(reply.cache_control(), Some(NO_STORE));
    }
    let limited = replica.get("/auth/signup", None).await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(
        limited
            .header("retry-after")
            .unwrap()
            .parse::<u8>()
            .unwrap()
            <= 60
    );
    let who = app.person("returning").await;
    let session = app.session(who).await;
    for path in [
        "/auth/signup?return_to=%2Fnew",
        "/auth/login?return_to=%2Fnew",
    ] {
        assert_eq!(app.get(path, Some(&session)).await.location(), Some("/new"));
    }
    assert_eq!(
        app.get("/auth/signup?return_to=%2F%2Fevil.test", Some(&session))
            .await
            .location(),
        Some("/")
    );
    assert_eq!(
        app.get("/auth/callback?code=stale&state=stale", Some(&session))
            .await
            .location(),
        Some("/")
    );
    let state = app
        .auth
        .begin_login(Screen::SignIn, None)
        .await
        .unwrap()
        .state;
    let cookie = format!("{session}; telmoni_login={state}:%2Fsettings%2Fnotifications");
    assert_eq!(
        app.get(
            &format!("/auth/callback?error=access_denied&state={state}"),
            Some(&cookie)
        )
        .await
        .location(),
        Some("/settings/notifications")
    );
    assert!(
        app.auth.workspaces(who).await.unwrap().is_empty(),
        "entry redirects do not initialize the console"
    );
}

/// Without a provider, sign-in says to try again in a minute.
#[sqlx::test(migrations = "../auth/migrations")]
async fn unavailable_sign_in_has_a_retry_response(pool: PgPool) {
    let app = app(pool);
    let reply = app.get("/auth/signup", None).await;
    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(reply.header("retry-after"), Some("60"));
}

/// Settings → Workspaces lists each workspace the person belongs to with their role; anyone but its owner leaves from there and comes back to it, and the switcher links to it.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_workspaces_page_lists_every_membership_and_lets_a_member_leave(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Lab").await;
    let lab = world.workspace_id;
    let tag = format!("data-workspace=\"{lab}\"");
    let row = |body: &str| between(body, &tag, "</li>").to_owned();
    let settings = ws(lab, "/settings");
    let leave = format!("intent=leave&workspace={lab}");
    let page = app
        .get("/settings/workspaces", Some(&world.member_cookie))
        .await;
    assert_eq!(page.status, StatusCode::OK);
    let theirs = row(&page.body);
    assert!(
        theirs.contains("data-role=\"member\"") && theirs.contains("Leave"),
        "{theirs}"
    );
    // Its id is shown, as the CLI takes it, and is what Leave sends.
    assert!(
        theirs.contains(&format!(">{lab}</code>"))
            && theirs.contains(&format!(r#"name="workspace" value="{lab}""#)),
        "{theirs}"
    );
    assert!(!theirs.contains(&settings), "{theirs}");
    let owners = app
        .get("/settings/workspaces", Some(&world.owner_cookie))
        .await;
    let owned = row(&owners.body);
    assert!(
        owned.contains("data-role=\"owner\"")
            && owned.contains(&settings)
            && !owned.contains("Leave"),
        "{owned}"
    );
    let refused = app
        .post("/settings/workspaces", Some(&world.owner_cookie), &leave)
        .await;
    assert!(
        refused.body.contains("The owner cannot leave"),
        "{}",
        refused.body
    );
    let left = app
        .post("/settings/workspaces", Some(&world.member_cookie), &leave)
        .await;
    assert_eq!(left.status, StatusCode::SEE_OTHER);
    assert_eq!(left.location(), Some("/settings/workspaces"));
    let after = app
        .get("/settings/workspaces", Some(&world.member_cookie))
        .await;
    assert!(!after.body.contains(&tag));
    let console = app.get(&ws(lab, ""), Some(&world.owner_cookie)).await;
    // On a workspace's page the switcher is the one way there.
    assert!(
        console.body.contains("Manage workspaces")
            && console.body.contains("href=\"/settings/workspaces\"")
    );
    let switcher = between(&console.body, r#"id="workspace-menu""#, "Manage workspaces");
    assert!(
        switcher.contains(&format!(r#"href="{}""#, ws(lab, ""))),
        "{switcher}"
    );
}

/// The agents' pages are any member's and say when they hold nothing: Memory
/// and Evaluations that nothing was shared yet, Machines how to sign one in,
/// Clients that it is not built; a stranger is not told the workspace exists,
/// and there is no Guard page.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_agents_pages_are_every_members_and_hold_nothing_yet(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Lab").await;
    let stranger = app.person("stranger").await;
    let stranger = app.session(stranger).await;
    for (page, title, empty) in [
        ("/memory", "Memory", "No memories yet."),
        ("/evaluations", "Evaluations", "No evaluations yet."),
        (
            "/machines",
            "Machines",
            "No machines signed in. Run <code>telmoni login --endpoint http://127.0.0.1:3000/</code>",
        ),
        ("/clients", "Clients", "Nothing here yet."),
    ] {
        let path = ws(world.workspace_id, page);
        let page = app.get(&path, Some(&world.member_cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        assert!(page.body.contains(&format!(">{title}</h1>")), "{path}");
        assert!(page.body.contains(empty), "{path}");
        assert_eq!(
            page.body.contains("This page will hold"),
            empty == "Nothing here yet.",
            "{path}"
        );
        let hidden = app.get(&path, Some(&stranger)).await;
        assert_workspace_missing(&hidden, &path);
    }
    let guard = ws(world.workspace_id, "/guard");
    let page = app.get(&guard, Some(&world.member_cookie)).await;
    assert_eq!(page.status, StatusCode::NOT_FOUND, "{guard}");
}

/// Each console page's title names it and where it is, and keeps it out of search engines.
#[sqlx::test(migrations = "../auth/migrations")]
async fn pages_are_titled_by_what_they_show(pool: PgPool) {
    let app = app(pool);
    let (_, lab, ada) = app.lab_of_ada().await;
    for (path, title) in [
        ("/new".to_owned(), "Create a workspace · Telmoni"),
        (ws(lab, ""), "Lab · Telmoni"),
        (ws(lab, "/memory"), "Memory · Lab · Telmoni"),
        (ws(lab, "/evaluations"), "Evaluations · Lab · Telmoni"),
        (ws(lab, "/machines"), "Machines · Lab · Telmoni"),
        (ws(lab, "/clients"), "Clients · Lab · Telmoni"),
        (ws(lab, "/members"), "Members · Lab · Telmoni"),
        (ws(lab, "/audit-log"), "Audit log · Lab · Telmoni"),
        (ws(lab, "/usage"), "Usage · Lab · Telmoni"),
        (ws(lab, "/settings"), "Settings · Lab · Telmoni"),
    ] {
        let body = app.get(&path, Some(&ada)).await.body;
        assert!(body.contains(&format!("<title>{title}</title>")), "{path}");
        assert!(
            body.contains("noindex"),
            "{path}: console pages stay out of search engines"
        );
    }
}

/// A refused form comes back in place, with what was typed in it.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_refused_form_comes_back_in_place_with_what_was_typed(pool: PgPool) {
    let app = app(pool);
    let founder = app.person("ada").await;
    let ada = app.session(founder).await;
    let typed = "x".repeat(MAX_LEN + 1);
    let reply = app
        .post(
            "/new",
            Some(&ada),
            &format!("name={typed}&request={}", Uuid::now_v7()),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "re-rendered, not redirected");
    assert!(
        reply
            .body
            .contains(&format!("A name may be at most {MAX_LEN} characters."))
    );
    assert!(
        reply.body.contains(&format!("value=\"{typed}\"")),
        "the field keeps its value"
    );

    let form = format!("name=Acme&request={}", Uuid::now_v7());
    let made = app.post("/new", Some(&ada), &form).await;
    assert_eq!(made.status, StatusCode::SEE_OTHER);
    let acme = app
        .auth
        .workspaces(founder)
        .await
        .unwrap()
        .into_iter()
        .find(|w| w.name == "Acme")
        .unwrap()
        .id;
    assert_eq!(made.location(), Some(ws(acme, "").as_str()));
    // The same form sent again founds nothing more, and goes to what it founded.
    let again = app.post("/new", Some(&ada), &form).await;
    assert_eq!(again.location(), Some(ws(acme, "").as_str()));
    let workspaces = app.auth.workspaces(founder).await.unwrap();
    assert_eq!(workspaces.iter().filter(|w| w.name == "Acme").count(), 1);
}

/// Every answer names its own request once, a refused form shown again included.
#[sqlx::test(migrations = "../auth/migrations")]
async fn every_answer_names_its_request_once(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    let ada = app.session(ada).await;
    let page = app.get("/docs", None).await;
    let refused = app
        .post(
            "/new",
            Some(&ada),
            &format!(
                "name={}&request={}",
                "x".repeat(MAX_LEN + 1),
                Uuid::now_v7()
            ),
        )
        .await;
    assert!(
        refused
            .body
            .contains(&format!("A name may be at most {MAX_LEN} characters."))
    );
    let missing = app.get("/acme/x.y", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let mut ids = Vec::new();
    for (what, reply) in [
        ("a page", &page),
        ("a refused form", &refused),
        ("a 404", &missing),
    ] {
        let named: Vec<_> = reply
            .headers
            .get_all("x-request-id")
            .iter()
            .map(|id| id.to_str().unwrap().to_owned())
            .collect();
        assert_eq!(named.len(), 1, "{what}: {named:?}");
        assert!(Uuid::parse_str(&named[0]).is_ok(), "{what}: {named:?}");
        ids.extend(named);
    }
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 3, "an id of its own for each request");
}

/// A member's forged rename finds no settings page, and changes nothing.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_members_forged_rename_finds_nothing(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Lab").await;
    let path: &str = &ws(world.workspace_id, "/settings");
    let reply = app
        .post(path, Some(&world.member_cookie), "intent=rename&name=Mine")
        .await;
    assert_workspace_missing(&reply, path);
    assert_eq!(
        app.auth
            .workspace(world.owner, world.workspace_id)
            .await
            .unwrap()
            .name,
        "Lab"
    );
}

/// A form with an unknown intent, a malformed value or a missing field is a bad request.
#[sqlx::test(migrations = "../auth/migrations")]
async fn an_unknown_action_does_not_parse(pool: PgPool) {
    let app = app(pool);
    let (_, lab, ada) = app.lab_of_ada().await;
    assert_eq!(
        app.post(&ws(lab, "/members"), Some(&ada), "intent=explode")
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.post(
            &ws(lab, "/members"),
            Some(&ada),
            "intent=role&person=not-a-uuid&role=admin"
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.post(&ws(lab, "/settings"), Some(&ada), "intent=rename")
            .await
            .status,
        StatusCode::BAD_REQUEST,
        "a field missing"
    );
}

/// Signing out is a POST: a link's GET only asks, and ends nothing.
#[sqlx::test(migrations = "../auth/migrations")]
async fn sign_out_is_post_only(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    let cookie = app.session(ada).await;
    let page = app.get("/auth/logout", Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK, "a GET only asks");
    assert!(page.body.contains("Sign out?"));
    assert!(!page.cookies().any(|c| c.contains("telmoni_session=;")));
    assert_eq!(
        app.get("/new", Some(&cookie)).await.status,
        StatusCode::OK,
        "still signed in after the GET"
    );
    assert_eq!(
        app.get("/auth/logout", None).await.location(),
        Some("/"),
        "nobody to sign out"
    );
    let malformed = app
        .post("/auth/logout", Some("__Host-telmoni_session=malformed"), "")
        .await;
    assert_eq!(malformed.status, StatusCode::SEE_OTHER);
    assert!(
        malformed
            .cookies()
            .any(|c| c.starts_with("__Host-telmoni_session=;"))
    );
}

/// A sign-out the database cannot record keeps the cookie, so it can be tried again.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_failed_sign_out_keeps_the_cookie(pool: PgPool) {
    let app = app(pool.clone());
    let ada = app.person("ada").await;
    let cookie = app.session(ada).await;
    pool.close().await;
    let out = app.post("/auth/logout", Some(&cookie), "").await;
    assert_eq!(out.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        !out.cookies().any(|c| c.contains("telmoni_session")),
        "the cookie stays for another try"
    );
}

/// Preferences are saved in cookies, rendered on the server, and never send anyone off the site.
#[sqlx::test(migrations = "../auth/migrations")]
async fn preferences_are_saved_and_never_redirect_off_site(pool: PgPool) {
    let app = app(pool);
    let reply = app
        .post("/preferences", None, "theme=dark&return_to=%2Fnew")
        .await;
    assert_eq!(
        (reply.status, reply.location()),
        (StatusCode::SEE_OTHER, Some("/new"))
    );
    assert!(reply.cookie("telmoni_theme") == Some("telmoni_theme=dark"));
    for evil in [
        "%2F%2Fevil.example",
        "https%3A%2F%2Fevil.example",
        "%2F%5Cevil.example",
    ] {
        let reply = app
            .post(
                "/preferences",
                None,
                &format!("corners=sharp&return_to={evil}"),
            )
            .await;
        assert_eq!(reply.location(), Some("/"), "{evil}");
    }
    let dark = app
        .get("/", Some("telmoni_theme=dark; telmoni_corners=sharp"))
        .await;
    assert!(
        dark.body.contains(r#"class="font-sans dark theme-sharp""#),
        "rendered on the server"
    );
}

/// The browser procedure persists a supported preference and refuses an unknown choice.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_preference_procedure_saves_only_offered_choices(pool: PgPool) {
    let app = app(pool);
    for (args, status, cookie) in [
        (
            r#"["theme","dark"]"#,
            StatusCode::OK,
            Some("telmoni_theme=dark"),
        ),
        (r#"["theme","invalid"]"#, StatusCode::BAD_REQUEST, None),
    ] {
        let reply = app
            .send(
                "POST",
                "/preferences/remember",
                &[("origin", BASE)],
                Some(("application/json", args)),
            )
            .await;
        assert_eq!(reply.status, status);
        assert_eq!(reply.cookie("telmoni_theme"), cookie);
    }
}

/// A form posted from another site is refused.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_cross_site_post_is_refused(pool: PgPool) {
    let app = app(pool);
    let reply = app
        .post_from("https://evil.example", "/preferences", None, "theme=dark")
        .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}

/// A callback this browser did not start is refused, and the refusal says why.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_callback_this_browser_did_not_start_is_refused(pool: PgPool) {
    let app = app(pool);
    let reply = app.get("/auth/callback?code=x&state=anything", None).await;
    assert_eq!(reply.location(), Some("/auth/login?return_to=%2F"));
    let reply = app
        .get(
            "/auth/callback?code=x&state=anything",
            Some("telmoni_login=different"),
        )
        .await;
    assert_eq!(reply.location(), Some("/auth/refused"));
    let flash = reply.cookie("telmoni_flash").unwrap();
    let page = app.get("/auth/refused", Some(flash)).await;
    assert!(page.body.contains("not started in this browser"));
}

/// Callbacks count across servers only when a browser presents an attempt and a code.
#[sqlx::test(migrations = "../auth/migrations")]
async fn callback_limits_follow_the_network_across_servers(pool: PgPool) {
    let first = app(pool.clone());
    let second = app(pool);
    let path = "/auth/callback?code=x&state=anything";
    let cookie = Some("telmoni_login=different");
    assert_eq!(
        first.get(path, None).await.location(),
        Some("/auth/login?return_to=%2F")
    );
    for _ in 0..30 {
        assert_eq!(
            first.get(path, cookie).await.location(),
            Some("/auth/refused")
        );
    }
    let limited = second.get(path, cookie).await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.cache_control(), Some(NO_STORE));
    assert!(matches!(
        limited.header("retry-after").unwrap().parse::<u8>(),
        Ok(1..=60)
    ));
    let cancelled = second
        .get("/auth/callback?error=access_denied&state=anything", cookie)
        .await;
    assert_eq!(cancelled.location(), Some("/auth/refused"));
}

/// An unavailable limit cannot allow a sign-in or turn the CLI's answer into HTML.
#[sqlx::test(migrations = "../auth/migrations")]
async fn sign_in_stops_if_the_shared_window_cannot_be_checked(pool: PgPool) {
    let app = app_signing_in(pool, Arc::new(Screens));
    sqlx::query(
        "REVOKE EXECUTE ON FUNCTION app.sign_in_retry_after(text, integer) FROM telmoni_app",
    )
    .execute(&app.pool)
    .await
    .unwrap();
    let browser = app.get("/auth/login", None).await;
    assert_eq!(browser.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(browser.cache_control(), Some(NO_STORE));
    assert!(browser.cookie("telmoni_login").is_none());
    let device = app.send("POST", "/cli/v1/device", &[], None).await;
    assert_eq!(device.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(cli_headers(&device));
    assert_eq!(device.body, refusal("The request could not be completed."));
}

/// Sign out of all devices leaves through this browser's provider sign-out, and says when the provider left the others unconfirmed.
#[sqlx::test(migrations = "../auth/migrations")]
async fn signing_out_everywhere_goes_through_the_provider_and_says_what_it_could_not_end(
    pool: PgPool,
) {
    let app = app_signing_in(pool, Arc::new(SigningUp));
    let person = app.person("owner").await;
    for (current, leaves_to) in [
        (Some("remote-current"), "https://provider.test/logout"),
        (None, "/"),
    ] {
        let cookie = app.session_through(person, current).await;
        app.session_through(person, Some("remote-elsewhere")).await;
        let reply = app
            .post("/settings/privacy", Some(&cookie), "intent=end_all")
            .await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER);
        assert_eq!(reply.location(), Some(leaves_to));
        assert!(
            reply.flashed(
                "The Telmoni sessions ended, but the identity provider could not confirm sign-out. Sign out at your identity provider too."
            ),
            "{leaves_to}"
        );
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(left, 0, "{leaves_to}");
    }
}

/// Deleting an account signs out at the provider that signed this session in.
#[sqlx::test(migrations = "../auth/migrations")]
async fn account_deletion_redirects_through_the_current_provider(pool: PgPool) {
    let app = app_signing_in(pool, Arc::new(SigningUp));
    let person = app.person("owner").await;
    let cookie = app.session_through(person, Some("remote-fixture")).await;
    let refused = app
        .post(
            "/settings/privacy",
            Some(&cookie),
            "intent=delete&confirm=wrong",
        )
        .await;
    assert_eq!(refused.status, StatusCode::OK);
    assert!(refused.body.contains("Type delete to confirm."));
    assert!(
        refused
            .body
            .contains(r#"aria-label="Type delete to confirm""#)
    );
    assert!(refused.body.contains(r#"placeholder="delete""#));
    let reply = app
        .post(
            "/settings/privacy",
            Some(&cookie),
            "intent=delete&confirm=delete",
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(reply.location(), Some("https://provider.test/logout"));
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM persons WHERE id = $1)")
        .bind(person.0)
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert!(!exists);
}

/// Where mail goes, the page mails a code to the verified address and deletes
/// the account only with it; a wrong code is refused and never written back.
#[sqlx::test(migrations = "../auth/migrations")]
async fn account_deletion_asks_for_the_code_it_mailed(pool: PgPool) {
    use telmoni_auth::service::DeletionCodes;
    let mail = Arc::new(Recording {
        sent_to: Mutex::default(),
        texts: Mutex::default(),
        outcomes: Mutex::new(vec![
            Err(MailError::Uncertain {
                reason: "it timed out",
            }),
            Ok(()),
        ]),
    });
    let app = App::with(
        auth(&pool).with_deletion_codes(DeletionCodes::WhenVerified),
        pool,
        Extras {
            mail: Some(Mailer::new(mail.clone())),
            ..Extras::default()
        },
    );
    let person = app.person("owner").await;
    let cookie = app.session(person).await;
    let page = app.get("/settings/privacy", Some(&cookie)).await;
    assert!(page.body.contains("we email a code to"));
    assert!(page.body.contains("owner@example.com"));
    assert!(page.body.contains("Email me a code"));
    assert!(
        !page.body.contains("Delete account"),
        "no phrase before a code"
    );

    // A send that may not have gone says so; the next waits a minute.
    let unsure = app
        .post("/settings/privacy", Some(&cookie), "intent=send_code")
        .await;
    assert_eq!(unsure.status, StatusCode::OK);
    assert!(
        unsure
            .body
            .contains("We could not confirm the code was sent.")
    );
    sqlx::query("UPDATE deletion_codes SET sent_at = sent_at - interval '2 minutes'")
        .execute(&app.pool)
        .await
        .unwrap();
    let sent = app
        .post("/settings/privacy", Some(&cookie), "intent=send_code")
        .await;
    assert_eq!(sent.status, StatusCode::SEE_OTHER);
    assert!(sent.flashed("We emailed you a code. It works for 15 minutes."));
    assert_eq!(
        *mail.sent_to.lock().unwrap(),
        ["owner@example.com", "owner@example.com"]
    );
    let text = mail.texts.lock().unwrap().last().unwrap().clone();
    let code: String = text.split_once(" is ").unwrap().1.chars().take(6).collect();
    assert!(code.bytes().all(|b| b.is_ascii_digit()), "{text}");

    let page = app.get("/settings/privacy", Some(&cookie)).await;
    assert!(page.body.contains("Send a new code"));
    assert!(page.body.contains(r#"autocomplete="one-time-code""#));
    let wrong = if code == "000000" { "111111" } else { "000000" };
    let refused = app
        .post(
            "/settings/privacy",
            Some(&cookie),
            &format!("intent=delete&confirm=delete&code={wrong}"),
        )
        .await;
    assert_eq!(refused.status, StatusCode::OK);
    assert!(
        refused
            .body
            .contains("That code is not the one we emailed.")
    );
    assert!(
        !refused.body.contains(wrong),
        "the code is never shown again"
    );
    assert!(
        refused.body.contains(r#"value="delete""#),
        "the phrase is kept"
    );

    let deleted = app
        .post(
            "/settings/privacy",
            Some(&cookie),
            &format!("intent=delete&confirm=delete&code={code}"),
        )
        .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM persons WHERE id = $1)")
        .bind(person.0)
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert!(!exists);
}

/// A sign-up's callback provisions one workspace, opens its console, and keeps where it was going.
#[sqlx::test(migrations = "../auth/migrations")]
async fn signup_callback_opens_the_provisioned_console_and_preserves_destinations(pool: PgPool) {
    let app = app_signing_in(pool, Arc::new(SigningUp));
    for (destination, expected) in [
        (None, "/"),
        (Some("/new"), "/new"),
        (Some("/invite/example-token"), "/invite/example-token"),
        (Some("//evil.example"), "/"),
    ] {
        let entry = destination.map_or_else(
            || "/auth/signup".to_owned(),
            |to| format!("/auth/signup?return_to={}", to.replace('/', "%2F")),
        );
        let (state, cookie) = begun(&app.get(&entry, None).await);
        let callback = format!("/auth/callback?code=success&state={state}");
        let reply = app.get(&callback, Some(&cookie)).await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER);
        assert_eq!(reply.location(), Some(expected));
        assert!(
            reply.cookies().any(|cookie| {
                cookie.starts_with("telmoni_login=;")
                    && cookie.split("; ").any(|field| field == "Path=/auth")
                    && cookie.split("; ").any(|field| field == "Max-Age=0")
            }),
            "the callback must expire the browser's attempt cookie"
        );
        let session = reply
            .cookies()
            .find(|c| c.starts_with("__Host-telmoni_session="))
            .unwrap();
        assert!(session.contains("HttpOnly"));
        let session = session.split(';').next().unwrap();
        let home = app.get("/", Some(session)).await;
        let (id, name): (Uuid, String) = sqlx::query_as("SELECT id, name FROM workspaces")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        let provisioned = ws(WorkspaceId(id), "");
        assert_eq!(home.location(), Some(provisioned.as_str()));
        let console = app.get(&provisioned, Some(session)).await;
        assert_eq!(console.status, StatusCode::OK);
        assert!(
            console
                .body
                .contains(&format!("<title>{name} · Telmoni</title>"))
        );
        assert_eq!(app.get("/new", Some(session)).await.status, StatusCode::OK);
        let replay = app.get(&callback, Some(&cookie)).await;
        assert_eq!(replay.location(), Some("/auth/refused"));
    }
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM workspaces),
                (SELECT count(*) FROM workspaces WHERE is_default),
                (SELECT count(*) FROM workspace_members WHERE role = 'owner')",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 1, 1));
    let actions: Vec<String> =
        sqlx::query_scalar("SELECT action FROM audit_events ORDER BY action")
            .fetch_all(&app.pool)
            .await
            .unwrap();
    assert_eq!(actions, ["member.created", "workspace.created"]);
}

/// The sign-in a reply began: the `state` its provider address names, and
/// the attempt cookie the browser was handed.
fn begun(reply: &Reply) -> (String, String) {
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let state = reply
        .location()
        .and_then(|url| url.split_once("state="))
        .map(|(_, rest)| rest.split('&').next().unwrap().to_owned())
        .expect("a provider address naming the state");
    let cookie = reply.cookie("telmoni_login").expect("an attempt cookie");
    assert!(
        reply.cookies().any(|whole| whole.starts_with(cookie)
            && whole.contains("HttpOnly")
            && whole.split("; ").any(|part| part == "Max-Age=600")),
        "the attempt cookie is the server's alone and lasts ten minutes"
    );
    (state, cookie.to_owned())
}

/// A signed-out invitee comes back to their invitation from the attempt
/// cookie of the browser that began the sign-in, on success and cancellation;
/// the stored attempt never holds the token, and no other cookie redirects.
#[sqlx::test(migrations = "../auth/migrations")]
async fn an_invitation_destination_stays_in_the_browser_that_began_the_sign_in(pool: PgPool) {
    let app = app_signing_in(pool, Arc::new(SigningUp));
    let owner = app.person("owner").await;
    let workspace = app.auth.create_workspace(owner, "Owner").await.unwrap();
    let token = app
        .auth
        .create_invite(owner, workspace.id, Role::Member, None)
        .await
        .unwrap();
    let invitation = format!("/invite/{token}");
    let stored = async || -> (i64, String) {
        sqlx::query_as(
            "SELECT count(*), coalesce(string_agg(row_to_json(a)::text, ' '), '')
             FROM login_attempts a",
        )
        .fetch_one(&app.pool)
        .await
        .unwrap()
    };

    // Signed out, the invitation sends the browser to sign in and back.
    let entry = app.get(&invitation, None).await;
    let entry = entry.location().expect("on to sign-in").to_owned();
    assert!(entry.starts_with("/auth/login?return_to="), "{entry}");
    let (state, cookie) = begun(&app.get(&entry, None).await);
    let (attempts, rows) = stored().await;
    assert_eq!(attempts, 1);
    assert!(rows.contains(&state), "the attempt is stored by its state");
    assert!(!rows.contains(&token), "the token reached the database");
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns
         WHERE table_name = 'login_attempts' ORDER BY column_name",
    )
    .fetch_all(&app.pool)
    .await
    .unwrap();
    assert_eq!(columns, ["expires_at", "nonce", "pkce_verifier", "state"]);

    // No attempt cookie: nothing is exchanged, and nothing names the invitation.
    let callback = format!("/auth/callback?code=success&state={state}");
    let missing = app.get(&callback, None).await;
    assert_eq!(missing.location(), Some("/auth/login?return_to=%2F"));
    assert_eq!(missing.cookie("__Host-telmoni_session"), None);

    // Another attempt's cookie, even one forged to name the invitation, is
    // refused before the attempt is spent.
    let (other, other_cookie) = begun(&app.get("/auth/login", None).await);
    let forged = format!("telmoni_login={other}:{}", invitation.replace('/', "%2F"));
    for mismatched in [other_cookie.as_str(), forged.as_str()] {
        let refused = app.get(&callback, Some(mismatched)).await;
        assert_eq!(refused.location(), Some("/auth/refused"), "{mismatched}");
        assert_eq!(refused.cookie("__Host-telmoni_session"), None);
    }
    assert_eq!(stored().await.0, 2, "a refused callback spends no attempt");

    // The browser that began it finishes it, once, and lands on the invitation.
    let signed_in = app.get(&callback, Some(&cookie)).await;
    assert_eq!(signed_in.location(), Some(invitation.as_str()));
    let session = signed_in
        .cookie("__Host-telmoni_session")
        .expect("a session")
        .to_owned();
    assert_eq!(
        app.get(&invitation, Some(&session)).await.status,
        StatusCode::OK
    );
    assert_eq!(
        app.get(&callback, Some(&cookie)).await.location(),
        Some("/auth/refused"),
        "an attempt is spent once"
    );

    // A matching cookie whose destination leaves the site names nowhere.
    let (state, _) = begun(&app.get("/auth/login", None).await);
    let leaving = format!("telmoni_login={state}:%2F%2Fevil.example");
    let landed = app
        .get(
            &format!("/auth/callback?code=success&state={state}"),
            Some(&leaving),
        )
        .await;
    assert_eq!(landed.location(), Some("/"));

    // Cancelled at the provider while signed in (a fresh sign-in asked for):
    // back to the invitation from the matching cookie alone.
    let again = format!("{entry}&again=true");
    let (state, cookie) = begun(&app.get(&again, Some(&session)).await);
    let cancelled = format!("/auth/callback?error=access_denied&state={state}");
    let (other, other_cookie) = begun(&app.get(&again, Some(&session)).await);
    let forged = format!("telmoni_login={other}:{}", invitation.replace('/', "%2F"));
    for mismatched in [other_cookie.as_str(), forged.as_str()] {
        let refused = app
            .get(&cancelled, Some(&format!("{session}; {mismatched}")))
            .await;
        assert_eq!(refused.location(), Some("/auth/refused"), "{mismatched}");
    }
    assert_eq!(
        app.get(&cancelled, Some(&session)).await.location(),
        Some("/"),
        "no attempt cookie names no destination"
    );
    let back = app
        .get(&cancelled, Some(&format!("{session}; {cookie}")))
        .await;
    assert_eq!(back.location(), Some(invitation.as_str()));
    // Signed out, a cancelled sign-in has nowhere to return to.
    let (state, cookie) = begun(&app.get(&entry, None).await);
    let signed_out = app
        .get(
            &format!("/auth/callback?error=access_denied&state={state}"),
            Some(&cookie),
        )
        .await;
    assert_eq!(signed_out.location(), Some("/auth/refused"));
    assert!(!stored().await.1.contains(&token));
}

/// Without a workspace, a session lands where it can still act: notifications, or its account.
#[sqlx::test(migrations = "../auth/migrations")]
async fn workspace_less_sessions_recover_or_open_account_when_creation_is_closed(pool: PgPool) {
    let app = app(pool);
    let who = app.person("returning").await;
    let session = app.session(who).await;
    sqlx::query("INSERT INTO feature_flags (key, enabled) VALUES ('signup', false)")
        .execute(&app.pool)
        .await
        .unwrap();
    assert_eq!(
        app.get("/", Some(&session)).await.location(),
        Some("/settings/notifications")
    );
    assert_eq!(
        app.get("/settings/notifications", Some(&session))
            .await
            .status,
        StatusCode::OK
    );
    assert!(app.auth.workspaces(who).await.unwrap().is_empty());
    sqlx::query("INSERT INTO feature_flags (key, enabled) VALUES ('signup', true)")
        .execute(&app.pool)
        .await
        .unwrap();
    assert_eq!(
        app.get("/settings/account", Some(&session)).await.status,
        StatusCode::OK
    );
    let landed = app.get("/", Some(&session)).await;
    assert_eq!(
        landed.location(),
        Some(ws(app.default_workspace(who).await.id, "").as_str())
    );
}

/// Anyone can read the public prices, which are an account's, without signing in.
#[sqlx::test(migrations = "../auth/migrations")]
async fn public_plans_can_be_read_before_sign_in(pool: PgPool) {
    let bare = app(pool.clone()).get("/plans", None).await;
    assert_eq!(bare.status, StatusCode::OK);
    assert!(
        bare.body
            .contains("This installation has no paid plans listed.")
    );

    let app = app_billing(pool, Arc::default());
    let page = app.get("/plans", None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("<title>Plans · Telmoni</title>"));
    let main = between(&page.body, "<main", "</main>");
    let (first, second) = main.split_once(">Plan B</dt>").unwrap();
    assert!(first.contains(">Plan A</dt>") && first.contains(">Plan A price</dd>"));
    assert!(second.contains(">Plan B price</dd>"));
    assert!(first.contains("Prices are per account."));
    assert!(!main.contains("<form"));
    assert!(!main.contains("A note."));
}

/// The files machines read are served: robots, the sitemap, the docs as text, the manifest, the icon.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_files_machines_read_are_served(pool: PgPool) {
    let app = app(pool);
    let robots = app.get("/robots.txt", None).await;
    assert_eq!(robots.status, StatusCode::OK);
    assert_eq!(
        robots.body,
        format!(
            "User-agent: *\nAllow: /\nDisallow: /auth/\nDisallow: /new\nDisallow: /settings\nDisallow: /invite/\n\nSitemap: {BASE}/sitemap.xml\n"
        )
    );

    let sitemap = app.get("/sitemap.xml", None).await;
    assert_eq!(sitemap.status, StatusCode::OK);
    assert!(sitemap.body.contains(&format!("<loc>{BASE}/plans</loc>")));
    assert!(
        sitemap
            .body
            .contains(&format!("<loc>{BASE}/docs/members</loc>"))
    );

    let llms = app.get("/llms.txt", None).await;
    assert!(llms.body.starts_with("# Telmoni"));
    assert!(llms.body.contains("[Workspaces]"));

    let full = app.get("/llms-full.txt", None).await;
    assert_eq!(full.status, StatusCode::OK);
    assert!(
        full.body
            .contains("# Workspaces\nSource: /docs/workspaces\n")
    );
    assert!(full.body.contains("## Your default workspace"));
    assert!(full.body.contains("it goes with your account."));
    assert!(full.body.contains("Anyone but the owner can leave."));
    assert!(
        full.body
            .contains("Export CSV downloads every event of the workspace")
    );
    assert!(
        full.body
            .contains("New assistant questions are disabled on this installation")
    );
    assert!(!full.body.contains("<h2>"));

    let manifest = app.get("/manifest.webmanifest", None).await;
    assert!(manifest.body.contains(r#""name":"Telmoni""#));
    assert!(manifest.body.contains(r#""start_url":"/""#));
    assert!(manifest.body.contains("maskable"));

    let favicon = app.get("/favicon.ico", None).await;
    assert_eq!(favicon.status, StatusCode::SEE_OTHER);
    assert!(favicon.location().unwrap().ends_with(".ico"));

    let splash = app.get("/", None).await;
    assert!(splash.body.contains(r#"rel="manifest""#));
    assert!(splash.body.contains(r#"property="og:image""#));
}

/// A page's stylesheet and runtime script still load: the catch-all serves
/// only what no route does, the 404 page that links them included.
#[sqlx::test(migrations = "../auth/migrations")]
async fn assets_and_the_runtime_script_load_beside_the_catch_all(pool: PgPool) {
    let app = app(pool);
    let missing = app.get("/nope", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let head = between(&missing.body, "<head>", "</head>");
    for (tag, link) in [
        (r#"rel="stylesheet""#, " href=\""),
        ("data-topcoat-usize-bits", " src=\""),
    ] {
        let tag = start_tag(head, tag);
        let path = between(tag, link, "\"");
        assert!(path.starts_with("/_topcoat/"), "{tag}");
        assert_eq!(app.get(path, None).await.status, StatusCode::OK, "{path}");
    }
}

/// Every page `/llms.txt` lists is public and shows its own heading; an unknown page is not found.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_docs_are_public_and_an_unknown_page_is_not_found(pool: PgPool) {
    let app = app(pool);
    let index = app.get("/llms.txt", None).await.body;
    let pages: Vec<(&str, &str)> = index
        .lines()
        .filter_map(|line| {
            let (title, rest) = line.strip_prefix("- [")?.split_once("](")?;
            let path = rest.split_once(')')?.0.strip_prefix(BASE)?;
            Some((title, path))
        })
        .collect();
    assert_eq!(pages.len(), 10, "{index}");
    for (title, path) in pages {
        let reply = app.get(path, None).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        let heading = if path == "/docs" {
            "Telmoni docs"
        } else {
            title
        };
        assert!(
            reply.body.contains(&format!(">{heading}</h1>")),
            "{path} shows {heading}"
        );
        let slug = path.strip_prefix("/docs/").unwrap_or("");
        for (format, first_line) in [
            ("text", heading.to_owned()),
            ("markdown", format!("# {heading}")),
        ] {
            let export = format!("/docs/export?page={slug}&format={format}");
            assert!(
                reply.body.contains(&export.replace('&', "&amp;")),
                "{path} links to its {format} edition"
            );
            let copied = app.get(&export, None).await;
            assert_eq!(copied.status, StatusCode::OK);
            assert!(
                copied
                    .header("content-type")
                    .unwrap()
                    .starts_with("text/plain")
            );
            assert_eq!(
                copied.body.lines().next(),
                Some(first_line.as_str()),
                "{path}"
            );
            assert!(!copied.body.contains("Choose a chat, then paste"), "{path}");
        }
        assert!(reply.body.contains(r#"action="/docs/question""#));
        for chat in ["ChatGPT", "Claude", "Gemini"] {
            assert!(reply.body.contains(&format!(r#"value="{chat}""#)), "{path}");
        }
    }
    assert_eq!(
        app.get("/docs/nope", None).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.get("/docs/export?page=nope&format=text", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

/// The manual handoff carries only the question and selected article to a selectable prompt.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_docs_question_can_be_opened_in_each_chat_without_javascript(pool: PgPool) {
    let app = app(pool);
    for (chat, destination) in [
        ("ChatGPT", "https://chatgpt.com/"),
        ("Claude", "https://claude.ai/new"),
        ("Gemini", "https://gemini.google.com/app"),
    ] {
        let answer = app
            .post(
                "/docs/question",
                None,
                &format!("page=workspaces&question=Who+can+see+%3Cmy+keys%3E%3F&chat={chat}"),
            )
            .await;
        assert_eq!(answer.status, StatusCode::OK);
        assert!(
            answer
                .body
                .contains("Who can see &lt;my keys&gt;?\n\nWorkspaces")
        );
        assert!(answer.body.contains("Your account holds workspaces."));
        assert!(answer.body.contains(&format!(r#"href="{destination}""#)));
        assert!(answer.body.contains(r#"rel="noreferrer""#));
        assert_eq!(answer.header("referrer-policy"), Some("no-referrer"));
    }
    let empty = app
        .post("/docs/question", None, "page=cli&question=+++&chat=Claude")
        .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
}

/// The docs' Console link follows the session, and the brand link is the mark alone.
#[sqlx::test(migrations = "../auth/migrations")]
async fn docs_console_links_respect_the_session(pool: PgPool) {
    let app = app(pool);
    let (ada, _, session) = app.lab_of_ada().await;
    for (cookie, destination) in [(None, "/auth/login"), (Some(session.as_str()), "/")] {
        let reply = app.get("/docs/members", cookie).await;
        assert_eq!(reply.status, StatusCode::OK);
        let header = between(&reply.body, "<header", "</header>");
        assert_eq!(
            header.matches(r#"popovertarget="docs-site-menu""#).count(),
            1
        );
        let menu = between(header, r#"id="docs-site-menu""#, "</nav>");
        let link = menu
            .split_once("Console")
            .unwrap()
            .0
            .rsplit("<a ")
            .next()
            .unwrap();
        assert!(link.contains(&format!("href=\"{destination}\"")));
        for href in ["/docs", "/docs/self-hosting"] {
            assert!(menu.contains(&format!("href=\"{href}\"")));
        }
        let brand = between(header, "aria-label=\"Telmoni\"", "</a>");
        // The monogram's own view box, without the wordmark the full lockup
        // moves along beside it.
        assert!(brand.contains("0 -820 1070.1 827.35"));
        assert!(!brand.contains("translate(1316.1 0)"));
    }
    let landed = app.get("/", Some(&session)).await;
    assert_eq!(
        landed.location(),
        Some(ws(app.default_workspace(ada).await.id, "").as_str())
    );
}

/// Settings need a sign-in, open on Account, and mark the session asking.
#[sqlx::test(migrations = "../auth/migrations")]
async fn settings_need_a_sign_in_and_open_on_account(pool: PgPool) {
    let app = app(pool);
    let anonymous = app.get("/settings/privacy", None).await;
    assert!(
        anonymous
            .location()
            .is_some_and(|l| l.starts_with("/auth/login")),
        "{:?}",
        anonymous.location()
    );
    let ada = app.person("ada").await;
    let cookie = app.session(ada).await;
    assert_eq!(
        app.get("/settings", Some(&cookie)).await.location(),
        Some("/settings/account")
    );
    for (path, title) in [
        ("/settings/account", "Account"),
        ("/settings/notifications", "Notifications"),
        ("/settings/preferences", "Preferences"),
        ("/settings/privacy", "Privacy"),
    ] {
        let reply = app.get(path, Some(&cookie)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert!(
            reply
                .body
                .contains(&format!("<title>{title} · Settings · Telmoni</title>")),
            "{path}"
        );
    }
    let privacy = app.get("/settings/privacy", Some(&cookie)).await;
    assert!(
        privacy.body.contains(">Current</span>"),
        "the session asking is marked"
    );
}

/// A person ends one of their sessions, the one asking, or all of them with it.
#[sqlx::test(migrations = "../auth/migrations")]
async fn sessions_end_one_at_a_time_or_all_at_once(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    let cookie = app.session(ada).await;
    let (first, second) = (TokenHash::from([1; 32]), TokenHash::from([2; 32]));
    for hash in [first, second] {
        app.live_session(ada, hash, None).await;
    }
    let live = async || {
        app.auth
            .sessions(ada, TokenHash::from([0; 32]))
            .await
            .unwrap()
            .len()
    };
    assert_eq!(live().await, 3);
    let ended = app
        .post(
            "/settings/privacy",
            Some(&cookie),
            &format!("intent=end&session={first}"),
        )
        .await;
    assert_flashed_to(&ended, "/settings/privacy", "That Telmoni session ended.");
    assert_eq!(live().await, 2);
    let everywhere = app
        .post("/settings/privacy", Some(&cookie), "intent=end_all")
        .await;
    assert_eq!(everywhere.status, StatusCode::SEE_OTHER);
    assert_eq!(
        everywhere.location(),
        Some("/"),
        "signed out, like Sign out"
    );
    assert_eq!(live().await, 0);

    // The current row's Sign out is the one that signs this browser out.
    let cookie = app.session(ada).await;
    let page = app.get("/settings/privacy", Some(&cookie)).await;
    assert!(page.body.contains("action=\"/auth/logout\""));
    let out = app.post("/auth/logout", Some(&cookie), "").await;
    assert_eq!(out.location(), Some("/"));
    assert_eq!(live().await, 0);
}

/// The account page saves a chosen name, and the workspace home opens on.
#[sqlx::test(migrations = "../auth/migrations")]
async fn account_settings_save_a_name_and_a_home_workspace(pool: PgPool) {
    let app = app(pool);
    let (ada, grace) = (app.person("ada").await, app.person("grace").await);
    app.auth.create_workspace(ada, "Lab").await.unwrap();
    let other = app.auth.create_workspace(grace, "Other").await.unwrap();
    app.join(other.id, ada, Role::Member).await;
    let cookie = app.session(ada).await;
    let named = app
        .post(
            "/settings/account",
            Some(&cookie),
            "intent=name&name=Countess",
        )
        .await;
    assert_flashed_to(&named, "/settings/account", "Saved.");
    assert!(
        app.get("/settings/account", Some(&cookie))
            .await
            .body
            .contains("value=\"Countess\"")
    );
    let blank = app
        .post(
            "/settings/account",
            Some(&cookie),
            "intent=name&name=%E2%80%8D",
        )
        .await;
    assert_eq!(blank.status, StatusCode::OK);
    assert!(blank.body.contains("Give it a name."));
    assert!(
        app.get("/settings/account", Some(&cookie))
            .await
            .body
            .contains("value=\"Countess\"")
    );
    let cleared_name = app
        .post("/settings/account", Some(&cookie), "intent=name&name=+++")
        .await;
    assert_eq!(cleared_name.status, StatusCode::SEE_OTHER);
    assert!(
        !app.get("/settings/account", Some(&cookie))
            .await
            .body
            .contains("value=\"Countess\"")
    );
    let offered = app.get("/settings/account", Some(&cookie)).await.body;
    assert!(offered.contains(&format!(r#"<option value="{}""#, other.id)));
    let chosen = app
        .post(
            "/settings/account",
            Some(&cookie),
            &format!("intent=home&workspace={}", other.id),
        )
        .await;
    assert_eq!(chosen.status, StatusCode::SEE_OTHER);
    assert_eq!(
        app.get("/", Some(&cookie)).await.location(),
        Some(ws(other.id, "").as_str())
    );
    let cleared = app
        .post("/settings/account", Some(&cookie), "intent=home&workspace=")
        .await;
    assert_eq!(cleared.status, StatusCode::SEE_OTHER);
    let landed = app.get("/", Some(&cookie)).await;
    assert_eq!(
        landed.location(),
        Some(ws(app.default_workspace(ada).await.id, "").as_str()),
        "the one made with the account"
    );
}

/// A stranger's workspace id, sent as a home workspace or as one to leave, is
/// not found, and changes nothing.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_strangers_workspace_id_in_a_form_is_not_found(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Lab").await;
    let stranger = app.person("stranger").await;
    let theirs = app
        .auth
        .create_workspace(stranger, "Theirs")
        .await
        .unwrap()
        .id;
    app.auth
        .set_home_workspace(stranger, Some(theirs))
        .await
        .unwrap();
    let cookie = app.session(stranger).await;
    let lab = world.workspace_id;
    let real = lab.to_string();
    for id in [
        real.clone(),
        WorkspaceId::generate().to_string(),
        real.to_uppercase(),
        real.replace('-', ""),
    ] {
        for (path, intent) in [
            ("/settings/account", "home"),
            ("/settings/workspaces", "leave"),
        ] {
            let form = format!("intent={intent}&workspace={id}");
            let reply = app.post(path, Some(&cookie), &form).await;
            assert_workspace_missing(&reply, path);
            let reply = app.post(path, None, &form).await;
            assert_eq!(reply.status, StatusCode::SEE_OTHER, "{path}");
            assert_eq!(
                reply.location(),
                Some(format!("/auth/login?return_to={}", query_value(path)).as_str()),
                "{path}"
            );
        }
    }
    assert_eq!(
        app.auth.home_workspace(stranger).await.unwrap(),
        Some(theirs)
    );
    let people: Vec<PersonId> = app
        .auth
        .members(world.owner, lab, "", ALL)
        .await
        .unwrap()
        .members
        .shown
        .iter()
        .map(|member| member.person)
        .collect();
    assert_eq!(people, [world.owner, world.member]);
    assert_eq!(app.auth.workspaces(stranger).await.unwrap().len(), 1);
}

/// The Members page shows its first hundred people and how many there are, finds the rest by name or address, and comes back to a search after a change.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_members_page_is_cut_short_and_searched(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Crowd lab").await;
    let crowd = app.crowd(world.workspace_id, 150).await;
    let path: &str = &ws(world.workspace_id, "/members");
    let rows = |body: &str| body.matches("data-email=").count();

    let page = app.get(path, Some(&world.owner_cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(rows(&page.body), 100);
    assert!(
        page.body
            .contains("Showing 100 of 152. Search by name or email to find someone.")
    );
    assert!(!page.body.contains("crowd-149"));

    let found = app
        .get(&format!("{path}?q=CROWD-149"), Some(&world.owner_cookie))
        .await;
    assert_eq!(rows(&found.body), 1);
    assert!(found.body.contains(r#"data-email="crowd-149@example.com""#));
    let form = |body: &str| between(body, r#"role="search""#, "</form>").to_owned();
    assert!(form(&found.body).contains(r#"value="CROWD-149""#));
    assert!(form(&found.body).contains("Clear"));
    assert!(!form(&page.body).contains("Clear"));
    assert!(!found.body.contains("Showing"));

    let by_address = app
        .get(
            &format!("{path}?q=-member%40example"),
            Some(&world.member_cookie),
        )
        .await;
    assert_eq!(rows(&by_address.body), 1);
    assert!(
        by_address
            .body
            .contains(r#"data-email="crowd-lab-member@example.com""#)
    );

    let none = app
        .get(&format!("{path}?q=100%25"), Some(&world.owner_cookie))
        .await;
    assert_eq!(none.status, StatusCode::OK);
    assert_eq!(rows(&none.body), 0);
    assert!(none.body.contains("No one matches your search."));
    let markup = app
        .get(
            &format!("{path}?q=%22%3E%3Ci%3E"),
            Some(&world.owner_cookie),
        )
        .await;
    assert!(markup.body.contains("No one matches your search."));
    assert!(!markup.body.contains("\"><i>"), "what was typed is text");
    for query in ["a%00b", "%09name", "name%0A"] {
        let refused = app
            .get(&format!("{path}?q={query}"), Some(&world.owner_cookie))
            .await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{query}");
    }

    let searched = format!("{path}?q=crowd-149");
    let changed = app
        .post(
            &searched,
            Some(&world.owner_cookie),
            &format!("intent=role&person={}&role=admin", crowd[149]),
        )
        .await;
    assert_flashed_to(&changed, &searched, "Role changed.");
}

/// Managers revoke an invitation and remove a member; a member may leave; each is said.
#[sqlx::test(migrations = "../auth/migrations")]
async fn invitations_are_revoked_and_members_removed_or_leave(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Team lab").await;
    let newcomer = app.person("team-lab-newcomer").await;
    app.join(world.workspace_id, newcomer, Role::Member).await;
    app.auth
        .create_invite(
            world.owner,
            world.workspace_id,
            Role::Member,
            Some("guest@example.com"),
        )
        .await
        .unwrap();
    let members = async || {
        app.auth
            .members(world.owner, world.workspace_id, "", ALL)
            .await
            .unwrap()
    };
    let invite = members().await.invites[0].id;
    let path: &str = &ws(world.workspace_id, "/members");
    let revoked = app
        .post(
            path,
            Some(&world.owner_cookie),
            &format!("intent=revoke&invite={invite}"),
        )
        .await;
    assert_flashed_to(&revoked, path, "Invitation revoked.");
    assert!(members().await.invites.is_empty());
    let removed = app
        .post(
            path,
            Some(&world.owner_cookie),
            &format!("intent=remove&person={newcomer}"),
        )
        .await;
    assert_eq!(removed.status, StatusCode::SEE_OTHER);
    assert!(removed.flashed("Removed."));
    let left = app
        .post(
            path,
            Some(&world.member_cookie),
            &format!("intent=remove&person={}", world.member),
        )
        .await;
    assert_flashed_to(&left, "/", "You left the workspace.");
    let people: Vec<PersonId> = members()
        .await
        .members
        .shown
        .iter()
        .map(|member| member.person)
        .collect();
    assert_eq!(people, [world.owner]);
}

/// From notifications, an invitation is declined or accepted.
#[sqlx::test(migrations = "../auth/migrations")]
async fn invitations_are_answered_from_notifications(pool: PgPool) {
    let app = app(pool);
    let owner = app.person("owner").await;
    let guest = app.person("guest").await;
    let lab = app.auth.create_workspace(owner, "Lab").await.unwrap().id;
    app.auth.create_workspace(guest, "Home").await.unwrap();
    let invite = async || {
        app.auth
            .create_invite(owner, lab, Role::Member, Some("guest@example.com"))
            .await
            .unwrap();
        app.auth.my_invites(guest).await.unwrap()[0].id
    };
    let cookie = app.session(guest).await;
    let path = "/settings/notifications";
    let declined = app
        .post(
            path,
            Some(&cookie),
            &format!("intent=decline_invite&invite={}", invite().await),
        )
        .await;
    assert_flashed_to(&declined, path, "Invitation declined.");
    assert!(app.auth.my_invites(guest).await.unwrap().is_empty());
    let joined = app
        .post(
            path,
            Some(&cookie),
            &format!("intent=accept_invite&invite={}", invite().await),
        )
        .await;
    assert_flashed_to(&joined, &ws(lab, ""), "You joined the workspace.");
}

/// The invitation page says a link was used or has expired; membership is said before either.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_invitation_page_says_what_became_of_a_link(pool: PgPool) {
    let app = app(pool);
    let owner = app.person("owner").await;
    let first = app.person("first").await;
    let late = app.person("late").await;
    let lab = app.auth.create_workspace(owner, "Lab").await.unwrap().id;
    let used = app
        .auth
        .create_invite(owner, lab, Role::Member, None)
        .await
        .unwrap();
    app.auth.accept_invite(first, &used).await.unwrap();
    let expired = app
        .auth
        .create_invite(owner, lab, Role::Member, None)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE invites SET expires_at = now() - interval '1 minute' WHERE accepted_by IS NULL",
    )
    .execute(&app.pool)
    .await
    .unwrap();
    let (first, late) = (app.session(first).await, app.session(late).await);
    for (token, cookie, said) in [
        (&used, &late, "This invitation has already been used."),
        (&expired, &late, "This invitation has expired."),
        (&expired, &first, "You already belong to"),
    ] {
        let page = app.get(&format!("/invite/{token}"), Some(cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "{said}");
        assert!(page.body.contains(said), "{said}");
        assert!(!page.body.contains("Accept and join"), "{said}");
    }
}

/// The request log names each request's route, never its path: no token, and
/// no workspace's address or name.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_request_log_names_the_route_never_the_path(pool: PgPool) {
    let app = app(pool);
    let owner = app.person("grove-owner").await;
    let guest = app.person("grove-guest").await;
    let workspace = app
        .auth
        .create_workspace(owner, "Hidden grove")
        .await
        .unwrap();
    let token = app
        .auth
        .create_invite(owner, workspace.id, Role::Member, None)
        .await
        .unwrap();
    let (owner, guest) = (app.session(owner).await, app.session(guest).await);
    let log = Capture::start();
    let invitation = app.get(&format!("/invite/{token}"), Some(&guest)).await;
    let path = ws(workspace.id, "/members");
    let members = app.get(&path, Some(&owner)).await;
    assert_eq!(
        (invitation.status, members.status),
        (StatusCode::OK, StatusCode::OK)
    );
    let text = log.text();
    for route in [
        "route=/invite/{token}",
        "route=/workspaces/{workspace}/members",
    ] {
        assert!(
            text.lines()
                .any(|line| line.split_ascii_whitespace().any(|field| field == route)),
            "missing {route}"
        );
    }
    for private in [token.clone(), path, workspace.name] {
        assert!(
            !text.contains(&private),
            "private request data was recorded"
        );
    }
}

/// A workspace's deletion asks for `delete` and its name, and is its owner's alone; the one made with an account has no such button.
#[sqlx::test(migrations = "../auth/migrations")]
async fn workspace_deletion_keeps_confirmation_and_permissions(pool: PgPool) {
    const DIALOG: &str = r#"id="delete-workspace-dialog""#;
    let app = app(pool);
    let ada = app.person("ada").await;
    let admin = app.person("admin").await;
    let workspace = app.auth.create_workspace(ada, "Lab").await.unwrap();
    app.join(workspace.id, admin, Role::Admin).await;
    app.auth.initialize_person(ada).await.unwrap();
    let owner_session = app.session(ada).await;
    let admin_session = app.session(admin).await;
    let path: &str = &ws(workspace.id, "/settings");
    let page = app.get(path, Some(&owner_session)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains(r#"commandfor="delete-workspace-dialog" command="show-modal""#)
    );
    let dialog = between(&page.body, "<dialog ", "</dialog>");
    assert!(!dialog.split('>').next().unwrap().contains(" open"));
    assert!(dialog.contains(r#"command="close""#));
    assert!(dialog.contains(r#"method="post""#));
    assert!(dialog.contains("Type <code>delete <bdi>Lab</bdi></code> to confirm."));
    let field = start_tag(dialog, r#"id="delete-workspace-confirm""#);
    assert!(
        field.contains(r#"name="confirm""#) && field.contains(r#"data-phrase="delete Lab""#),
        "{field}"
    );

    let refused = app
        .post(path, Some(&owner_session), "intent=delete&confirm=wrong")
        .await;
    assert_eq!(refused.status, StatusCode::OK);
    assert!(
        refused
            .body
            .contains("Type \u{2068}delete Lab\u{2069} to confirm.")
    );
    assert!(refused.body.contains("data-reopen-modal"));
    assert!(refused.body.contains(r#"value="wrong""#));
    assert!(app.auth.workspace(ada, workspace.id).await.is_ok());

    let restricted = app.get(path, Some(&admin_session)).await;
    assert_eq!(restricted.status, StatusCode::OK);
    assert!(!restricted.body.contains(DIALOG));
    let forbidden = app
        .post(
            path,
            Some(&admin_session),
            "intent=delete&confirm=delete+Lab",
        )
        .await;
    assert_eq!(forbidden.status, StatusCode::OK);
    assert!(forbidden.location().is_none());
    assert!(
        between(&forbidden.body, "role=\"alert\"", "</p>")
            .contains("Only the owner can delete it.")
    );
    assert!(app.auth.workspace(ada, workspace.id).await.is_ok());

    // The one made with the account: no button, and a forged form deletes nothing.
    let made = app.default_workspace(ada).await;
    let default = app
        .get(&ws(made.id, "/settings"), Some(&owner_session))
        .await;
    assert_eq!(default.status, StatusCode::OK);
    assert!(!default.body.contains(DIALOG));
    assert!(default.body.contains("It is deleted with your account"));
    let kept = app
        .post(
            &ws(made.id, "/settings"),
            Some(&owner_session),
            &format!(
                "intent=delete&confirm={}",
                query_value(&format!("delete {}", made.name))
            ),
        )
        .await;
    assert_eq!(kept.status, StatusCode::OK);
    assert!(kept.location().is_none());
    assert!(app.auth.workspace(ada, made.id).await.is_ok());

    let deleted = app
        .post(
            path,
            Some(&owner_session),
            "intent=delete&confirm=delete+Lab",
        )
        .await;
    assert_flashed_to(&deleted, "/", "Workspace deleted.");
    assert!(matches!(
        app.auth.workspace(ada, workspace.id).await,
        Err(telmoni_types::Error::NotFound)
    ));
    assert_eq!(
        app.get(path, Some(&admin_session)).await.status,
        StatusCode::NOT_FOUND
    );
}

/// The audit log names an actor as they were, but keeps their id, so a copied name cannot pass as another.
#[sqlx::test(migrations = "../auth/migrations")]
async fn audit_attribution_keeps_the_actor_id_when_a_name_is_copied(pool: PgPool) {
    let app = app(pool);
    let owner = app.person("ada").await;
    let admin = app.person("grace").await;
    let workspace = app.auth.create_workspace(owner, "Lab").await.unwrap();
    app.join(workspace.id, admin, Role::Admin).await;
    app.auth.set_display_name(admin, "ada").await.unwrap();
    app.auth
        .rename_workspace(admin, workspace.id, "Laboratory")
        .await
        .unwrap();
    app.auth.set_display_name(admin, "grace").await.unwrap();
    let session = app.session(owner).await;
    let log = app
        .get(&ws(workspace.id, "/audit-log"), Some(&session))
        .await;
    assert_eq!(log.status, StatusCode::OK);
    let row = between(&log.body, "data-action=\"workspace.renamed\"", "</tr>");
    assert!(row.contains("<bdi>ada</bdi>"));
    assert!(row.contains(&admin.to_string()));
    assert!(!row.contains(&owner.to_string()));
    let renamed = async || {
        let csv = app
            .get(&ws(workspace.id, "/audit-log/export.csv"), Some(&session))
            .await;
        assert_eq!(csv.status, StatusCode::OK);
        csv.body
            .lines()
            .find(|row| row.contains("\"workspace.renamed\""))
            .unwrap()
            .to_owned()
    };
    assert!(
        renamed()
            .await
            .contains(&format!(",\"ada\",\"{admin}\",\"workspace.renamed\","))
    );
    app.auth
        .delete_account(
            admin,
            "",
            "delete",
            &telmoni_auth::test_support::deletion_phrases(&app.auth, admin).await,
        )
        .await
        .unwrap();
    assert!(
        renamed()
            .await
            .contains(",\"ada\",\"\",\"workspace.renamed\",")
    );
}

/// The audit log, its CSV and usage open to owners and admins, and are not found by members.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_audit_log_and_usage_are_for_owners_and_admins(pool: PgPool) {
    let app = app(pool);
    let ada = app.person("ada").await;
    let grace = app.person("grace").await;
    let linus = app.person("linus").await;
    let workspace = app.auth.create_workspace(ada, "Lab").await.unwrap();
    app.join(workspace.id, grace, Role::Admin).await;
    let t = app
        .auth
        .create_invite(ada, workspace.id, Role::Member, None)
        .await
        .unwrap();
    app.auth.accept_invite(linus, &t).await.unwrap();
    let (ada, grace, linus) = (
        app.session(ada).await,
        app.session(grace).await,
        app.session(linus).await,
    );
    let lab = |rest: &str| ws(workspace.id, rest);

    for owner_or_admin in [&ada, &grace] {
        let log = app.get(&lab("/audit-log"), Some(owner_or_admin)).await;
        assert_eq!(log.status, StatusCode::OK);
        assert!(log.body.contains("Created the workspace"));
        assert!(log.body.contains("data-action=\"member.invited\""));
        let csv = app
            .get(&lab("/audit-log/export.csv"), Some(owner_or_admin))
            .await;
        assert_eq!(csv.status, StatusCode::OK);
        assert_eq!(
            csv.header("content-disposition"),
            Some(format!("attachment; filename=\"{}-audit-log.csv\"", workspace.id).as_str())
        );
        assert!(
            csv.body
                .starts_with("at_utc,actor,actor_id,action,detail\n")
        );
        assert!(csv.body.contains("\"workspace.created\""));
        let usage = app.get(&lab("/usage"), Some(owner_or_admin)).await;
        assert_eq!(usage.status, StatusCode::OK);
        assert!(usage.body.contains("no limit"));
        assert!(usage.body.contains("<title>Usage · Lab · Telmoni</title>"));
    }
    assert_eq!(
        app.get(&lab("/limits"), Some(&ada)).await.status,
        StatusCode::NOT_FOUND
    );

    for path in [
        lab("/audit-log"),
        lab("/audit-log/export.csv"),
        lab("/usage"),
    ] {
        assert_eq!(
            app.get(&path, Some(&linus)).await.status,
            StatusCode::NOT_FOUND,
            "{path}, to a member"
        );
    }
    assert_eq!(
        app.get(&lab(""), Some(&linus)).await.status,
        StatusCode::OK,
        "a member reads the workspace"
    );
}

/// A refused sign-in lands on a page that says why, and offers another try.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_refused_sign_in_lands_on_a_page_that_says_why(pool: PgPool) {
    let app = app(pool);
    let reply = app
        .get(
            "/auth/callback?error=access_denied&state=started",
            Some("telmoni_login=started"),
        )
        .await;
    assert_eq!(reply.location(), Some("/auth/refused"));
    let flash = reply
        .cookie("telmoni_flash")
        .expect("the reason travels in a cookie");
    let page = app.get("/auth/refused", Some(flash)).await;
    assert!(page.body.contains("cancelled, or the provider refused it"));
    assert!(page.body.contains("Try again"));
}

/// A restricted workspace's pages say why it is read-only, and point its owner alone to billing.
#[sqlx::test(migrations = "../auth/migrations")]
async fn restricted_workspace_forms_explain_activation_and_keep_billing_reachable(pool: PgPool) {
    let billing = Arc::new(FakeBilling::default());
    let auth =
        Auth::new(pool.clone(), None, Arc::new(RestrictedWorkspaces)).with_billing(billing.clone());
    let app = App::new(auth, pool);
    let owner = app.person("owner").await;
    let cookie = app.session(owner).await;
    let form = app.get("/new", Some(&cookie)).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(form.body.contains("Activation is required"));
    let pending = format!("name=Pending&request={}", Uuid::now_v7());
    let created = app.post("/new", Some(&cookie), &pending).await;
    let workspace = app
        .auth
        .workspaces(owner)
        .await
        .unwrap()
        .into_iter()
        .find(|w| w.name == "Pending")
        .unwrap();
    let path = ws(workspace.id, "");
    assert_eq!(created.location(), Some(path.as_str()));
    let page = app.get(&path, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    let banner = between(&page.body, "role=\"status\"", "</div>");
    assert!(banner.contains("read-only until activated"));
    assert!(banner.contains("Open billing"));
    assert!(banner.contains(r#"href="/settings/billing""#));
    assert_eq!(
        app.get("/settings/billing", Some(&cookie)).await.status,
        StatusCode::OK
    );
    let admin = app.person("admin").await;
    app.join(workspace.id, admin, Role::Admin).await;
    let admin_cookie = app.session(admin).await;
    let page = app.get(&path, Some(&admin_cookie)).await;
    assert!(page.body.contains("read-only until activated"));
    assert!(
        !page.body.contains("Open billing"),
        "its owner's plan is not an admin's to change"
    );
    let manage = app
        .post("/settings/billing", Some(&cookie), "intent=manage")
        .await;
    assert_eq!(manage.location(), Some("https://elsewhere.test/manage"));
    let docs = app.get("/docs/workspaces", None).await;
    assert!(docs.body.contains("Activation is required"));
}

/// A restricted workspace's invitations are listed and revoked, but none is sent and no one is promoted.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_restricted_workspace_revokes_invitations_but_sends_none(pool: PgPool) {
    let open = app(pool.clone());
    let world = open.peopled("Paused lab").await;
    open.auth
        .create_invite(
            world.owner,
            world.workspace_id,
            Role::Member,
            Some("guest@example.com"),
        )
        .await
        .unwrap();
    let app = App::new(
        Auth::new(pool.clone(), None, Arc::new(RestrictedWorkspaces)),
        pool,
    );
    let members = async || {
        app.auth
            .members(world.owner, world.workspace_id, "", ALL)
            .await
            .unwrap()
    };
    let path: &str = &ws(world.workspace_id, "/members");
    let panel_path: &str = &ws(world.workspace_id, "/members?create=invite");
    let page = app.get(path, Some(&world.owner_cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Invitation to guest@example.com"));
    // Inviting is refused in its panel, promoting on the page.
    for (to, form) in [
        (
            panel_path,
            format!(
                "intent=invite&request={}&email=&role=member",
                Uuid::now_v7()
            ),
        ),
        (
            path,
            format!("intent=role&person={}&role=admin", world.member),
        ),
    ] {
        let refused = app.post(to, Some(&world.owner_cookie), &form).await;
        assert_eq!(refused.status, StatusCode::OK, "{form}");
        assert_eq!(refused.body.contains(PANEL), to == panel_path, "{form}");
        assert_eq!(refused.body.matches("role=\"alert\"").count(), 1, "{form}");
        assert!(
            between(&refused.body, "role=\"alert\"", "</p>")
                .contains("This workspace is read-only until activated."),
            "{form}"
        );
        assert!(!refused.body.contains("data-invite-link=\"\""), "{form}");
    }
    let listed = members().await;
    assert_eq!(listed.invites.len(), 1, "none was sent");
    assert!(
        listed
            .members
            .shown
            .iter()
            .all(|member| member.person != world.member || member.role == Role::Member),
        "no one was promoted"
    );
    let revoked = app
        .post(
            path,
            Some(&world.owner_cookie),
            &format!("intent=revoke&invite={}", listed.invites[0].id),
        )
        .await;
    assert_eq!(revoked.status, StatusCode::SEE_OTHER);
    assert!(members().await.invites.is_empty());
}

/// Without billing there is no billing page, link or notice.
#[sqlx::test(migrations = "../auth/migrations")]
async fn without_billing_there_is_no_billing_page(pool: PgPool) {
    let app = app(pool);
    let (_, lab, ada) = app.lab_of_ada().await;
    assert_eq!(
        app.get("/settings/billing", Some(&ada)).await.status,
        StatusCode::NOT_FOUND
    );
    for path in [ws(lab, ""), "/settings/account".to_owned()] {
        assert!(
            !app.get(&path, Some(&ada))
                .await
                .body
                .contains("/settings/billing"),
            "{path}"
        );
    }
    let notice = app
        .send(
            "POST",
            "/webhooks/v1/billing",
            &[],
            Some(("application/json", "x")),
        )
        .await;
    assert_eq!(notice.status, StatusCode::NOT_FOUND);
}

/// Billing is the account's own page: each person sees and changes their own plan, whatever their role in a workspace, and no workspace has one.
#[sqlx::test(migrations = "../auth/migrations")]
async fn billing_is_each_accounts_own(pool: PgPool) {
    let billing = Arc::<FakeBilling>::default();
    let app = app_billing(pool, billing.clone());
    let ada = app.person("ada").await;
    let lab = app.auth.create_workspace(ada, "Lab").await.unwrap();
    let ada_session = app.session(ada).await;

    let page = app.get("/settings/billing", Some(&ada_session)).await;
    assert_eq!(page.status, StatusCode::OK);
    for text in [
        "Plan A",
        "Plan B",
        "Plan B price",
        "Current",
        "A note.",
        "Manage billing",
    ] {
        assert!(page.body.contains(text), "{text}");
    }
    assert!(
        page.body
            .contains("<title>Billing · Settings · Telmoni</title>")
    );
    assert!(
        app.get("/settings/account", Some(&ada_session))
            .await
            .body
            .contains(r#"href="/settings/billing""#),
        "the settings rail"
    );
    assert_eq!(
        app.get(&ws(lab.id, "/billing"), Some(&ada_session))
            .await
            .status,
        StatusCode::NOT_FOUND,
        "no workspace has a billing page"
    );

    for role in [Role::Admin, Role::Member] {
        let who = app.person(role.as_str()).await;
        app.join(lab.id, who, role).await;
        let session = app.session(who).await;
        // Only what this person's requests ask counts.
        let asked = || std::mem::take(&mut *billing.asked.lock().unwrap());
        asked();
        assert_eq!(
            app.get("/settings/billing", Some(&session)).await.status,
            StatusCode::OK,
            "{role:?}"
        );
        let plans = asked();
        assert!(
            !plans.is_empty() && plans.iter().all(|person| *person == who),
            "{role:?} sees their own plan"
        );
        let manage = app
            .post("/settings/billing", Some(&session), "intent=manage")
            .await;
        assert_eq!(manage.location(), Some("https://elsewhere.test/manage"));
        assert_eq!(asked(), [who], "{role:?} manages their own payments");
        let change = app
            .post("/settings/billing", Some(&session), "intent=change&plan=b")
            .await;
        assert_eq!(change.status, StatusCode::SEE_OTHER, "{role:?} changing");
        assert_eq!(
            change.location(),
            Some(
                format!(
                    "https://elsewhere.test/b?for={}&back={BASE}/settings/billing",
                    role.as_str()
                )
                .as_str()
            ),
            "their own account's, not the workspace owner's"
        );
    }
}

/// Changing the plan goes to billing with the way back, and a refusal comes back in place.
#[sqlx::test(migrations = "../auth/migrations")]
async fn changing_the_plan_goes_to_billing_and_comes_back(pool: PgPool) {
    let app = app_billing(pool, Arc::default());
    let (_, _, ada) = app.lab_of_ada().await;
    let path = "/settings/billing";

    let change = app.post(path, Some(&ada), "intent=change&plan=b").await;
    assert_eq!(change.status, StatusCode::SEE_OTHER);
    assert_eq!(
        change.location(),
        Some(format!("https://elsewhere.test/b?for=ada&back={BASE}{path}").as_str())
    );
    let manage = app.post(path, Some(&ada), "intent=manage").await;
    assert_eq!(manage.location(), Some("https://elsewhere.test/manage"));

    let refused = app.post(path, Some(&ada), "intent=change&plan=c").await;
    assert_eq!(refused.status, StatusCode::OK, "back in place");
    assert!(refused.body.contains("No such plan."));
}

/// A billing notice is taken from any origin, but billing judges whether it is genuine.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_billing_notice_is_taken_from_anywhere_but_must_be_genuine(pool: PgPool) {
    let app = app_billing(pool, Arc::default());
    let notice = |signature: &'static str, body: String| {
        let app = &app;
        async move {
            app.send(
                "POST",
                "/webhooks/v1/billing",
                &[
                    ("origin", "https://elsewhere.test"),
                    ("sec-fetch-site", "cross-site"),
                    ("x-signature", signature),
                ],
                Some(("application/json", &body)),
            )
            .await
            .status
        }
    };
    let small = || "{\"notice\":1}".to_owned();
    assert_eq!(notice("good", small()).await, StatusCode::OK);
    assert_eq!(notice("forged", small()).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        notice("forged", " ".repeat(262_144)).await,
        StatusCode::UNAUTHORIZED,
        "the largest notice still reaches billing"
    );
    assert_eq!(
        notice("good", " ".repeat(262_145)).await,
        StatusCode::PAYLOAD_TOO_LARGE,
        "a larger one never does"
    );
    let twice = app
        .send(
            "POST",
            "/webhooks/v1/billing",
            &[("x-signature", "good"), ("x-signature", "good")],
            Some(("application/json", &small())),
        )
        .await;
    assert_eq!(
        twice.status,
        StatusCode::UNAUTHORIZED,
        "a header sent twice reaches billing as neither copy"
    );
}

/// Deleting an account ends the workspaces it owns, the one made with it included, and billing hears of the person.
#[sqlx::test(migrations = "../auth/migrations")]
async fn deleting_the_account_ends_its_workspaces(pool: PgPool) {
    let billing = Arc::new(FakeBilling::default());
    let app = app_billing(pool, billing.clone());
    let ada = app.person("ada").await;
    let grace = app.person("grace").await;
    app.auth.initialize_person(ada).await.unwrap();
    app.auth.initialize_person(grace).await.unwrap();
    let hers = app.default_workspace(grace).await.id;
    let workspace = app.auth.workspaces(ada).await.unwrap().remove(0);
    let invite = app
        .auth
        .create_invite(ada, workspace.id, Role::Member, None)
        .await
        .unwrap();
    app.auth.accept_invite(grace, &invite).await.unwrap();
    let session = app.session(ada).await;

    // The workspace made with the account offers no deletion of its own.
    let settings = app
        .get(&ws(workspace.id, "/settings"), Some(&session))
        .await;
    assert_eq!(settings.status, StatusCode::OK);
    assert!(!settings.body.contains("Delete workspace"));
    assert!(settings.body.contains("It is deleted with your account"));

    // Privacy names what goes with the account.
    let privacy = app.get("/settings/privacy", Some(&session)).await;
    assert_eq!(privacy.status, StatusCode::OK);
    assert!(privacy.body.contains("You own these workspaces"));
    assert!(privacy.body.contains("type delete and each one's name"));
    assert!(privacy.body.contains("you and 1 other member"));
    let field = format!("confirm-{}", workspace.id);
    let phrase = format!("delete {}", workspace.name);
    assert!(privacy.body.contains(&format!("name=\"{field}\"")));
    assert!(privacy.body.contains(&format!("data-phrase=\"{phrase}\"")));
    for (form, why) in [
        ("intent=delete&confirm=delete".to_owned(), "the plain word"),
        (format!("intent=delete&{field}=delete"), "the word alone"),
        (
            format!(
                "intent=delete&{field}={}",
                query_value(&phrase.to_uppercase())
            ),
            "another case",
        ),
    ] {
        let refused = app.post("/settings/privacy", Some(&session), &form).await;
        assert!(
            refused
                .body
                .contains(&format!("to delete \u{2068}{}", workspace.name)),
            "{why}"
        );
    }
    assert!(app.auth.workspace(ada, workspace.id).await.is_ok());

    let deleted = app
        .post(
            "/settings/privacy",
            Some(&session),
            &format!(
                "intent=delete&{field}={}",
                query_value(&format!(" {phrase} "))
            ),
        )
        .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    assert_eq!(deleted.location(), Some("/"));
    assert_eq!(*billing.deleting.lock().unwrap(), vec![ada]);
    let accounts: i64 = sqlx::query_scalar("SELECT count(*) FROM persons WHERE id = $1")
        .bind(ada.0)
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(accounts, 0);
    let left = app.auth.workspaces(grace).await.unwrap();
    assert_eq!(left.len(), 1, "only her own is left");
    assert_eq!(left[0].id, hers);
}

/// The shell and its page share one workspace-list query per signed-in request.
#[sqlx::test(migrations = "../auth/migrations")]
async fn console_pages_share_the_workspace_list(pool: PgPool) {
    let app = app(pool);
    let person = app.person("ada").await;
    let cookie = app.session(person).await;
    for path in ["/settings/account", "/settings/notifications", "/new"] {
        let log = Capture::start();
        let page = app.get(path, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        assert_eq!(
            log.text().matches("ORDER BY m.created_at, w.id").count(),
            1,
            "{path}"
        );
    }
}

/// Opening account pages or an invitation makes no workspace; accepting the invitation joins one.
#[sqlx::test(migrations = "../auth/migrations")]
async fn account_and_invitation_pages_do_not_provision_workspaces(pool: PgPool) {
    let app = app(pool);
    let owner = app.person("owner").await;
    app.auth.initialize_person(owner).await.unwrap();
    let made = app.default_workspace(owner).await.id;
    let guest = app.person("guest").await;
    let token = app
        .auth
        .create_invite(owner, made, Role::Member, Some("guest@example.com"))
        .await
        .unwrap();
    let session = app.session(guest).await;
    let invitation = format!("/invite/{token}");
    for path in [
        "/settings/account",
        "/settings/notifications",
        "/settings/privacy",
        "/settings/preferences",
        "/new",
        &invitation,
    ] {
        let page = app.get(path, Some(&session)).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        assert!(
            app.auth.workspaces(guest).await.unwrap().is_empty(),
            "{path}"
        );
    }
    // The token in its address stays out of caches, referrers and frames,
    // signed in or not.
    let signed_in = app.get(&invitation, Some(&session)).await;
    let signed_out = app.get(&invitation, None).await;
    let method_error = app
        .send("PUT", &invitation, &[("origin", BASE)], None)
        .await;
    assert_eq!(method_error.status, StatusCode::METHOD_NOT_ALLOWED);
    let rerender = app
        .send(
            "POST",
            &invitation,
            &[("origin", BASE), ("x-topcoat-runtime", "true")],
            Some(("application/json", "")),
        )
        .await;
    assert_eq!(rerender.status, StatusCode::BAD_REQUEST);
    let canonical = app.get(&format!("{invitation}/"), None).await;
    assert!(canonical.status.is_redirection());
    let joined = app.post(&invitation, Some(&session), "").await;
    assert_eq!(joined.status, StatusCode::SEE_OTHER);
    assert_eq!(joined.location(), Some(ws(made, "").as_str()));
    for page in [
        signed_in,
        signed_out,
        canonical,
        method_error,
        rerender,
        joined,
    ] {
        assert_eq!(page.header("referrer-policy"), Some("no-referrer"));
        assert_eq!(page.header("x-frame-options"), Some("DENY"));
        assert!(
            page.headers
                .get_all("cache-control")
                .iter()
                .any(|value| value == "no-store, max-age=0")
        );
    }
    let memberships = app.auth.workspaces(guest).await.unwrap();
    assert_eq!(memberships.len(), 1);
    assert_eq!(memberships[0].role, Role::Member);
}

/// An audit log off the plan says so to owners and admins, and points the owner, whose plan it is, to billing.
#[sqlx::test(migrations = "../auth/migrations")]
async fn an_audit_log_off_the_plan_says_so_and_points_to_billing(pool: PgPool) {
    const BILLING: &str = r#"href="/settings/billing""#;
    let auth = Auth::new(pool.clone(), None, Arc::new(NoAuditLog))
        .with_billing(Arc::new(FakeBilling::default()));
    let app = App::new(auth, pool);
    let ada = app.person("ada").await;
    let lab = app.auth.create_workspace(ada, "Lab").await.unwrap();
    let grace = app.person("grace").await;
    app.join(lab.id, grace, Role::Admin).await;
    let (ada, grace) = (app.session(ada).await, app.session(grace).await);

    let path: &str = &ws(lab.id, "/audit-log");
    let page = app.get(path, Some(&ada)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains(r#"data-slot="not-included""#));
    assert!(page.body.contains("Not on this plan."));
    assert!(page.body.contains(BILLING), "the owner's way");
    assert!(!page.body.contains("Export CSV"));
    let admin = app.get(path, Some(&grace)).await;
    assert!(admin.body.contains("Not on this plan."));
    assert!(
        !admin.body.contains(BILLING),
        "the plan is its owner's, not an admin's"
    );
    assert_eq!(
        app.get(&ws(lab.id, "/audit-log/export.csv"), Some(&ada))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert!(
        app.get(&ws(lab.id, ""), Some(&ada))
            .await
            .body
            .contains(&format!(r#"href="{path}""#)),
        "the rail keeps the row"
    );
}

/// A name field's cap, in UTF-16 units, lets through every name the server takes.
#[sqlx::test(migrations = "../auth/migrations")]
async fn name_fields_never_cap_below_the_server(pool: PgPool) {
    let app = app(pool);
    let (_, lab, ada) = app.lab_of_ada().await;
    let settings = app.get(&ws(lab, "/settings"), Some(&ada)).await;
    assert!(
        settings
            .body
            .contains(&format!("maxlength=\"{}\"", 2 * MAX_LEN))
    );
    assert!(!settings.body.contains(&format!("maxlength=\"{MAX_LEN}\"")));
}

/// Without JavaScript a phone still reaches sign-in, and, signed in, every rail page.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_phone_without_javascript_can_still_get_around(pool: PgPool) {
    let app = app(pool);
    let splash = app.get("/", None).await.body;
    let menu = between(&splash, r#"<summary aria-label="Menu""#, "</details>");
    assert!(menu.contains(r#"href="/auth/login""#), "sign-in in it");
    assert!(menu.contains(r#"href="/auth/signup""#), "sign-up in it");

    let (_, lab, ada) = app.lab_of_ada().await;
    let console = app.get(&ws(lab, ""), Some(&ada)).await.body;
    let search = between(&console, r#"popovertarget="search""#, ">");
    assert!(
        !search.contains("hidden"),
        "not hidden on a phone: {search}"
    );
}

/// The switcher lists workspaces to choose from, so its chevrons point both ways and have no open state to turn to.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_switchers_chevrons_point_both_ways_and_hold_still(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Lab").await;
    let console = app
        .get(&ws(world.workspace_id, ""), Some(&world.owner_cookie))
        .await
        .body;
    let button = between(&console, r#"popovertarget="workspace-menu""#, "</button>");
    assert!(
        button.contains(r#"d="m7 15l5 5l5-5M7 9l5-5l5 5""#),
        "Lucide's chevrons-up-down: {button}"
    );
    assert!(!button.contains("rotate-"), "nothing turns: {button}");
}

/// A named member keeps their address underneath, even when both strings are equal.
#[sqlx::test(migrations = "../auth/migrations")]
async fn member_addresses_are_shown_under_names(pool: PgPool) {
    let app = app(pool);
    let owner = app.person("owner").await;
    let member = app.person("member").await;
    let workspace = app.auth.create_workspace(owner, "Lab").await.unwrap();
    app.join(workspace.id, member, Role::Member).await;
    let cookie = app.session(owner).await;
    for (chosen, provider, caption) in [
        (Some("member@example.com"), None, true),
        (None, Some("member@example.com"), true),
        (None, None, false),
    ] {
        sqlx::query("UPDATE persons SET display_name = $1, name = $2 WHERE id = $3")
            .bind(chosen)
            .bind(provider)
            .bind(member.0)
            .execute(&app.pool)
            .await
            .unwrap();
        let page = app.get(&ws(workspace.id, "/members"), Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK);
        let row = between(&page.body, r#"data-email="member@example.com""#, "</li>");
        assert!(row.contains("<bdi>member@example.com</bdi>"));
        assert_eq!(row.contains(">member@example.com</span>"), caption);
    }
}

// What machines share: the CLI's sync lanes, and the Memory and Evaluations
// pages.

/// A workspace that is not there, or not the person's, as the CLI's lane says it.
const NO_SUCH_WORKSPACE: &str = "No such workspace, or you are not a member of it.";

/// Where a feed's answer says to read on from.
fn cursor(reply: &Reply) -> i64 {
    between(&reply.body, "\"cursor\":", ",").parse().unwrap()
}

/// A change to a personal memory as the CLI sends one, an agent's saving;
/// `extra` goes among its fields.
fn change_json(id: Uuid, base: i64, fact: &str, extra: &str) -> String {
    format!(
        r#"{{"id":"{id}","change":"{}","base":{base},"audience":"personal",{extra}"memory":{{"fact":"{fact}","kind":"preference","scope":{{"in":"project","repository":"acme/api"}},"state":"active","source":{{"by":"agent","client":"claude","model":"opus"}}}}}}"#,
        Uuid::now_v7()
    )
}

/// A change to a team memory as the CLI sends one: [`change_json`]'s, for the
/// team and in `state`.
fn proposal_json(id: Uuid, base: i64, fact: &str, state: &str) -> String {
    change_json(id, base, fact, "")
        .replace(r#""audience":"personal""#, r#""audience":"team""#)
        .replace(r#""state":"active""#, &format!(r#""state":"{state}""#))
}

/// A record as the CLI sends one: two runs, the first kept; the second's
/// lines added and tokens were not measured, and it removed none. `extra`
/// goes among its fields.
fn record_json(id: Uuid, label: &str, extra: &str) -> String {
    format!(
        r#"{{"id":"{id}","label":"{label}","kind":"bug fix","repository":"acme/api","baseline":"failed","new_release":false,"blind":true,{extra}"runs":[{{"client":"claude","client_version":"2.1.0","model":"opus","mode":"default","ended":"finished","tests":"passed","files":2,"added":14,"removed":3,"seconds":312,"tokens":51234,"requests":1,"kept":true}},{{"client":"codex","model":"gpt-5","ended":"failed","tests":"failed","files":1,"removed":0,"seconds":290,"kept":false}}]}}"#
    )
}

/// The CLI and Settings mark only the person's own default, even when
/// they joined somebody else's first.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_cli_and_settings_mark_only_the_persons_own_default(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Acme").await;
    app.auth.initialize_person(world.member).await.unwrap();
    let members = app.default_workspace(world.member).await.id;
    app.join(members, world.owner, Role::Member).await;
    app.auth.initialize_person(world.owner).await.unwrap();
    let owners = app.default_workspace(world.owner).await.id;
    assert_ne!(owners, members);
    let settings = app
        .get("/settings/workspaces", Some(&world.owner_cookie))
        .await;
    assert_eq!(settings.status, StatusCode::OK);
    let token = signed_in_cli(&app, world.owner).await;
    let reply = cli_json(&app, "GET", "/cli/v1/workspaces", &token, None).await;
    assert_eq!(reply.status, StatusCode::OK);
    let listed = |id: WorkspaceId| between(&reply.body, &format!("\"id\":\"{id}\""), "}");
    for (id, default) in [
        (owners, true),
        (members, false),
        (world.workspace_id, false),
    ] {
        let row = between(&settings.body, &format!("data-workspace=\"{id}\""), "</li>");
        assert_eq!(row.contains(">default</span>"), default, "{row}");
        assert!(
            listed(id).ends_with(&format!("\"default\":{default}")),
            "{}",
            reply.body
        );
    }
}

/// Two machines of one person share a memory through the CLI's lane: a change
/// sent again is applied once, a pull reads on from its cursor, edits made from
/// one version both stand until a change from the newest settles them, and a
/// conflict is told apart from lost access. No other member reads it, and no
/// log line holds its words or a token.
#[sqlx::test(migrations = "../auth/migrations")]
async fn two_machines_share_a_memory_through_the_cli_lane(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Sync lab").await;
    let first = signed_in_cli(&app, world.member).await;
    let second = signed_in_cli(&app, world.member).await;
    let path = format!("/cli/v1/workspaces/{}/memories", world.workspace_id);
    let id = Uuid::now_v7();
    let log = Capture::start();
    let created = change_json(id, 0, "Use pnpm.", "");
    let made = cli_json(&app, "POST", &path, &first, Some(&created)).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert!(cli_headers(&made));
    assert!(
        made.body
            .starts_with(r#"{"version":1,"replayed":false,"conflict":false,"#),
        "{}",
        made.body
    );
    // Its reply lost, the first machine sends it again.
    let again = cli_json(&app, "POST", &path, &first, Some(&created)).await;
    assert!(
        again
            .body
            .starts_with(r#"{"version":1,"replayed":true,"conflict":false,"#),
        "{}",
        again.body
    );
    let pulled = cli_json(&app, "GET", &path, &second, None).await;
    assert_eq!(pulled.status, StatusCode::OK);
    assert!(cli_headers(&pulled));
    assert!(
        pulled.body.contains(r#""fact":"Use pnpm.""#),
        "{}",
        pulled.body
    );
    assert!(
        pulled
            .body
            .contains(r#""source":{"by":"agent","client":"claude","model":"opus"}"#)
    );
    assert!(
        pulled.body.ends_with(r#","more":false}"#),
        "{}",
        pulled.body
    );
    let read = cursor(&pulled);
    let since = format!("{path}?since={read}");
    let idle = cli_json(&app, "GET", &since, &second, None).await;
    assert_eq!(
        idle.body,
        format!(r#"{{"memories":[],"cursor":{read},"more":false}}"#)
    );
    // Both machines edit version 1: the second's lands first.
    let edited = change_json(id, 1, "Use pnpm 9.", "");
    let second_edit = cli_json(&app, "POST", &path, &second, Some(&edited)).await;
    assert!(
        second_edit
            .body
            .starts_with(r#"{"version":2,"replayed":false,"conflict":false,"#)
    );
    let stale = change_json(id, 1, "Use yarn.", "");
    let first_edit = cli_json(&app, "POST", &path, &first, Some(&stale)).await;
    assert!(
        first_edit
            .body
            .starts_with(r#"{"version":3,"replayed":false,"conflict":true,"#),
        "{}",
        first_edit.body
    );
    assert!(
        first_edit
            .body
            .contains(r#""rivals":[{"version":2,"base":1,"#)
    );
    let resumed = cli_json(&app, "GET", &since, &second, None).await;
    assert!(resumed.body.contains(r#""fact":"Use yarn.""#));
    assert!(resumed.body.contains(r#""fact":"Use pnpm 9.""#));
    // A change from the newest settles them, and both machines read the same.
    let settling = change_json(id, 3, "Use pnpm 9.", "");
    let settled = cli_json(&app, "POST", &path, &second, Some(&settling)).await;
    assert!(
        settled
            .body
            .starts_with(r#"{"version":4,"replayed":false,"conflict":false,"#)
    );
    let next = format!("{path}?since={}", cursor(&resumed));
    let on_first = cli_json(&app, "GET", &next, &first, None).await;
    let on_second = cli_json(&app, "GET", &next, &second, None).await;
    assert_eq!(on_first.body, on_second.body);
    assert!(
        on_first.body.contains(r#""rivals":[]"#),
        "{}",
        on_first.body
    );
    let unsent = change_json(id, 9, "Use npm.", "");
    let refused = cli_json(&app, "POST", &path, &first, Some(&unsent)).await;
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(
        refused.body,
        refusal("That version of the memory is not here.")
    );
    let owner = signed_in_cli(&app, world.owner).await;
    let theirs = cli_json(&app, "GET", &path, &owner, None).await;
    assert_eq!(theirs.status, StatusCode::OK);
    assert!(
        theirs.body.starts_with(r#"{"memories":[],"#),
        "{}",
        theirs.body
    );
    // Removed from the workspace, the member's machines are told it is gone.
    app.auth
        .remove_member(world.owner, world.workspace_id, world.member)
        .await
        .unwrap();
    let after = change_json(id, 4, "Use npm.", "");
    let gone = cli_json(&app, "POST", &path, &first, Some(&after)).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    assert_eq!(gone.body, refusal(NO_SUCH_WORKSPACE));
    let text = log.text();
    for private in ["pnpm", "yarn", first.as_str(), second.as_str()] {
        assert!(!text.contains(private), "{private} was logged");
    }
}

/// The sync lanes take only their documented fields: a prompt, a session or a
/// diff has none, and a body carrying one is refused whole. A place before the
/// feed's start, or no place at all, is refused; a workspace id spelled
/// otherwise than it is printed names none.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_sync_lanes_take_only_what_they_document(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Strict lab").await;
    let token = signed_in_cli(&app, world.member).await;
    let workspace = world.workspace_id;
    let memories = format!("/cli/v1/workspaces/{workspace}/memories");
    let evaluations = format!("/cli/v1/workspaces/{workspace}/evaluations");
    let not_the_fields = refusal(
        "Expected a JSON object of at most 64 KiB, of the documented fields and no others.",
    );
    let memory = change_json(Uuid::now_v7(), 0, "Use pnpm.", "");
    let record = record_json(Uuid::now_v7(), "LABEL-2c4", "");
    for (path, body) in [
        (
            &memories,
            change_json(Uuid::now_v7(), 0, "Use pnpm.", r#""prompt":"PROMPT-7f3","#),
        ),
        (
            &memories,
            memory.replace(r#""fact":"#, r#""session":"SESSION-5d1","fact":"#),
        ),
        (
            &evaluations,
            record_json(Uuid::now_v7(), "LABEL-2c4", r#""diff":"DIFF-9a1","#),
        ),
        (
            &evaluations,
            record.replace(
                r#""client":"codex""#,
                r#""prompt":"PROMPT-7f3","client":"codex""#,
            ),
        ),
        (&evaluations, format!("[{record}]")),
        (&evaluations, "LABEL-2c4".to_owned()),
        (&evaluations, format!("{record}{}", " ".repeat(64 * 1024))),
    ] {
        let reply = cli_json(&app, "POST", path, &token, Some(&body)).await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{body:.80}");
        assert_eq!(reply.body, not_the_fields);
        assert!(cli_headers(&reply));
    }
    let shared = memory.replace(r#""personal""#, r#""team""#);
    let reply = cli_json(&app, "POST", &memories, &token, Some(&shared)).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        reply.body,
        refusal("A team memory waits for review before any agent is given it.")
    );
    for (query, words) in [
        ("?since=-1", "A feed is read from place 0 or later."),
        (
            "?since=x",
            "Name the place to read after as a whole number.",
        ),
    ] {
        for path in [&memories, &evaluations] {
            let reply = cli_json(&app, "GET", &format!("{path}{query}"), &token, None).await;
            assert_eq!(
                reply.status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{path}{query}"
            );
            assert_eq!(reply.body, refusal(words));
        }
    }
    let shouted = workspace.to_string().to_uppercase();
    let escaped = workspace.to_string().replacen('-', "%2D", 1);
    for feed in ["memories", "evaluations"] {
        let path = format!("/cli/v1/workspaces/{escaped}/{feed}");
        for method in ["GET", "POST"] {
            let reply = cli_json(&app, method, &path, "invalid", None).await;
            assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{method} {feed}");
        }
    }
    for spelled in [shouted, escaped] {
        let reply = cli_json(
            &app,
            "GET",
            &format!("/cli/v1/workspaces/{spelled}/memories"),
            &token,
            None,
        )
        .await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{spelled}");
    }
    for path in [&memories, &evaluations] {
        let read = cli_json(&app, "GET", path, &token, None).await;
        assert!(
            read.body.contains(":[],"),
            "nothing was kept: {}",
            read.body
        );
    }
}

/// A record uploaded, its reply lost and sent again, is read on another
/// machine and by another member once, as it was sent: its label, and no
/// prompt or diff, which have no field. An outsider can neither list it nor
/// tell it is there.
#[sqlx::test(migrations = "../auth/migrations")]
async fn an_evaluation_is_recorded_once_and_read_on_another_machine(pool: PgPool) {
    use telmoni_types::evaluation::Evaluation;
    use topcoat::router::content::Json;

    let app = app(pool);
    let world = app.peopled("Eval lab").await;
    let first = signed_in_cli(&app, world.member).await;
    let path = format!("/cli/v1/workspaces/{}/evaluations", world.workspace_id);
    let id = Uuid::now_v7();
    let label = "LABEL-2c4 Fix the flaky sign-in test";
    let carrying = record_json(id, label, r#""prompt":"PROMPT-7f3","diff":"DIFF-9a1","#);
    let refused = cli_json(&app, "POST", &path, &first, Some(&carrying)).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    let sent = record_json(id, label, "");
    let made = cli_json(&app, "POST", &path, &first, Some(&sent)).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert!(
        made.body.starts_with(r#"{"replayed":false,"evaluation":{"#),
        "{}",
        made.body
    );
    let again = cli_json(&app, "POST", &path, &first, Some(&sent)).await;
    assert!(
        again.body.starts_with(r#"{"replayed":true,"evaluation":{"#),
        "{}",
        again.body
    );
    let as_sent = Json::<Evaluation>::from_bytes(sent.as_bytes()).unwrap().0;
    let second = signed_in_cli(&app, world.member).await;
    let owner = signed_in_cli(&app, world.owner).await;
    for token in [&second, &owner] {
        let read = cli_json(&app, "GET", &path, token, None).await;
        assert_eq!(read.status, StatusCode::OK);
        assert_eq!(read.body.matches(&format!("\"id\":\"{id}\"")).count(), 1);
        let stored = between(&read.body, "\"evaluations\":[", ",\"recorded_at\"");
        let stored = Json::<Evaluation>::from_bytes(format!("{stored}}}").as_bytes())
            .unwrap()
            .0;
        assert_eq!(stored, as_sent);
        assert!(read.body.contains(r#""added":null"#) && read.body.contains(r#""removed":0"#));
        assert!(read.body.contains(label));
        for private in ["PROMPT-7f3", "DIFF-9a1"] {
            assert!(!read.body.contains(private), "{private}");
        }
    }
    let stranger = app.person("stranger").await;
    let stranger = signed_in_cli(&app, stranger).await;
    for (method, body) in [("GET", None), ("POST", Some(sent.as_str()))] {
        let reply = cli_json(&app, method, &path, &stranger, body).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{method}");
        assert_eq!(reply.body, refusal(NO_SUCH_WORKSPACE));
    }
    let nowhere = format!("/cli/v1/workspaces/{}/evaluations", Uuid::now_v7());
    let reply = cli_json(&app, "GET", &nowhere, &first, None).await;
    assert_eq!(reply.body, refusal(NO_SUCH_WORKSPACE));
}

// Machines: one registered by each CLI sign-in.

/// A CLI signed in through the device page by `cookie`'s browser, its
/// machine named `name` there: its token.
async fn named_cli(app: &App, cookie: &str, name: &str) -> String {
    let (_, device_code, user_code) = start_cli_sign_in(app).await;
    let form = format!(
        "intent=approve&code={}&machine={}",
        query_value(&user_code),
        query_value(name)
    );
    let approved = app.post("/device", Some(cookie), &form).await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    let signed_in = poll(app, &device_code).await;
    assert_eq!(signed_in.status, StatusCode::OK, "{}", signed_in.body);
    between(&signed_in.body, "\"access_token\":\"", "\"").to_owned()
}

/// The machine a CLI's token registered, and its session's id as Privacy
/// names it.
async fn machine_of(app: &App, token: &str) -> (MachineId, String) {
    let (id, session): (Uuid, String) = sqlx::query_as(
        "SELECT machine_id, encode(token_hash, 'hex') FROM sessions WHERE token_hash = $1",
    )
    .bind(telmoni_auth::session::hash(token).as_slice())
    .fetch_one(&app.pool)
    .await
    .unwrap();
    (id.into(), session)
}

/// The Machines page's row for `machine`, from its start tag to its end.
fn machine_row(body: &str, machine: MachineId) -> &str {
    let at = body
        .find(&format!("title=\"{machine}\""))
        .unwrap_or_else(|| panic!("{machine} is not listed"));
    let open = body[..at].rfind("<tr").unwrap();
    &body[open..at + body[at..].find("</tr>").unwrap()]
}

/// Each CLI sign-in registers a machine, named on the device page or not,
/// that only its person sees under Machines: its name escaped, its short id,
/// the CLI it said it was (never another User-Agent), when it signed in and
/// was last seen, and a link to its own row in Privacy. Two machines of one
/// person in one workspace, or identical clients, stay apart; browsers are no
/// machines, and a name is never logged.
#[sqlx::test(migrations = "../auth/migrations")]
async fn each_person_sees_only_their_own_machines(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Fleet").await;
    let page = ws(world.workspace_id, "/machines");
    let log = Capture::start();
    let named = "Quokka <b>box</b>";
    let token = named_cli(&app, &world.owner_cookie, named).await;
    let (build, build_session) = machine_of(&app, &token).await;
    let token = signed_in_cli_as(&app, world.owner, Some("curl/8.5.0 IT-TEAM")).await;
    let (lure, _) = machine_of(&app, &token).await;
    // The member's two, from one client, named neither.
    let token = signed_in_cli(&app, world.member).await;
    let (first, _) = machine_of(&app, &token).await;
    let token = signed_in_cli(&app, world.member).await;
    let (second, _) = machine_of(&app, &token).await;
    assert_eq!(
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT machine_name FROM sessions WHERE machine_id = $1"
        )
        .bind(build.0)
        .fetch_one(&app.pool)
        .await
        .unwrap()
        .as_deref(),
        Some(named),
        "kept as typed"
    );
    // The member's are told apart by their times too.
    sqlx::query(
        "UPDATE sessions SET created_at = '2026-01-02T03:04:05Z', last_active_at = '2026-01-03T04:05:06Z'
         WHERE person_id = $1 AND kind = 'cli'",
    )
    .bind(world.member.0)
    .execute(&app.pool)
    .await
    .unwrap();

    let owners = app.get(&page, Some(&world.owner_cookie)).await;
    assert_eq!(owners.status, StatusCode::OK);
    assert_eq!(
        owners.body.matches("View in Privacy").count(),
        2,
        "no browser"
    );
    let row = machine_row(&owners.body, build);
    for shown in [
        "Quokka &lt;b&gt;box&lt;/b&gt;".to_owned(),
        format!(">{}</code>", &build.to_string()[..8]),
        CLI_NAME.to_owned(),
        format!("href=\"/settings/privacy#{build}\""),
    ] {
        assert!(row.contains(&shown), "{shown}: {row}");
    }
    assert_eq!(row.matches("<time datetime=").count(), 2, "{row}");
    let row = machine_row(&owners.body, lure);
    assert!(
        row.contains(">Machine</bdi>") && row.contains(">Telmoni CLI<"),
        "{row}"
    );
    assert!(!owners.body.contains("<b>box") && !owners.body.contains("IT-TEAM"));
    let members = app.get(&page, Some(&world.member_cookie)).await;
    assert_eq!(members.body.matches("View in Privacy").count(), 2);
    for machine in [first, second] {
        let row = machine_row(&members.body, machine);
        for shown in [
            format!(">{}</code>", &machine.to_string()[..8]),
            CLI_NAME.to_owned(),
            "datetime=\"2026-01-02T03:04:05Z\"".to_owned(),
            "datetime=\"2026-01-03T04:05:06Z\"".to_owned(),
        ] {
            assert!(row.contains(&shown), "{shown}: {row}");
        }
    }
    assert_ne!(first.to_string()[..8], second.to_string()[..8]);
    for (body, theirs) in [
        (&owners.body, [first, second]),
        (&members.body, [build, lure]),
    ] {
        for machine in theirs {
            assert!(!body.contains(&machine.to_string()[..8]), "{machine}");
        }
    }
    assert!(!owners.body.contains("2026-01-0") && !members.body.contains("Quokka"));
    let hidden = app.get(&page, Some(&world.outsider_cookie)).await;
    assert_workspace_missing(&hidden, &page);

    // The link reaches the sign-in's own row in Privacy, which signs it out.
    let privacy = app
        .get("/settings/privacy", Some(&world.owner_cookie))
        .await;
    let at = privacy.body.find(&format!("<tr id=\"{build}\"")).unwrap();
    let row = &privacy.body[at..at + privacy.body[at..].find("</tr>").unwrap()];
    for shown in [
        "Quokka &lt;b&gt;box&lt;/b&gt;".to_owned(),
        format!("name=\"session\" value=\"{build_session}\""),
    ] {
        assert!(row.contains(&shown), "{shown}: {row}");
    }
    let text = log.text();
    assert!(!text.contains("Quokka"), "the name was logged: {text}");
}

/// A machine is last seen as its CLI is used, marked at most once a minute,
/// and is gone from Machines once its sign-in expires or Privacy ends it: its
/// token then reaches neither feed, and the person's other machine syncs on.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_machine_is_seen_as_it_syncs_and_goes_with_its_sign_in(pool: PgPool) {
    let app = app(pool);
    let (ada, lab, cookie) = app.lab_of_ada().await;
    let page = ws(lab, "/machines");
    let expiring = signed_in_cli(&app, ada).await;
    let ended = signed_in_cli(&app, ada).await;
    let kept = signed_in_cli(&app, ada).await;
    let (expiring_machine, _) = machine_of(&app, &expiring).await;
    let (ended_machine, ended_session) = machine_of(&app, &ended).await;
    let (kept_machine, _) = machine_of(&app, &kept).await;
    let memories = ws(lab, "/memories");
    let feeds = [
        format!("/cli/v1{memories}"),
        format!("/cli/v1{}", ws(lab, "/evaluations")),
    ];
    let last_seen = async |machine: MachineId| -> String {
        sqlx::query_scalar("SELECT app.utc(last_active_at) FROM sessions WHERE machine_id = $1")
            .bind(machine.0)
            .fetch_one(&app.pool)
            .await
            .unwrap()
    };

    // Seen two minutes ago, it is marked again by a pull; seen 30 seconds
    // ago, it is not.
    sqlx::query(
        "UPDATE sessions SET last_active_at = CASE machine_id
             WHEN $1 THEN now() - interval '2 minutes' ELSE now() - interval '30 seconds' END
         WHERE kind = 'cli'",
    )
    .bind(kept_machine.0)
    .execute(&app.pool)
    .await
    .unwrap();
    let before = last_seen(kept_machine).await;
    let unmarked = last_seen(ended_machine).await;
    let listed = app.get(&page, Some(&cookie)).await;
    assert!(
        machine_row(&listed.body, kept_machine).contains(&format!("datetime=\"{before}\"")),
        "{}",
        listed.body
    );
    for token in [&kept, &ended] {
        let pulled = cli_json(&app, "GET", &feeds[0], token, None).await;
        assert_eq!(pulled.status, StatusCode::OK, "{}", pulled.body);
    }
    let after = last_seen(kept_machine).await;
    assert!(after > before, "{before} then {after}");
    assert_eq!(last_seen(ended_machine).await, unmarked);
    let listed = app.get(&page, Some(&cookie)).await;
    assert!(machine_row(&listed.body, kept_machine).contains(&format!("datetime=\"{after}\"")));

    // Expired, and ended in Privacy, they are gone and their tokens refused.
    sqlx::query(
        "UPDATE sessions SET expires_at = now() - interval '1 second' WHERE machine_id = $1",
    )
    .bind(expiring_machine.0)
    .execute(&app.pool)
    .await
    .unwrap();
    let ending = app
        .post(
            "/settings/privacy",
            Some(&cookie),
            &format!("intent=end&session={ended_session}"),
        )
        .await;
    assert_eq!(ending.status, StatusCode::SEE_OTHER);
    let listed = app.get(&page, Some(&cookie)).await;
    assert_eq!(listed.body.matches("View in Privacy").count(), 1);
    machine_row(&listed.body, kept_machine);
    for gone in [expiring_machine, ended_machine] {
        assert!(!listed.body.contains(&gone.to_string()[..8]), "{gone}");
    }
    let memory = change_json(Uuid::now_v7(), 0, "Use pnpm.", "");
    let record = record_json(Uuid::now_v7(), "LABEL-2c4", "");
    for (feed, body) in feeds.iter().zip([&memory, &record]) {
        for token in [&expiring, &ended] {
            for (method, sent) in [("GET", None), ("POST", Some(body.as_str()))] {
                let reply = cli_json(&app, method, feed, token, sent).await;
                assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{method} {feed}");
                assert_eq!(reply.body, refusal("A valid CLI session is required."));
            }
        }
        let pushed = cli_json(&app, "POST", feed, &kept, Some(body)).await;
        assert_eq!(pushed.status, StatusCode::OK, "{feed}: {}", pushed.body);
        let pulled = cli_json(&app, "GET", feed, &kept, None).await;
        assert_eq!(pulled.status, StatusCode::OK, "{feed}");
        assert!(!pulled.body.contains(":[],"), "{feed}: {}", pulled.body);
    }
}

/// A deployment is asked of each machine's every push and pull, and never of
/// the console's pages: which person, workspace and machine, how many
/// machines that person has registered, and whether it is their oldest. It may refuse one machine on both feeds
/// while another syncs on; a workspace's restriction and its membership are
/// checked as before, a stranger's machine reaching no policy at all.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_deployment_decides_which_machines_sync(pool: PgPool) {
    let policy = Arc::new(MachinePolicy::default());
    let app = App::new(Auth::new(pool.clone(), None, policy.clone()), pool.clone());
    let world = app.peopled("Policy lab").await;
    let refused = signed_in_cli(&app, world.member).await;
    let allowed = signed_in_cli(&app, world.member).await;
    let owners = signed_in_cli(&app, world.owner).await;
    let stranger = app.person("stranger").await;
    let stranger = signed_in_cli(&app, stranger).await;
    let (refused_machine, _) = machine_of(&app, &refused).await;
    let (allowed_machine, _) = machine_of(&app, &allowed).await;
    let (owners_machine, _) = machine_of(&app, &owners).await;
    *policy.refused.lock().unwrap() = Some(refused_machine);
    let lab = world.workspace_id;
    let feeds = [
        format!("/cli/v1{}", ws(lab, "/memories")),
        format!("/cli/v1{}", ws(lab, "/evaluations")),
    ];
    let memory = change_json(Uuid::now_v7(), 0, "Use pnpm.", "");
    let record = record_json(Uuid::now_v7(), "LABEL-2c4", "");
    let asked = || policy.asked.lock().unwrap().clone();

    for (feed, body) in feeds.iter().zip([&memory, &record]) {
        for (method, sent) in [("POST", Some(body.as_str())), ("GET", None)] {
            let reply = cli_json(&app, method, feed, &refused, sent).await;
            assert_eq!(reply.status, StatusCode::FORBIDDEN, "{method} {feed}");
            assert_eq!(reply.body, refusal(MACHINE_REFUSED));
            assert!(cli_headers(&reply));
            let reply = cli_json(&app, method, feed, &allowed, sent).await;
            assert_eq!(
                reply.status,
                StatusCode::OK,
                "{method} {feed}: {}",
                reply.body
            );
            if method == "POST" {
                // The refused machine's push of the same change left nothing.
                assert!(
                    reply.body.contains("\"replayed\":false"),
                    "{feed}: {}",
                    reply.body
                );
            }
        }
        let read = cli_json(&app, "GET", feed, &owners, None).await;
        assert_eq!(read.status, StatusCode::OK, "{feed}");
    }
    let machine = |id, registered, oldest| SyncingMachine {
        id,
        registered,
        oldest,
    };
    // The member signed the refused machine in first.
    let refusing = (world.member, lab, machine(refused_machine, 2, true));
    let allowing = (world.member, lab, machine(allowed_machine, 2, false));
    let owner = (world.owner, lab, machine(owners_machine, 1, true));
    assert_eq!(
        asked(),
        [
            refusing, allowing, refusing, allowing, owner, refusing, allowing, refusing, allowing,
            owner,
        ]
    );
    // Signed out, the oldest goes, and the next is the oldest of one.
    let out = cli_json(&app, "POST", "/cli/v1/logout", &refused, None).await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    let read = cli_json(&app, "GET", &feeds[0], &allowed, None).await;
    assert_eq!(read.status, StatusCode::OK);
    assert_eq!(
        asked().last(),
        Some(&(world.member, lab, machine(allowed_machine, 1, true)))
    );
    // The console reads on, and asks no policy.
    let asked_before = asked().len();
    for path in ["/memory", "/evaluations", "/machines"] {
        let path = ws(lab, path);
        let page = app.get(&path, Some(&world.member_cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
    }
    // A stranger's machine is told the workspace is not there, before any policy.
    for (feed, body) in feeds.iter().zip([&memory, &record]) {
        for (method, sent) in [("GET", None), ("POST", Some(body.as_str()))] {
            let reply = cli_json(&app, method, feed, &stranger, sent).await;
            assert_eq!(reply.status, StatusCode::NOT_FOUND, "{method} {feed}");
            assert_eq!(reply.body, refusal(NO_SUCH_WORKSPACE));
        }
    }
    assert_eq!(asked().len(), asked_before);

    // A restricted workspace still refuses the push of a machine the policy allows.
    let restricted = App::new(
        Auth::new(pool.clone(), None, Arc::new(RestrictedWorkspaces)),
        pool,
    );
    let next = change_json(Uuid::now_v7(), 0, "Use npm.", "");
    let reply = cli_json(&restricted, "POST", &feeds[0], &allowed, Some(&next)).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(
        reply.body,
        refusal("This workspace is read-only until activated.")
    );
    let read = cli_json(&restricted, "GET", &feeds[0], &allowed, None).await;
    assert_eq!(read.status, StatusCode::OK);
}

/// A refused edit to a memory past the 500 the page lists still comes back
/// with its warning and what was typed, and the page says it stops at 500.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_refused_edit_past_the_listed_memories_keeps_what_was_typed(pool: PgPool) {
    use telmoni_auth::{service::Stale, test_support::remembered};
    use telmoni_types::{MemoryId, RequestId};
    let app = app(pool);
    let (owner, lab, cookie) = app.lab_of_ada().await;
    let oldest = MemoryId::generate();
    app.auth
        .write_memory(owner, lab, &remembered(oldest, 0, "Oldest."), Stale::Keep)
        .await
        .unwrap();
    for _ in 0..500 {
        let id = MemoryId::generate();
        app.auth
            .write_memory(owner, lab, &remembered(id, 0, "Newer."), Stale::Keep)
            .await
            .unwrap();
    }
    let path = ws(lab, "/memory");
    assert!(
        app.get(&path, Some(&cookie))
            .await
            .body
            .contains("The 500 most recently changed are listed.")
    );
    // Longer than the server takes, which the browser lets through.
    let form = format!(
        "intent=edit&memory={oldest}&base=1&request={}&fact={}&reason=unsaved-draft",
        RequestId::generate(),
        "x".repeat(600)
    );
    let refused = app.post(&path, Some(&cookie), &form).await;
    let card = between(&refused.body, &format!("data-memory=\"{oldest}\""), "</li>");
    assert!(card.contains("role=\"alert\""));
    assert!(card.contains("unsaved-draft"));
}

/// The Memory page lists the person's own memories, with each one's state and
/// where it came from; no other member sees them, even asking by id. A form
/// made from an older version comes back on the newest, with what was typed,
/// and saved again it replaces it; a retirement is shown.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_memory_page_edits_from_the_version_it_showed(pool: PgPool) {
    use telmoni_auth::{
        service::{STALE_FORM, Stale},
        test_support::remembered,
    };
    use telmoni_types::{
        MemoryId, RequestId,
        memory::{Source, State},
    };

    let app = app(pool);
    let world = app.peopled("Memory lab").await;
    let workspace = world.workspace_id;
    let id = MemoryId::generate();
    let mut learned = remembered(id, 0, "Use pnpm.");
    learned.memory.reason = Some("The lockfile says so.".into());
    learned.memory.source = Source::Agent {
        client: "claude".into(),
        model: Some("opus".into()),
    };
    app.auth
        .write_memory(world.member, workspace, &learned, Stale::Keep)
        .await
        .unwrap();
    let path = ws(workspace, "/memory");
    let page = app.get(&path, Some(&world.member_cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    let card = between(&page.body, &format!("data-memory=\"{id}\""), "</li>");
    for said in [
        "Use pnpm.",
        "The lockfile says so.",
        "Saved by claude on opus",
        "In acme/api",
    ] {
        assert!(card.contains(said), "{said}: {card}");
    }
    assert!(
        start_tag(&page.body, &format!("data-memory=\"{id}\"")).contains("data-state=\"active\"")
    );
    let theirs = app.get(&path, Some(&world.owner_cookie)).await;
    assert_eq!(theirs.status, StatusCode::OK);
    assert!(!theirs.body.contains("pnpm"));
    assert!(theirs.body.contains("No memories yet."));
    let retire = |base: i64| {
        format!(
            "intent=retire&memory={id}&base={base}&request={}",
            RequestId::generate()
        )
    };
    let forged = app.post(&path, Some(&world.owner_cookie), &retire(1)).await;
    assert_eq!(forged.status, StatusCode::NOT_FOUND);
    // A machine changes it while the page stands open.
    app.auth
        .write_memory(
            world.member,
            workspace,
            &remembered(id, 1, "Use pnpm 9."),
            Stale::Keep,
        )
        .await
        .unwrap();
    let edit = |base: i64, fact: &str| {
        format!(
            "intent=edit&memory={id}&base={base}&request={}&fact={}&reason=",
            RequestId::generate(),
            query_value(fact)
        )
    };
    let stale = app
        .post(
            &path,
            Some(&world.member_cookie),
            &edit(1, "Use pnpm, always."),
        )
        .await;
    assert_eq!(stale.status, StatusCode::OK, "shown again, not redirected");
    let card = between(&stale.body, &format!("data-memory=\"{id}\""), "</li>");
    assert!(card.contains(STALE_FORM), "{card}");
    assert!(
        card.contains("<bdi>Use pnpm 9.</bdi>"),
        "the newest is shown: {card}"
    );
    assert!(
        card.contains("value=\"Use pnpm, always.\""),
        "what was typed is kept"
    );
    assert!(card.contains("name=\"base\" value=\"2\""), "{card}");
    assert!(
        start_tag(card, "class=\"min-w-0 flex-1\"").contains(" open"),
        "the refused edit stands open: {card}"
    );
    let read = app
        .auth
        .memories(world.member, workspace, None)
        .await
        .unwrap();
    assert_eq!(read[0].head.version, 2, "nothing was saved");
    let saved = app
        .post(
            &path,
            Some(&world.member_cookie),
            &edit(2, "Use pnpm, always."),
        )
        .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER);
    assert!(saved.flashed("Memory saved."));
    let read = app
        .auth
        .memories_since(world.member, workspace, 0)
        .await
        .unwrap();
    let said = &read.items[0].head.memory;
    assert_eq!(
        (said.fact.as_str(), &said.source),
        ("Use pnpm, always.", &Source::Developer)
    );
    let page = app.get(&path, Some(&world.member_cookie)).await;
    assert!(page.body.contains("Written by you"));
    let stale = app
        .post(&path, Some(&world.member_cookie), &retire(2))
        .await;
    assert_eq!(stale.status, StatusCode::OK, "shown again, not redirected");
    let card = between(&stale.body, &format!("data-memory=\"{id}\""), "</li>");
    assert!(card.contains(STALE_FORM), "{card}");
    assert!(
        card.contains("value=\"Use pnpm, always.\""),
        "a refused retirement leaves the newest words to edit: {card}"
    );
    assert!(
        !start_tag(card, "class=\"min-w-0 flex-1\"").contains(" open"),
        "{card}"
    );
    let retired = app
        .post(&path, Some(&world.member_cookie), &retire(3))
        .await;
    assert!(retired.flashed("Memory retired."));
    let page = app.get(&path, Some(&world.member_cookie)).await;
    assert!(
        start_tag(&page.body, &format!("data-memory=\"{id}\"")).contains("data-state=\"retired\"")
    );
    let read = app
        .auth
        .memories(world.member, workspace, None)
        .await
        .unwrap();
    assert_eq!(read[0].head.memory.state, State::Retired);
    let outsider = app.get(&path, Some(&world.outsider_cookie)).await;
    assert_workspace_missing(&outsider, &path);
    assert!(!outsider.body.contains("pnpm"));
}

/// The Evaluations page shows every member the records sent there: for each
/// kind of work how often each agent was kept, a record sent twice counting
/// once, and one record's runs side by side, a measure not taken reading
/// otherwise than zero. A record of another workspace's is not found here.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_evaluations_page_sets_runs_side_by_side(pool: PgPool) {
    use telmoni_auth::test_support::evaluated;

    let app = app(pool);
    let world = app.peopled("Eval page lab").await;
    let workspace = world.workspace_id;
    let record = evaluated();
    for _ in 0..2 {
        app.auth
            .record_evaluation(world.member, workspace, &record)
            .await
            .unwrap();
    }
    let path = ws(workspace, "/evaluations");
    let page = app.get(&path, Some(&world.owner_cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Fix the flaky sign-in test"));
    let kind = between(&page.body, "data-kind=\"bug fix\"", "</div>");
    assert!(kind.contains("1 evaluation<"), "{kind}");
    let claude = between(kind, "data-agent=\"claude · opus\"", "</li>");
    assert!(claude.contains("kept 1 of 1 run"), "{claude}");
    let codex = between(kind, "data-agent=\"codex · gpt-5\"", "</li>");
    assert!(codex.contains("kept 0 of 1 run"), "{codex}");
    let shown_path = format!("{path}?record={}", record.id);
    let shown = app.get(&shown_path, Some(&world.member_cookie)).await;
    assert_eq!(shown.status, StatusCode::OK);
    let side = between(
        &shown.body,
        &format!("data-shown=\"{}\"", record.id),
        "</section>",
    );
    let removed = between(side, ">Lines removed<", "</tr>");
    assert!(
        removed.contains(">3<") && removed.contains(">0<"),
        "{removed}"
    );
    assert!(!removed.contains("data-unmeasured"), "{removed}");
    let added = between(side, ">Lines added<", "</tr>");
    assert!(
        added.contains(">14<") && added.contains("data-unmeasured"),
        "{added}"
    );
    assert!(side.contains("data-kept"));
    for (who, at) in [
        (&world.outsider_cookie, &path),
        (&world.outsider_cookie, &shown_path),
    ] {
        let hidden = app.get(at, Some(who)).await;
        assert_workspace_missing(&hidden, at);
        assert!(!hidden.body.contains("flaky"));
    }
    let elsewhere = app
        .auth
        .create_workspace(world.owner, "Elsewhere")
        .await
        .unwrap()
        .id;
    let theirs = evaluated();
    app.auth
        .record_evaluation(world.owner, elsewhere, &theirs)
        .await
        .unwrap();
    let crossed = app
        .get(
            &format!("{path}?record={}", theirs.id),
            Some(&world.owner_cookie),
        )
        .await;
    assert_workspace_missing(&crossed, &path);
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn the_cli_never_sends_unapproved_words_on_withdrawal(pool: PgPool) {
    use telmoni_auth::service::Verdict;
    use telmoni_types::{MemoryId, RequestId};
    let app = app(pool);
    let world = app.peopled("Feed").await;
    let w = world.workspace_id;
    let id = Uuid::now_v7();
    let path = format!("/cli/v1/workspaces/{w}/memories");
    let token = signed_in_cli(&app, world.member).await;
    let peer = app.person("peer").await;
    app.join(w, peer, Role::Member).await;
    let other = signed_in_cli(&app, peer).await;
    let post = |base, text: &str, state: &str| proposal_json(id, base, text, state);
    let change = post(0, "INITIAL", "proposed");
    assert_eq!(
        cli_json(&app, "POST", &path, &token, Some(&change))
            .await
            .status,
        StatusCode::OK
    );
    let pending = cli_json(&app, "GET", &path, &other, None).await;
    assert_eq!(pending.status, StatusCode::OK);
    assert!(!pending.body.contains("INITIAL"));
    app.auth
        .review_memory(
            world.owner,
            w,
            MemoryId::from(id),
            (1, RequestId::generate()),
            Verdict::Edit {
                fact: "APPROVED".into(),
                reason: None,
            },
        )
        .await
        .unwrap();
    let accepted = cli_json(&app, "GET", &path, &other, None).await;
    assert!(accepted.body.contains("APPROVED") && !accepted.body.contains("INITIAL"));
    assert!(accepted.body.contains("reviewer") && accepted.body.contains("proposer"));
    let change = post(2, "UNREVIEWED", "retired");
    assert_eq!(
        cli_json(&app, "POST", &path, &token, Some(&change))
            .await
            .status,
        StatusCode::OK
    );
    let after = cli_json(
        &app,
        "GET",
        &format!("{path}?since={}", cursor(&accepted)),
        &other,
        None,
    )
    .await;
    assert_eq!(after.status, StatusCode::OK);
    assert!(after.body.contains("retired") && after.body.contains("APPROVED"));
    assert!(!after.body.contains("reviewer"));
    app.auth
        .remove_member(world.owner, w, world.member)
        .await
        .unwrap();
    let gone = cli_json(
        &app,
        "GET",
        &format!("{path}?since={}", cursor(&after)),
        &other,
        None,
    )
    .await;
    assert_eq!(gone.status, StatusCode::OK);
    assert!(gone.body.contains("generation"));
    assert!(
        !after.body.contains("UNREVIEWED"),
        "unreviewed text returned over CLI"
    );
}

// Reviewing what members propose for the team: the Memory page's queue, a
// proposal's own address and the forms that decide it.

/// A workspace whose team memories are reviewed: Ada owns it, Grace is its
/// admin, Linus and Tim are members and Mallory is none. Each is signed in
/// to the console, and a machine of Linus's and one of Tim's to the CLI's
/// lane.
struct Reviewing<'a> {
    app: &'a App,
    lab: WorkspaceId,
    ada: PersonId,
    grace: PersonId,
    linus: PersonId,
    ada_cookie: String,
    grace_cookie: String,
    linus_cookie: String,
    tim_cookie: String,
    mallory_cookie: String,
    linus_cli: String,
    tim_cli: String,
    /// The Memory page.
    page: String,
    /// The CLI's lane for the workspace's memories.
    feed: String,
}

impl<'a> Reviewing<'a> {
    async fn new(app: &'a App) -> Self {
        let (ada, lab, ada_cookie) = app.lab_of_ada().await;
        let grace = app.person("grace").await;
        let linus = app.person("linus").await;
        let tim = app.person("tim").await;
        let mallory = app.person("mallory").await;
        for (who, role) in [
            (grace, Role::Admin),
            (linus, Role::Member),
            (tim, Role::Member),
        ] {
            app.join(lab, who, role).await;
        }
        Self {
            grace_cookie: app.session(grace).await,
            linus_cookie: app.session(linus).await,
            tim_cookie: app.session(tim).await,
            mallory_cookie: app.session(mallory).await,
            linus_cli: signed_in_cli(app, linus).await,
            tim_cli: signed_in_cli(app, tim).await,
            page: ws(lab, "/memory"),
            feed: format!("/cli/v1/workspaces/{lab}/memories"),
            app,
            lab,
            ada,
            grace,
            linus,
            ada_cookie,
        }
    }

    /// The address of the proposal that is version `version` of `id`.
    fn proposal(&self, id: Uuid, version: i64) -> String {
        format!("{}?proposal={id}&version={version}", self.page)
    }

    /// The machine signed in with `token` sends `change`, which is taken.
    async fn send(&self, token: &str, change: &str) {
        let sent = cli_json(self.app, "POST", &self.feed, token, Some(change)).await;
        assert_eq!(sent.status, StatusCode::OK, "{}", sent.body);
    }

    /// Linus's machine proposes `fact` for the team, as a change of `id` from
    /// its version `base`.
    async fn propose(&self, id: Uuid, base: i64, fact: &str) {
        let change = proposal_json(id, base, fact, "proposed");
        self.send(&self.linus_cli, &change).await;
    }

    /// What Tim's machine is sent of the feed after its place `since`.
    async fn pulled(&self, since: i64) -> Reply {
        let path = format!("{}?since={since}", self.feed);
        let pulled = cli_json(self.app, "GET", &path, &self.tim_cli, None).await;
        assert_eq!(pulled.status, StatusCode::OK, "{}", pulled.body);
        pulled
    }

    /// `cookie`'s person decides the proposal that is version `version` of
    /// `id` from its own page: `intent`, with `words` when it carries an
    /// edit's.
    async fn review(
        &self,
        cookie: &str,
        intent: &str,
        (id, version): (Uuid, i64),
        words: &str,
    ) -> Reply {
        let form = review_form(intent, id, version, words);
        self.app
            .post(&self.proposal(id, version), Some(cookie), &form)
            .await
    }

    /// Two review forms for version 1 of `id`, each with its sender's
    /// cookie, sent at once. The first holds the workspace's feed and waits
    /// on the memory, which a transaction of its proposer's holds until the
    /// second waits behind the first.
    async fn at_once(&self, id: Uuid, first: (&str, &str), second: (&str, &str)) -> (Reply, Reply) {
        use telmoni_auth::test_support::{blocked_on_lock, blocked_waiters};
        let (app, at) = (self.app, self.proposal(id, 1));
        let mut held = app.auth.scoped(Some(self.linus)).await.unwrap();
        sqlx::query("SELECT id FROM memories WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *held)
            .await
            .unwrap();
        tokio::join!(app.post(&at, Some(first.0), first.1), async {
            blocked_on_lock(&app.pool, &mut held).await;
            let (second, ()) = tokio::join!(app.post(&at, Some(second.0), second.1), async {
                blocked_waiters(&app.pool, &mut held, 2).await;
                held.rollback().await.unwrap();
            });
            second
        })
    }

    /// What the workspace's memories hold, counted past the policies.
    async fn tally(&self) -> [i64; 6] {
        telmoni_auth::test_support::memory_tally(&self.app.pool, self.lab).await
    }
}

/// A personal memory as the CLI sends one, in the state a proposal for the
/// team waits in.
fn unsure_json(id: Uuid, fact: &str) -> String {
    change_json(id, 0, fact, "").replace(r#""state":"active""#, r#""state":"proposed""#)
}

/// What was written between two tallies: versions, what the team is given,
/// reviews and audit events.
fn added(before: [i64; 6], after: [i64; 6]) -> [i64; 4] {
    std::array::from_fn(|n| after[n] - before[n])
}

/// A review form as its page sends one: `intent` for the proposal that is
/// version `version` of `id`, under a request id of its own; `words` are an
/// edit's fields.
fn review_form(intent: &str, id: Uuid, version: i64, words: &str) -> String {
    format!(
        "intent={intent}&memory={id}&base={version}&request={}{words}",
        Uuid::now_v7()
    )
}

/// The fields of a form that carries an edit's words.
fn typed_words(fact: &str, reason: &str) -> String {
    format!("&fact={}&reason={}", query_value(fact), query_value(reason))
}

/// The review queue on a Memory page.
fn queue(body: &str) -> &str {
    between(body, r#"data-slot="review-queue""#, "</section>")
}

/// The card of the proposal a Memory page opened.
fn opened(body: &str) -> &str {
    between(body, r#"data-slot="proposal""#, "</section>")
}

/// How the proposal a page opened stands; it is version `version` of `id`.
fn standing(body: &str, id: Uuid, version: i64) -> &str {
    let named = format!(r#" data-proposal="{id}" data-version="{version}" data-standing=""#);
    opened(body)
        .strip_prefix(named.as_str())
        .unwrap_or_else(|| {
            panic!(
                "another proposal is opened: {}",
                start_tag(body, r#"data-slot="proposal""#)
            )
        })
        .split('"')
        .next()
        .unwrap_or_default()
}

/// The refusal on the card of the proposal a page opened.
fn refused_with(body: &str) -> &str {
    element_text(opened(body), "role=\"alert\"")
}

/// What a card says became of its proposal.
fn outcome(card: &str) -> &str {
    between(card, r#"data-slot="outcome""#, "</p>")
}

const ALREADY_REVIEWED: &str = "That proposal was reviewed already: its outcome stands.";
const CHANGED_SINCE: &str = "That proposal changed since: review what it says now.";
const USED_DIFFERENTLY: &str = "That review request was already used differently.";
const NONE_WAITING: &str = "No proposal is waiting for review.";

/// The Memory page shows whoever runs the workspace, its owner and admins,
/// what waits for review there, the longest wait first: the team's proposals,
/// their own among them, and never a personal memory or another workspace's.
/// No other member has the queue, its count or a proposal's address, their
/// own proposal's either, and a stranger is answered alike whether or not
/// the workspace or the proposal exists. A machine is sent no proposal but
/// its own person's, a reviewer's machine too.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_review_queue_is_shown_to_whoever_runs_the_workspace(pool: PgPool) {
    let app = app(pool);
    let r = Reviewing::new(&app).await;
    let [first, second, own, alone, hers_alone, elsewhere] = [(); 6].map(|()| Uuid::now_v7());
    r.propose(first, 0, "Edit the creating migration.").await;
    // Personal memories, in the very state a proposal for the team waits in:
    // a member's, and a reviewer's own, which no policy hides from her.
    r.send(&r.linus_cli, &unsure_json(alone, "Mine alone."))
        .await;
    r.propose(second, 0, "Run the gate before reporting.").await;
    let ada_cli = signed_in_cli(&app, r.ada).await;
    let hers = proposal_json(own, 0, "Name the finding in the commit.", "proposed");
    r.send(&ada_cli, &hers).await;
    r.send(&ada_cli, &unsure_json(hers_alone, "Hers alone."))
        .await;
    // Another workspace of Ada's, where Linus proposes too and Grace is not.
    let other = app
        .auth
        .create_workspace(r.ada, "Elsewhere")
        .await
        .unwrap()
        .id;
    app.join(other, r.linus, Role::Member).await;
    let theirs = proposal_json(elsewhere, 0, "Kept elsewhere.", "proposed");
    let sent = cli_json(
        &app,
        "POST",
        &format!("/cli/v1/workspaces/{other}/memories"),
        &r.linus_cli,
        Some(&theirs),
    )
    .await;
    assert_eq!(sent.status, StatusCode::OK, "{}", sent.body);

    for cookie in [&r.ada_cookie, &r.grace_cookie] {
        let page = app.get(&r.page, Some(cookie)).await;
        assert_eq!(page.status, StatusCode::OK);
        let queue = queue(&page.body);
        assert_eq!(element_text(queue, r#"data-slot="waiting""#), "3");
        assert_eq!(queue.matches("data-proposal=").count(), 3, "{queue}");
        let listed = [first, second, own].map(|id| {
            queue
                .find(&format!("data-proposal=\"{id}\" data-version=\"1\""))
                .unwrap_or_else(|| panic!("{id} is not listed"))
        });
        assert!(listed.is_sorted(), "the longest wait first");
        let row = between(queue, &format!("data-proposal=\"{first}\""), "</li>");
        let link = format!("href=\"{}\"", r.proposal(first, 1).replace('&', "&amp;"));
        for said in [
            "<bdi>Edit the creating migration.</bdi>",
            "Proposed by <bdi>linus</bdi>",
            ">preference</span>",
            "In acme/api",
            link.as_str(),
        ] {
            assert!(row.contains(said), "{said}: {row}");
        }
        assert!(!row.contains("Replaces approved wording"), "{row}");
        for hidden in ["Mine alone.", "Kept elsewhere."] {
            assert!(!page.body.contains(hidden), "{hidden}");
        }
        // Her own personal memory is hers to read, and waits for nobody.
        assert!(!queue.contains("Hers alone."), "{queue}");
        assert_eq!(
            page.body.contains("Hers alone."),
            cookie == &r.ada_cookie,
            "a personal memory is its author's alone"
        );
        // What another proposed waits in the queue, and is no memory of
        // the reviewer's own to edit or retire.
        for (id, hers) in [(first, false), (own, cookie == &r.ada_cookie)] {
            let card = format!("data-memory=\"{id}\"");
            assert_eq!(page.body.contains(&card), hers, "{id}");
        }
    }
    // The other workspace has a queue of its own, and neither opens the
    // other's proposal.
    let page = app.get(&ws(other, "/memory"), Some(&r.ada_cookie)).await;
    let theirs = queue(&page.body);
    assert_eq!(element_text(theirs, r#"data-slot="waiting""#), "1");
    assert!(
        theirs.contains("Kept elsewhere.") && !theirs.contains("migration"),
        "{theirs}"
    );
    for crossed in [
        ws(other, &format!("/memory?proposal={first}&version=1")),
        r.proposal(elsewhere, 1),
        r.proposal(hers_alone, 1),
    ] {
        let reply = app.get(&crossed, Some(&r.ada_cookie)).await;
        assert_workspace_missing(&reply, &crossed);
        assert!(!reply.body.contains("alone."), "{crossed}");
    }

    // A member has no queue; a proposal's address holds as much for one made
    // as for none, their own included.
    let made_up = Uuid::now_v7();
    for (cookie, proposes) in [(&r.linus_cookie, true), (&r.tim_cookie, false)] {
        let page = app.get(&r.page, Some(cookie)).await;
        assert_eq!(page.status, StatusCode::OK);
        for part in [
            "review-queue",
            "data-slot=\"waiting\"",
            "Waiting for review",
            "data-proposal",
            "Your memories",
            "Name the finding",
        ] {
            assert!(!page.body.contains(part), "{part}");
        }
        // His own proposals are his memories, as his personal ones are.
        for said in [
            format!("data-memory=\"{first}\""),
            "Edit the creating migration.".into(),
            "Mine alone.".into(),
        ] {
            assert_eq!(page.body.contains(&said), proposes, "{said}");
        }
        let nothing = app.get(&r.proposal(made_up, 1), Some(cookie)).await;
        assert_workspace_missing(&nothing, "a proposal nobody made");
        for id in [first, second, own] {
            let path = r.proposal(id, 1);
            let hidden = app.get(&path, Some(cookie)).await;
            assert_workspace_missing(&hidden, &path);
            let alike = hidden.body.replace(&id.to_string(), &made_up.to_string());
            assert_eq!(words(&alike), words(&nothing.body), "{path}");
        }
    }
    // A stranger learns of neither the workspace nor the proposal.
    let nowhere = WorkspaceId::generate();
    let unknown = app
        .get(
            &ws(nowhere, &format!("/memory?proposal={made_up}&version=1")),
            Some(&r.mallory_cookie),
        )
        .await;
    assert_workspace_missing(&unknown, "a workspace nobody made");
    for path in [r.proposal(first, 1), r.proposal(made_up, 1)] {
        let hidden = app.get(&path, Some(&r.mallory_cookie)).await;
        assert_workspace_missing(&hidden, &path);
        let alike = hidden
            .body
            .replace(&r.lab.to_string(), &nowhere.to_string())
            .replace(&first.to_string(), &made_up.to_string());
        assert_eq!(words(&alike), words(&unknown.body), "{path}");
    }
    let hidden = app.get(&r.page, Some(&r.mallory_cookie)).await;
    assert_workspace_missing(&hidden, &r.page);
    // An address that is misspelt says no more of one workspace than of
    // another.
    let misspelt = "/memory?proposal=nope&version=1";
    let [here, there] = [r.lab, nowhere].map(|workspace| ws(workspace, misspelt));
    let (here, there) = (
        app.get(&here, Some(&r.mallory_cookie)).await,
        app.get(&there, Some(&r.mallory_cookie)).await,
    );
    for reply in [&here, &there] {
        assert_workspace_missing(reply, misspelt);
    }
    assert_eq!(
        words(&here.body.replace(&r.lab.to_string(), &nowhere.to_string())),
        words(&there.body),
    );

    // No pull holds a proposal but its own person's: a reviewer's neither.
    let grace_cli = signed_in_cli(&app, r.grace).await;
    for (token, facts) in [
        (&grace_cli, 0),
        (&r.tim_cli, 0),
        (&ada_cli, 2),
        (&r.linus_cli, 3),
    ] {
        let pulled = cli_json(&app, "GET", &r.feed, token, None).await;
        assert_eq!(pulled.status, StatusCode::OK);
        assert_eq!(
            pulled.body.matches(r#""fact":"#).count(),
            facts,
            "{}",
            pulled.body
        );
    }
    let hers = cli_json(&app, "GET", &r.feed, &ada_cli, None).await;
    assert!(
        hers.body
            .contains(r#""fact":"Name the finding in the commit.""#),
        "{}",
        hers.body
    );

    // However many wait, the page reads them in one statement, and in no
    // more statements than it read fewer in.
    let statements = async || {
        let log = Capture::start();
        let page = app.get(&r.page, Some(&r.grace_cookie)).await;
        assert_eq!(page.status, StatusCode::OK);
        let text = log.text();
        (
            text.matches("ORDER BY p.ord, beside").count(),
            text.matches("SELECT").count(),
        )
    };
    let few = statements().await;
    for n in 0..3 {
        r.propose(Uuid::now_v7(), 0, &format!("Proposal {n}."))
            .await;
    }
    let page = app.get(&r.page, Some(&r.grace_cookie)).await;
    assert_eq!(
        element_text(queue(&page.body), r#"data-slot="waiting""#),
        "6"
    );
    assert_eq!(statements().await, few);
    assert_eq!(few.0, 1);

    // Whoever runs the workspace reviews their own proposal as any other.
    let at = r.proposal(own, 1);
    let page = app.get(&at, Some(&r.ada_cookie)).await;
    assert_eq!(standing(&page.body, own, 1), "waiting");
    assert!(opened(&page.body).contains("Proposed by <bdi>ada</bdi>"));
    let accepted = r.review(&r.ada_cookie, "accept", (own, 1), "").await;
    assert_flashed_to(&accepted, &at, "Proposal accepted.");
    let given = r.pulled(0).await;
    assert_eq!(
        given.body.matches(r#""fact":"#).count(),
        1,
        "{}",
        given.body
    );
    for said in [
        r#""fact":"Name the finding in the commit.""#,
        r#""proposer":"ada","review":{"proposal":1,"outcome":"accepted","accepted":2,"reviewer":"ada","#,
    ] {
        assert!(given.body.contains(said), "{said}: {}", given.body);
    }
    let page = app.get(&r.page, Some(&r.grace_cookie)).await;
    assert_eq!(
        element_text(queue(&page.body), r#"data-slot="waiting""#),
        "5"
    );
}

/// The queue lists the 500 that waited longest and counts every one. One
/// past them is opened and decided at its own address all the same.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_review_queue_is_cut_short_and_counts_every_proposal(pool: PgPool) {
    use telmoni_auth::{service::Stale, test_support::remembered};
    use telmoni_types::memory::{Audience, State};

    let app = app(pool);
    let r = Reviewing::new(&app).await;
    let mut last = Uuid::nil();
    for _ in 0..=500 {
        let mut change = remembered(Uuid::now_v7().into(), 0, "Use pnpm.");
        change.audience = Audience::Team;
        change.memory.state = State::Proposed;
        last = change.id.0;
        app.auth
            .write_memory(r.linus, r.lab, &change, Stale::Keep)
            .await
            .unwrap();
    }
    let page = app.get(&r.page, Some(&r.ada_cookie)).await;
    let waiting = queue(&page.body);
    assert_eq!(element_text(waiting, r#"data-slot="waiting""#), "501");
    assert_eq!(waiting.matches("data-proposal=").count(), 500);
    assert!(
        waiting.contains("The 500 waiting longest are listed, of 501.")
            && !waiting.contains(&last.to_string()),
        "the newest is past the list"
    );
    // A refused edit of the one past the list keeps what was typed.
    let at = r.proposal(last, 1);
    let typed = typed_words(&"x".repeat(600), "unsaved-draft");
    let refused = r.review(&r.ada_cookie, "amend", (last, 1), &typed).await;
    assert_eq!(standing(&refused.body, last, 1), "waiting");
    assert!(opened(&refused.body).contains("value=\"unsaved-draft\""));
    let declined = r.review(&r.ada_cookie, "decline", (last, 1), "").await;
    assert_flashed_to(&declined, &at, "Proposal declined.");
    let page = app.get(&at, Some(&r.ada_cookie)).await;
    assert_eq!(standing(&page.body, last, 1), "declined");
    let waiting = queue(&page.body);
    assert_eq!(element_text(waiting, r#"data-slot="waiting""#), "500");
    assert!(
        !waiting.contains("waiting longest are listed"),
        "all are listed"
    );
}

/// A proposal's page shows whoever reviews it what was proposed and by whom,
/// and its forms decide that version: accepted, the team is given its very
/// words; accepted in other words, those and none of its own; declined,
/// nothing. Each decision takes it off the queue and leaves at its address
/// what was decided and by whom, beside the words proposed.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_review_gives_the_team_the_words_accepted_and_no_others(pool: PgPool) {
    let app = app(pool);
    let r = Reviewing::new(&app).await;
    let [plain, reworded, unwanted] = [(); 3].map(|()| Uuid::now_v7());
    let reasoned = proposal_json(plain, 0, "Use pnpm.", "proposed").replace(
        r#""kind":"#,
        r#""reason":"The lockfile says so.","clients":["claude"],"models":["opus"],"kind":"#,
    );
    r.send(&r.linus_cli, &reasoned).await;
    r.propose(reworded, 0, "Squash the migrations.").await;
    r.propose(unwanted, 0, "Use npm.").await;

    // What waits is shown whole, with a form for each decision of it.
    let at = r.proposal(plain, 1);
    let page = app.get(&at, Some(&r.grace_cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(standing(&page.body, plain, 1), "waiting");
    let card = opened(&page.body);
    for said in [
        "Proposed by <bdi>linus</bdi>",
        "<bdi>Saved by claude on opus</bdi>, version 1, ",
        "<bdi>Use pnpm.</bdi>",
        "<bdi>The lockfile says so.</bdi>",
        ">preference</span>",
        "In acme/api",
        "· for <bdi>claude</bdi>",
        "· on <bdi>opus</bdi>",
    ] {
        assert!(card.contains(said), "{said}: {card}");
    }
    for intent in ["accept", "amend", "decline"] {
        let form = between(
            card,
            &format!(r#"name="intent" value="{intent}""#),
            "</form>",
        );
        for field in [
            format!(r#"name="memory" value="{plain}""#),
            r#"name="base" value="1""#.into(),
            r#"name="request" value=""#.into(),
        ] {
            assert!(form.contains(&field), "{intent}, {field}: {form}");
        }
    }
    assert!(
        !card.contains("data-slot=\"approved\""),
        "the team is given nothing of it yet: {card}"
    );

    // Accepted as proposed.
    let tally = r.tally().await;
    let accepted = r.review(&r.grace_cookie, "accept", (plain, 1), "").await;
    assert_flashed_to(&accepted, &at, "Proposal accepted.");
    assert_eq!(added(tally, r.tally().await), [1, 1, 1, 1]);
    let given = r.pulled(0).await;
    assert_eq!(
        given.body.matches(r#""fact":"#).count(),
        1,
        "{}",
        given.body
    );
    for said in [
        format!(r#""id":"{plain}","audience":"team","head":{{"version":2,"base":1,"#),
        r#""memory":{"fact":"Use pnpm.","reason":"The lockfile says so.","kind":"preference","#
            .into(),
        r#""clients":["claude"],"models":["opus"],"state":"active","source":{"by":"agent","client":"claude","model":"opus"}}"#
            .into(),
        r#""proposer":"linus","review":{"proposal":1,"outcome":"accepted","accepted":2,"reviewer":"grace","#
            .into(),
    ] {
        assert!(given.body.contains(&said), "{said}: {}", given.body);
    }
    let read = cursor(&given);
    let after = app.get(&at, Some(&r.ada_cookie)).await;
    assert_eq!(standing(&after.body, plain, 1), "accepted");
    let card = opened(&after.body);
    assert!(
        card.contains("<bdi>Use pnpm.</bdi>") && card.contains("<bdi>The lockfile says so.</bdi>"),
        "{card}"
    );
    let decided = outcome(card);
    assert!(
        decided.contains("Accepted as proposed by <bdi>grace</bdi>")
            && decided.contains(", as version 2. This outcome stands."),
        "{decided}"
    );
    assert!(
        !card.contains("<form") && !card.contains("data-slot=\"accepted\""),
        "{card}"
    );
    let waiting = queue(&after.body);
    assert_eq!(element_text(waiting, r#"data-slot="waiting""#), "2");
    assert!(!waiting.contains(&plain.to_string()), "{waiting}");

    // Accepted in other words.
    let at = r.proposal(reworded, 1);
    let tally = r.tally().await;
    let typed = typed_words("Edit the creating migration.", "Until the first release.");
    let accepted = r
        .review(&r.ada_cookie, "amend", (reworded, 1), &typed)
        .await;
    assert_flashed_to(&accepted, &at, "Proposal accepted.");
    assert_eq!(added(tally, r.tally().await), [1, 1, 1, 1]);
    let given = r.pulled(read).await;
    assert_eq!(
        given.body.matches(r#""fact":"#).count(),
        1,
        "{}",
        given.body
    );
    for said in [
        r#""memory":{"fact":"Edit the creating migration.","reason":"Until the first release.","kind":"preference","#,
        r#""state":"active","source":{"by":"developer"}}"#,
        r#""proposer":"linus","review":{"proposal":1,"outcome":"accepted","accepted":2,"reviewer":"ada","#,
    ] {
        assert!(given.body.contains(said), "{said}: {}", given.body);
    }
    assert!(!given.body.contains("Squash"), "{}", given.body);
    let read = cursor(&given);
    // Whoever reviews still reads the words proposed, beside those accepted.
    for cookie in [&r.ada_cookie, &r.grace_cookie] {
        let after = app.get(&at, Some(cookie)).await;
        assert_eq!(standing(&after.body, reworded, 1), "accepted");
        let card = opened(&after.body);
        let proposed = between(card, r#"data-slot="proposed""#, r#"data-slot="accepted""#);
        assert!(
            proposed.contains("Proposed, version 1")
                && proposed.contains("<bdi>Squash the migrations.</bdi>"),
            "{proposed}"
        );
        let accepted = between(card, r#"data-slot="accepted""#, r#"data-slot="outcome""#);
        assert!(
            accepted.contains("Accepted, version 2")
                && accepted.contains("<bdi>Edit the creating migration.</bdi>")
                && accepted.contains("<bdi>Until the first release.</bdi>")
                && !accepted.contains("Squash"),
            "{accepted}"
        );
        let decided = outcome(card);
        assert!(
            decided.contains("Accepted in other words by <bdi>ada</bdi>"),
            "{decided}"
        );
        assert!(!card.contains("<form"), "{card}");
    }
    let hidden = app.get(&at, Some(&r.tim_cookie)).await;
    assert_workspace_missing(&hidden, &at);

    // Declined.
    let at = r.proposal(unwanted, 1);
    let tally = r.tally().await;
    let declined = r
        .review(&r.grace_cookie, "decline", (unwanted, 1), "")
        .await;
    assert_flashed_to(&declined, &at, "Proposal declined.");
    assert_eq!(added(tally, r.tally().await), [0, 0, 1, 1]);
    assert_eq!(
        r.pulled(read).await.body,
        format!(r#"{{"memories":[],"cursor":{read},"more":false}}"#)
    );
    let after = app.get(&at, Some(&r.grace_cookie)).await;
    assert_eq!(standing(&after.body, unwanted, 1), "declined");
    let card = opened(&after.body);
    assert!(card.contains("<bdi>Use npm.</bdi>"), "{card}");
    let decided = outcome(card);
    assert!(
        decided.contains("Declined by <bdi>grace</bdi>") && !decided.contains("as version"),
        "{decided}"
    );
    assert!(
        !card.contains("<form") && !card.contains("data-slot=\"accepted\""),
        "{card}"
    );
    let waiting = queue(&after.body);
    assert!(
        waiting.contains(NONE_WAITING)
            && !waiting.contains("data-slot=\"waiting\"")
            && !waiting.contains("data-proposal"),
        "{waiting}"
    );
    let all = r.pulled(0).await;
    assert_eq!(all.body.matches(r#""fact":"#).count(), 2, "{}", all.body);
    for unsent in ["Use npm.", "Squash"] {
        assert!(!all.body.contains(unsent), "{unsent}: {}", all.body);
    }
}

/// A review form sent again, say after a lost answer, decides nothing twice:
/// it is answered as the first time. Its request used for another decision,
/// with other words or by another reviewer is refused, as is another review
/// of a proposal already reviewed; an edit the service does not take comes
/// back with what was typed. None of them writes anything.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_review_form_sent_again_decides_once(pool: PgPool) {
    let app = app(pool);
    let r = Reviewing::new(&app).await;
    let [plain, reworded, unwanted] = [(); 3].map(|()| Uuid::now_v7());
    r.propose(plain, 0, "Use pnpm.").await;
    r.propose(reworded, 0, "Squash the migrations.").await;
    r.propose(unwanted, 0, "Use npm.").await;

    // An edit the service does not take: too long a fact, then none.
    let tally = r.tally().await;
    let long = "x".repeat(600);
    for fact in [long.as_str(), " "] {
        let typed = typed_words(fact, "unsaved-draft");
        let refused = r
            .review(&r.grace_cookie, "amend", (reworded, 1), &typed)
            .await;
        assert_eq!(
            refused.status,
            StatusCode::OK,
            "shown again, not redirected"
        );
        assert_eq!(standing(&refused.body, reworded, 1), "waiting");
        let card = opened(&refused.body);
        assert_eq!(card.matches("role=\"alert\"").count(), 1, "{card}");
        if fact == long {
            assert_eq!(
                refused_with(&refused.body),
                "A fact may be at most 500 characters."
            );
        }
        assert!(
            card.contains(&format!("value=\"{fact}\"")) && card.contains("value=\"unsaved-draft\""),
            "what was typed is kept: {card}"
        );
        assert!(
            start_tag(card, "class=\"min-w-0 flex-1\"").contains(" open"),
            "the refused edit stands open: {card}"
        );
        assert!(
            card.contains("<bdi>Squash the migrations.</bdi>"),
            "the proposal is shown as it was: {card}"
        );
        assert!(queue(&refused.body).contains(&reworded.to_string()));
    }
    assert_eq!(r.tally().await, tally);
    assert!(r.pulled(0).await.body.starts_with(r#"{"memories":[],"#));

    for (id, intent, words, done) in [
        (plain, "accept", String::new(), "Proposal accepted."),
        (
            reworded,
            "amend",
            typed_words("Edit the creating migration.", ""),
            "Proposal accepted.",
        ),
        (unwanted, "decline", String::new(), "Proposal declined."),
    ] {
        let at = r.proposal(id, 1);
        let form = review_form(intent, id, 1, &words);
        let first = app.post(&at, Some(&r.grace_cookie), &form).await;
        assert_flashed_to(&first, &at, done);
        let tally = r.tally().await;
        let given = r.pulled(0).await.body;
        let again = app.post(&at, Some(&r.grace_cookie), &form).await;
        assert_flashed_to(&again, &at, done);
        // Its request for another decision, with other words, or from
        // another reviewer.
        let another = if intent == "decline" {
            "accept"
        } else {
            "decline"
        };
        let otherwise = form.replace(&format!("intent={intent}"), &format!("intent={another}"));
        let mut misused = vec![(&r.grace_cookie, otherwise), (&r.ada_cookie, form.clone())];
        if intent == "amend" {
            misused.push((&r.grace_cookie, form.replace("creating", "first")));
        }
        for (cookie, form) in &misused {
            let refused = app.post(&at, Some(cookie), form).await;
            assert_eq!(refused.status, StatusCode::OK, "{form}");
            assert_eq!(refused_with(&refused.body), USED_DIFFERENTLY, "{form}");
        }
        // Another review of it, under a request of its own.
        let late = r.review(&r.ada_cookie, another, (id, 1), "").await;
        assert_eq!(late.status, StatusCode::OK, "{intent}");
        assert_eq!(refused_with(&late.body), ALREADY_REVIEWED, "{intent}");
        assert!(!opened(&late.body).contains("<form"), "{intent}");
        assert_eq!(r.tally().await, tally, "{intent}");
        assert_eq!(r.pulled(0).await.body, given, "{intent}");
    }
}

/// New words for an accepted memory wait beside what the team is given, and
/// a decline leaves that in force. A review form made before the proposer
/// changed or withdrew the proposal decides nothing: its answer is that
/// version's own address, which says what became of it and points to the
/// version that waits now, without acting on it. An address that names no
/// proposal of this workspace's team holds nothing.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_review_form_never_decides_a_later_version(pool: PgPool) {
    let app = app(pool);
    let r = Reviewing::new(&app).await;
    let id = Uuid::now_v7();
    r.propose(id, 0, "Use pnpm.").await;
    let accepted = r.review(&r.grace_cookie, "accept", (id, 1), "").await;
    assert_flashed_to(&accepted, &r.proposal(id, 1), "Proposal accepted.");

    // New words for it wait beside what the team is given.
    r.propose(id, 2, "Use pnpm 9.").await;
    let listed = app.get(&r.page, Some(&r.ada_cookie)).await;
    let row = between(
        queue(&listed.body),
        &format!("data-proposal=\"{id}\" data-version=\"3\""),
        "</li>",
    );
    assert!(
        row.contains("<bdi>Use pnpm 9.</bdi>") && row.contains("Replaces approved wording"),
        "{row}"
    );
    let at = r.proposal(id, 3);
    let page = app.get(&at, Some(&r.ada_cookie)).await;
    assert_eq!(standing(&page.body, id, 3), "waiting");
    let card = opened(&page.body);
    let proposed = between(card, r#"data-slot="proposed""#, r#"data-slot="approved""#);
    assert!(
        proposed.contains("Proposed, version 3") && proposed.contains("<bdi>Use pnpm 9.</bdi>"),
        "{proposed}"
    );
    let approved = between(card, r#"data-slot="approved""#, "<details");
    for said in [
        "Given to the team now, version 2",
        "<bdi>Use pnpm.</bdi>",
        "Accepting this proposal replaces what the team is given now.",
    ] {
        assert!(approved.contains(said), "{said}: {approved}");
    }
    assert_eq!(card.matches(r#"name="base" value="3""#).count(), 3);
    // The first proposal's address keeps its outcome, and points to what
    // waits now.
    let old = app.get(&r.proposal(id, 1), Some(&r.ada_cookie)).await;
    assert_eq!(standing(&old.body, id, 1), "accepted");
    let card = opened(&old.body);
    let now = between(card, r#"data-slot="waiting-now""#, "</p>");
    assert!(
        now.contains(&format!("href=\"{}\"", at.replace('&', "&amp;")))
            && now.contains("Open version 3"),
        "{now}"
    );
    assert!(!card.contains("<form"), "{card}");

    // Its proposer changes it while a reviewer has version 3 open.
    r.propose(id, 3, "Use pnpm 10.").await;
    let tally = r.tally().await;
    for (intent, words) in [
        ("accept", String::new()),
        ("amend", typed_words("Use pnpm 9, always.", "")),
        ("decline", String::new()),
    ] {
        let stale = r.review(&r.ada_cookie, intent, (id, 3), &words).await;
        assert_eq!(stale.status, StatusCode::OK, "shown again, not redirected");
        assert_eq!(standing(&stale.body, id, 3), "superseded", "{intent}");
        assert_eq!(refused_with(&stale.body), CHANGED_SINCE, "{intent}");
        let card = opened(&stale.body);
        assert!(
            card.contains("<bdi>Use pnpm 9.</bdi>") && !card.contains("<form"),
            "{intent}: {card}"
        );
        assert!(
            outcome(card).contains("Its proposer changed it: this version was never reviewed."),
            "{intent}: {card}"
        );
        let now = between(card, r#"data-slot="waiting-now""#, "</p>");
        assert!(now.contains("Open version 4"), "{intent}: {now}");
    }
    assert_eq!(r.tally().await, tally);
    let given = r.pulled(0).await;
    assert!(
        given.body.contains(r#""fact":"Use pnpm.""#) && !given.body.contains("Use pnpm 9"),
        "{}",
        given.body
    );
    let waiting = app.get(&r.page, Some(&r.ada_cookie)).await;
    let waiting = queue(&waiting.body);
    assert!(
        waiting.contains(&format!("data-proposal=\"{id}\" data-version=\"4\""))
            && waiting.matches("data-proposal=").count() == 1,
        "the newest alone waits: {waiting}"
    );

    // Declined, the replacement leaves what the team is given in force.
    let at = r.proposal(id, 4);
    let declined = r.review(&r.grace_cookie, "decline", (id, 4), "").await;
    assert_flashed_to(&declined, &at, "Proposal declined.");
    let given = r.pulled(0).await;
    assert_eq!(
        given.body.matches(r#""fact":"#).count(),
        1,
        "{}",
        given.body
    );
    for said in [r#""head":{"version":2,"base":1,"#, r#""fact":"Use pnpm.""#] {
        assert!(given.body.contains(said), "{said}: {}", given.body);
    }
    let old = app.get(&r.proposal(id, 1), Some(&r.ada_cookie)).await;
    assert!(!opened(&old.body).contains("data-slot=\"waiting-now\""));

    // Proposed again, then withdrawn while a reviewer has it open.
    r.propose(id, 4, "Use pnpm 11.").await;
    let at = r.proposal(id, 5);
    let page = app.get(&at, Some(&r.ada_cookie)).await;
    assert_eq!(standing(&page.body, id, 5), "waiting");
    let withdrawal = proposal_json(id, 5, "Use pnpm 11.", "retired");
    r.send(&r.linus_cli, &withdrawal).await;
    let tally = r.tally().await;
    for intent in ["accept", "decline"] {
        let late = r.review(&r.ada_cookie, intent, (id, 5), "").await;
        assert_eq!(late.status, StatusCode::OK, "{intent}");
        assert_eq!(standing(&late.body, id, 5), "withdrawn", "{intent}");
        assert_eq!(refused_with(&late.body), CHANGED_SINCE, "{intent}");
        let card = opened(&late.body);
        assert!(
            outcome(card).contains("Its proposer withdrew it: this version was never reviewed.")
                && !card.contains("<form")
                && !card.contains("data-slot=\"waiting-now\""),
            "{intent}: {card}"
        );
        assert!(queue(&late.body).contains(NONE_WAITING), "{intent}");
    }
    assert_eq!(r.tally().await, tally);
    // The version changed earlier still says so, and no longer points on.
    let old = app.get(&r.proposal(id, 3), Some(&r.ada_cookie)).await;
    assert_eq!(standing(&old.body, id, 3), "superseded");
    assert!(!opened(&old.body).contains("data-slot=\"waiting-now\""));

    // No address but a proposal's opens anything: not what an acceptance or
    // a withdrawal made, a version never made, or a personal memory.
    let alone = Uuid::now_v7();
    r.send(&r.linus_cli, &change_json(alone, 0, "Mine alone.", ""))
        .await;
    for (named, version) in [
        (id, 2),
        (id, 6),
        (id, 7),
        (id, 0),
        (id, -1),
        (alone, 1),
        (Uuid::now_v7(), 1),
    ] {
        let path = r.proposal(named, version);
        let reply = app.get(&path, Some(&r.ada_cookie)).await;
        assert_workspace_missing(&reply, &path);
        assert!(!reply.body.contains("Mine alone."), "{path}");
    }
    let half = format!("{}?proposal={id}", r.page);
    let reply = app.get(&half, Some(&r.ada_cookie)).await;
    assert_workspace_missing(&reply, &half);
    for misspelt in [
        "?proposal=nope&version=1".to_owned(),
        format!("?proposal={id}&version=one"),
    ] {
        let reply = app
            .get(&format!("{}{misspelt}", r.page), Some(&r.ada_cookie))
            .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{misspelt}");
    }
    let unnamed = app
        .get(&format!("{}?version=1", r.page), Some(&r.ada_cookie))
        .await;
    assert_eq!(unnamed.status, StatusCode::OK);
    assert!(!unnamed.body.contains("data-slot=\"proposal\""));

    // Its proposer leaves, and his memories with him, while a reviewer has
    // his newest proposal open: its form is answered as its address is.
    let last = Uuid::now_v7();
    r.propose(last, 0, "Use pnpm 12.").await;
    let at = r.proposal(last, 1);
    let page = app.get(&at, Some(&r.grace_cookie)).await;
    assert_eq!(standing(&page.body, last, 1), "waiting");
    let removed = app
        .post(
            &ws(r.lab, "/members"),
            Some(&r.ada_cookie),
            &format!("intent=remove&person={}", r.linus),
        )
        .await;
    assert_eq!(removed.status, StatusCode::SEE_OTHER, "{}", removed.body);
    let tally = r.tally().await;
    for intent in ["accept", "decline"] {
        let gone = r.review(&r.grace_cookie, intent, (last, 1), "").await;
        assert_workspace_missing(&gone, intent);
        assert!(!gone.body.contains("pnpm"), "{intent}");
    }
    let reply = app.get(&at, Some(&r.grace_cookie)).await;
    assert_workspace_missing(&reply, &at);
    assert_eq!(r.tally().await, tally);
}

/// A review form is decided by who its sender is when it arrives. A member
/// decides nothing, their own proposal neither; nor does an admin made a
/// member, or removed, since the page with its forms was shown. Each is
/// shown nothing of the proposal, which waits on.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_review_form_is_refused_once_its_sender_may_not_review(pool: PgPool) {
    let app = app(pool);
    let r = Reviewing::new(&app).await;
    let id = Uuid::now_v7();
    r.propose(id, 0, "Use pnpm.").await;
    let at = r.proposal(id, 1);
    let members = ws(r.lab, "/members");
    let refuses = async |cookie: &str, who: &str| {
        let tally = r.tally().await;
        for (intent, words) in [
            ("accept", String::new()),
            ("amend", typed_words("Use pnpm 9.", "")),
            ("decline", String::new()),
        ] {
            let refused = r.review(cookie, intent, (id, 1), &words).await;
            assert_workspace_missing(&refused, who);
            assert!(!refused.body.contains("pnpm"), "{who}, {intent}");
        }
        assert_eq!(r.tally().await, tally, "{who}");
    };
    refuses(&r.linus_cookie, "its proposer").await;
    refuses(&r.tim_cookie, "a teammate").await;

    // Grace has the proposal open, with its forms, when Ada makes her a
    // member.
    let page = app.get(&at, Some(&r.grace_cookie)).await;
    assert_eq!(standing(&page.body, id, 1), "waiting");
    assert!(opened(&page.body).contains(r#"name="intent" value="accept""#));
    let role = |role: &str| format!("intent=role&person={}&role={role}", r.grace);
    let demoted = app
        .post(&members, Some(&r.ada_cookie), &role("member"))
        .await;
    assert_eq!(demoted.status, StatusCode::SEE_OTHER, "{}", demoted.body);
    refuses(&r.grace_cookie, "an admin made a member").await;
    let page = app.get(&r.page, Some(&r.grace_cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        !page.body.contains("review-queue") && !page.body.contains("pnpm"),
        "a member has no queue"
    );

    // An admin again, with the proposal open, when Ada removes her.
    let promoted = app
        .post(&members, Some(&r.ada_cookie), &role("admin"))
        .await;
    assert_eq!(promoted.status, StatusCode::SEE_OTHER, "{}", promoted.body);
    let page = app.get(&at, Some(&r.grace_cookie)).await;
    assert_eq!(standing(&page.body, id, 1), "waiting");
    let removed = app
        .post(
            &members,
            Some(&r.ada_cookie),
            &format!("intent=remove&person={}", r.grace),
        )
        .await;
    assert_eq!(removed.status, StatusCode::SEE_OTHER, "{}", removed.body);
    refuses(&r.grace_cookie, "an admin removed").await;

    // It waited through all of it, and whoever still runs the workspace
    // decides it.
    assert!(r.pulled(0).await.body.starts_with(r#"{"memories":[],"#));
    let page = app.get(&r.page, Some(&r.ada_cookie)).await;
    assert_eq!(
        element_text(queue(&page.body), r#"data-slot="waiting""#),
        "1"
    );
    let accepted = r.review(&r.ada_cookie, "accept", (id, 1), "").await;
    assert_flashed_to(&accepted, &at, "Proposal accepted.");
}

/// A workspace that takes no write still shows whoever runs it what waits
/// and what was decided. It takes no decision, and not the retry of one made
/// before either: each form comes back on its proposal with the restriction
/// and what was typed, and nothing is written.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_restricted_workspace_shows_its_reviews_and_takes_none(pool: PgPool) {
    let open = app(pool.clone());
    let r = Reviewing::new(&open).await;
    let [waits, decided] = [(); 2].map(|()| Uuid::now_v7());
    r.propose(waits, 0, "Use pnpm.").await;
    r.propose(decided, 0, "Use npm.").await;
    // One is decided, and the other's page shown, before the workspace
    // stops taking writes.
    let done = review_form("decline", decided, 1, "");
    let declined = open
        .post(&r.proposal(decided, 1), Some(&r.ada_cookie), &done)
        .await;
    assert_flashed_to(&declined, &r.proposal(decided, 1), "Proposal declined.");
    let at = r.proposal(waits, 1);
    let page = open.get(&at, Some(&r.grace_cookie)).await;
    assert_eq!(standing(&page.body, waits, 1), "waiting");

    let app = App::new(
        Auth::new(pool.clone(), None, Arc::new(RestrictedWorkspaces)),
        pool,
    );
    let restriction = "This workspace is read-only until activated.";
    let tally = r.tally().await;
    for (intent, words) in [
        ("accept", String::new()),
        ("amend", typed_words("Use pnpm 9.", "unsaved-draft")),
        ("decline", String::new()),
    ] {
        let form = review_form(intent, waits, 1, &words);
        let refused = app.post(&at, Some(&r.grace_cookie), &form).await;
        assert_eq!(refused.status, StatusCode::OK, "{intent}");
        assert_eq!(standing(&refused.body, waits, 1), "waiting", "{intent}");
        assert_eq!(refused_with(&refused.body), restriction, "{intent}");
        let card = opened(&refused.body);
        assert_eq!(
            card.contains("value=\"Use pnpm 9.\"") && card.contains("value=\"unsaved-draft\""),
            intent == "amend",
            "{intent}: {card}"
        );
    }
    // The retry of a decision made before is refused as well.
    let retried = app
        .post(&r.proposal(decided, 1), Some(&r.ada_cookie), &done)
        .await;
    assert_eq!(retried.status, StatusCode::OK);
    assert_eq!(refused_with(&retried.body), restriction);
    assert_eq!(standing(&retried.body, decided, 1), "declined");
    assert_eq!(r.tally().await, tally);
    assert!(r.pulled(0).await.body.starts_with(r#"{"memories":[],"#));

    // Reading goes on, for whoever runs it and nobody else.
    let page = app.get(&r.page, Some(&r.ada_cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(between(&page.body, "role=\"status\"", "</div>").contains(restriction));
    let waiting = queue(&page.body);
    assert_eq!(element_text(waiting, r#"data-slot="waiting""#), "1");
    assert!(waiting.contains(&waits.to_string()), "{waiting}");
    let hidden = app.get(&at, Some(&r.tim_cookie)).await;
    assert_workspace_missing(&hidden, &at);
    let page = app.get(&r.page, Some(&r.tim_cookie)).await;
    assert!(!page.body.contains("review-queue"));
}

/// A review form reaches the one proposal its fields name, in the workspace
/// whose page took it, for a sender who reviews there. Another workspace's
/// memory, a personal one, a version that is no proposal, a field that is no
/// id, a form from another site or one without a session changes nothing
/// anywhere; a memory's own forms stay its author's.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_review_form_reaches_only_the_proposal_it_names(pool: PgPool) {
    use telmoni_auth::test_support::memory_tally;

    let app = app(pool);
    let r = Reviewing::new(&app).await;
    // Eve's workspace, where Ada is a member and Linus proposes too.
    let eve = app.person("eve").await;
    let other = app
        .auth
        .create_workspace(eve, "Elsewhere")
        .await
        .unwrap()
        .id;
    app.join(other, r.ada, Role::Member).await;
    app.join(other, r.linus, Role::Member).await;
    // And another of Ada's own, where she reviews what Linus proposes.
    let annex = app.auth.create_workspace(r.ada, "Annex").await.unwrap().id;
    app.join(annex, r.linus, Role::Member).await;
    let [ours, theirs, annexed, alone, hers_alone] = [(); 5].map(|()| Uuid::now_v7());
    r.propose(ours, 0, "Use pnpm.").await;
    r.send(&r.linus_cli, &change_json(alone, 0, "Mine alone.", ""))
        .await;
    let ada_cli = signed_in_cli(&app, r.ada).await;
    r.send(&ada_cli, &unsure_json(hers_alone, "Hers alone."))
        .await;
    for (workspace, id) in [(other, theirs), (annex, annexed)] {
        let sent = cli_json(
            &app,
            "POST",
            &format!("/cli/v1/workspaces/{workspace}/memories"),
            &r.linus_cli,
            Some(&proposal_json(id, 0, "Kept elsewhere.", "proposed")),
        )
        .await;
        assert_eq!(sent.status, StatusCode::OK, "{}", sent.body);
    }
    let tallies = async || {
        [
            r.tally().await,
            memory_tally(&app.pool, other).await,
            memory_tally(&app.pool, annex).await,
        ]
    };
    let before = tallies().await;
    let their_page = ws(other, "/memory");
    let annex_page = ws(annex, "/memory");
    let nowhere = ws(WorkspaceId::generate(), "/memory");
    let at = r.proposal(ours, 1);

    // Each is answered as an address that holds nothing.
    let mut forms = Vec::new();
    for (intent, words) in [
        ("accept", String::new()),
        ("amend", typed_words("Hijacked.", "")),
        ("decline", String::new()),
    ] {
        forms.extend([
            // Another workspace's proposal, sent to this one's page: one
            // she may not read there, and one she reviews there.
            (
                &r.ada_cookie,
                &r.page,
                review_form(intent, theirs, 1, &words),
            ),
            (
                &r.ada_cookie,
                &r.page,
                review_form(intent, annexed, 1, &words),
            ),
            // This one's, sent to the page of another she runs.
            (
                &r.ada_cookie,
                &annex_page,
                review_form(intent, ours, 1, &words),
            ),
            // This one's and its own, sent to a page where she reviews nothing.
            (
                &r.ada_cookie,
                &their_page,
                review_form(intent, ours, 1, &words),
            ),
            (
                &r.ada_cookie,
                &their_page,
                review_form(intent, theirs, 1, &words),
            ),
            (
                &r.ada_cookie,
                &nowhere,
                review_form(intent, ours, 1, &words),
            ),
            // A personal memory, her own that waits for nobody too, and
            // versions that are no proposal.
            (
                &r.ada_cookie,
                &r.page,
                review_form(intent, alone, 1, &words),
            ),
            (
                &r.ada_cookie,
                &r.page,
                review_form(intent, hers_alone, 1, &words),
            ),
            (&r.ada_cookie, &r.page, review_form(intent, ours, 2, &words)),
            (&r.ada_cookie, &r.page, review_form(intent, ours, 0, &words)),
            (
                &r.ada_cookie,
                &r.page,
                review_form(intent, ours, -1, &words),
            ),
            // A stranger, here and where no workspace is.
            (
                &r.mallory_cookie,
                &r.page,
                review_form(intent, ours, 1, &words),
            ),
            (
                &r.mallory_cookie,
                &nowhere,
                review_form(intent, ours, 1, &words),
            ),
        ]);
    }
    for (cookie, page, form) in &forms {
        let reply = app.post(page, Some(cookie), form).await;
        assert_workspace_missing(&reply, form);
        for private in ["pnpm", "Kept elsewhere", "Mine alone", "Hers alone"] {
            assert!(!reply.body.contains(private), "{private}: {form}");
        }
    }
    // The memory's own forms stay its author's.
    for own in ["edit", "retire"] {
        let form = review_form(own, ours, 1, &typed_words("Hijacked.", ""));
        let reply = app.post(&r.page, Some(&r.ada_cookie), &form).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{form}");
        assert!(!reply.body.contains("pnpm"), "{form}");
    }
    // A field that is no id, or no decision, is no form of this page's.
    let good = review_form("accept", ours, 1, "");
    let request = good.rsplit_once('=').expect("a request id").1;
    for (field, bad) in [
        (format!("memory={ours}"), "memory=nope".to_owned()),
        ("base=1".into(), "base=one".into()),
        ("base=1".into(), "base=1.5".into()),
        ("base=1".into(), "base=99999999999999999999".into()),
        (format!("request={request}"), "request=nope".into()),
        (format!("&request={request}"), String::new()),
        ("intent=accept".into(), "intent=approve".into()),
    ] {
        let form = good.replace(&field, &bad);
        assert_ne!(form, good, "{field}");
        let reply = app.post(&at, Some(&r.ada_cookie), &form).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{form}");
    }
    // From another site, or with no session.
    let crossed = app
        .post_from("https://evil.example", &at, Some(&r.ada_cookie), &good)
        .await;
    assert_eq!(crossed.status, StatusCode::FORBIDDEN);
    let signed_out = app.post(&at, None, &good).await;
    assert_eq!(signed_out.status, StatusCode::SEE_OTHER);
    assert_eq!(
        signed_out.location(),
        Some(format!("/auth/login?return_to={}", query_value(&at)).as_str())
    );

    assert_eq!(tallies().await, before, "nothing was written anywhere");
    let page = app.get(&at, Some(&r.ada_cookie)).await;
    assert_eq!(standing(&page.body, ours, 1), "waiting");
    assert!(r.pulled(0).await.body.starts_with(r#"{"memories":[],"#));

    // The fields say what is decided, whatever address the form was sent to.
    let accepted = app
        .post(&r.proposal(alone, 7), Some(&r.ada_cookie), &good)
        .await;
    assert_flashed_to(&accepted, &at, "Proposal accepted.");
    let after = tallies().await;
    assert_eq!(added(before[0], after[0]), [1, 1, 1, 1]);
    assert_eq!(after[1..], before[1..]);

    // A request id used for one proposal decides another as its form says,
    // and leaves the first's outcome as it was.
    let next = Uuid::now_v7();
    r.propose(next, 0, "Use pnpm 9.").await;
    let reused = good
        .replace(&ours.to_string(), &next.to_string())
        .replace("intent=accept", "intent=decline");
    let declined = app.post(&at, Some(&r.ada_cookie), &reused).await;
    assert_flashed_to(&declined, &r.proposal(next, 1), "Proposal declined.");
    let page = app.get(&at, Some(&r.ada_cookie)).await;
    assert_eq!(standing(&page.body, ours, 1), "accepted");
    let again = app.post(&at, Some(&r.ada_cookie), &good).await;
    assert_flashed_to(&again, &at, "Proposal accepted.");
    let given = r.pulled(0).await;
    assert_eq!(
        given.body.matches(r#""fact":"#).count(),
        1,
        "{}",
        given.body
    );
    assert!(given.body.contains(r#""fact":"Use pnpm.""#));
}

/// Two reviewers who decide one version at once record one outcome,
/// whichever way each decided. The other is shown it, and nothing is
/// written, given to the team or recorded twice; one reviewer's form sent
/// twice at once decides once.
#[sqlx::test(migrations = "../auth/migrations")]
async fn two_reviewers_of_one_version_record_one_outcome(pool: PgPool) {
    use telmoni_auth::test_support::logged;

    let app = app(pool);
    let r = Reviewing::new(&app).await;
    for (first, second, recorded, done) in [
        ("accept", "decline", "accepted", "Proposal accepted."),
        ("decline", "accept", "declined", "Proposal declined."),
        ("accept", "accept", "accepted", "Proposal accepted."),
    ] {
        let id = Uuid::now_v7();
        r.propose(id, 0, "Use pnpm.").await;
        let tally = r.tally().await;
        let given = r.pulled(0).await.body.matches(r#""fact":"#).count();
        let (won, lost) = r
            .at_once(
                id,
                (&r.ada_cookie, &review_form(first, id, 1, "")),
                (&r.grace_cookie, &review_form(second, id, 1, "")),
            )
            .await;
        assert_flashed_to(&won, &r.proposal(id, 1), done);
        assert_eq!(lost.status, StatusCode::OK, "shown again, not redirected");
        assert_eq!(refused_with(&lost.body), ALREADY_REVIEWED, "{first}");
        assert_eq!(standing(&lost.body, id, 1), recorded, "{first}");
        let card = opened(&lost.body);
        assert!(
            outcome(card).contains("by <bdi>ada</bdi>") && !card.contains("<form"),
            "{first}: {card}"
        );
        let made = i64::from(first == "accept");
        assert_eq!(
            added(tally, r.tally().await),
            [made, made, 1, 1],
            "one version and one publication if accepted, one review, one event"
        );
        let now = r.pulled(0).await.body.matches(r#""fact":"#).count();
        assert_eq!(now, given + usize::from(first == "accept"), "{first}");
    }
    // One form sent twice at once, as a second press sends it, decides
    // once, and both are answered that it did.
    let id = Uuid::now_v7();
    r.propose(id, 0, "Use pnpm.").await;
    let tally = r.tally().await;
    let form = review_form("accept", id, 1, "");
    let pressed = (r.ada_cookie.as_str(), form.as_str());
    let (first, second) = r.at_once(id, pressed, pressed).await;
    for reply in [&first, &second] {
        assert_flashed_to(reply, &r.proposal(id, 1), "Proposal accepted.");
    }
    assert_eq!(added(tally, r.tally().await), [1, 1, 1, 1]);
    assert_eq!(logged(&app.pool, r.lab, "memory.accepted").await, 3);
    assert_eq!(logged(&app.pool, r.lab, "memory.declined").await, 1);
}

/// A proposal for the team goes from its proposer's machine to a teammate's
/// by a review in the console, and no other way. It waits in the reviewers'
/// queue and in no pull of the teammate's; the words a reviewer accepts in
/// its place are all the teammate is sent, under the proposer's and the
/// reviewer's names, and a decline sends nothing. An admin made a member
/// while the page stood open decides nothing, and of two reviewers at once
/// one does. Each decision is one audit event in its reviewer's name, and no
/// log line holds a word of any of it.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_team_proposal_is_reviewed_through_the_console(pool: PgPool) {
    use telmoni_auth::test_support::logged;

    let app = app(pool);
    let r = Reviewing::new(&app).await;
    let log = Capture::start();
    let [edited, unwanted, kept] = [(); 3].map(|()| Uuid::now_v7());
    let nothing_new = |read: i64| format!(r#"{{"memories":[],"cursor":{read},"more":false}}"#);

    // Proposed from a machine, it waits in the reviewers' queue, and in no
    // pull of a teammate's.
    r.propose(edited, 0, "Squash the migrations.").await;
    for cookie in [&r.ada_cookie, &r.grace_cookie] {
        let listed = app.get(&r.page, Some(cookie)).await;
        let row = between(
            queue(&listed.body),
            &format!("data-proposal=\"{edited}\" data-version=\"1\""),
            "</li>",
        );
        assert!(
            row.contains("<bdi>Squash the migrations.</bdi>")
                && row.contains("Proposed by <bdi>linus</bdi>"),
            "{row}"
        );
    }
    let before = r.pulled(0).await;
    assert_eq!(before.body, nothing_new(0));
    let read = cursor(&before);

    // A reviewer opens it and accepts it in other words.
    let at = r.proposal(edited, 1);
    let page = app.get(&at, Some(&r.grace_cookie)).await;
    assert_eq!(standing(&page.body, edited, 1), "waiting");
    let typed = typed_words("Edit the creating migration.", "Until the first release.");
    let accepted = r
        .review(&r.grace_cookie, "amend", (edited, 1), &typed)
        .await;
    assert_flashed_to(&accepted, &at, "Proposal accepted.");
    // The teammate is sent the words accepted, and none of the proposal's.
    let sent = r.pulled(read).await;
    assert_eq!(sent.body.matches(r#""fact":"#).count(), 1, "{}", sent.body);
    for said in [
        format!(r#""id":"{edited}","audience":"team","head":{{"version":2,"base":1,"#),
        r#""memory":{"fact":"Edit the creating migration.","reason":"Until the first release.","kind":"preference","#
            .into(),
        r#""state":"active","source":{"by":"developer"}}"#.into(),
        r#""proposer":"linus","review":{"proposal":1,"outcome":"accepted","accepted":2,"reviewer":"grace","#
            .into(),
    ] {
        assert!(sent.body.contains(&said), "{said}: {}", sent.body);
    }
    assert!(!sent.body.contains("Squash"), "{}", sent.body);
    assert!(cursor(&sent) > read, "his place moved on");
    let read = cursor(&sent);
    // The queue is empty, and the old address says what was decided.
    let after = app.get(&at, Some(&r.ada_cookie)).await;
    assert_eq!(standing(&after.body, edited, 1), "accepted");
    let card = opened(&after.body);
    assert!(
        outcome(card).contains("Accepted in other words by <bdi>grace</bdi>")
            && card.contains("<bdi>Squash the migrations.</bdi>")
            && card.contains("<bdi>Edit the creating migration.</bdi>")
            && !card.contains("<form"),
        "{card}"
    );
    assert!(queue(&after.body).contains(NONE_WAITING));

    // A decline sends the teammate nothing and leaves his place where it
    // was; the proposer's own machine learns of it.
    r.propose(unwanted, 0, "Use npm.").await;
    let at = r.proposal(unwanted, 1);
    let declined = r.review(&r.ada_cookie, "decline", (unwanted, 1), "").await;
    assert_flashed_to(&declined, &at, "Proposal declined.");
    assert_eq!(r.pulled(read).await.body, nothing_new(read));
    let after = app.get(&at, Some(&r.grace_cookie)).await;
    assert_eq!(standing(&after.body, unwanted, 1), "declined");
    assert!(outcome(opened(&after.body)).contains("Declined by <bdi>ada</bdi>"));
    assert!(queue(&after.body).contains(NONE_WAITING));
    let own = cli_json(&app, "GET", &r.feed, &r.linus_cli, None).await;
    assert!(
        own.body
            .contains(r#""review":{"proposal":1,"outcome":"declined","reviewer":"ada","#),
        "{}",
        own.body
    );

    // An admin made a member while the proposal stood open decides nothing.
    r.propose(kept, 0, "Run the gate first.").await;
    let at = r.proposal(kept, 1);
    let page = app.get(&at, Some(&r.grace_cookie)).await;
    assert_eq!(standing(&page.body, kept, 1), "waiting");
    let members = ws(r.lab, "/members");
    let role = |role: &str| format!("intent=role&person={}&role={role}", r.grace);
    let demoted = app
        .post(&members, Some(&r.ada_cookie), &role("member"))
        .await;
    assert_eq!(demoted.status, StatusCode::SEE_OTHER, "{}", demoted.body);
    let tally = r.tally().await;
    let late = r.review(&r.grace_cookie, "accept", (kept, 1), "").await;
    assert_workspace_missing(&late, &at);
    assert!(!late.body.contains("Run the gate"));
    assert_eq!(r.tally().await, tally);
    assert_eq!(r.pulled(read).await.body, nothing_new(read));

    // An admin again, she and the owner decide it at once: one of them does.
    let promoted = app
        .post(&members, Some(&r.ada_cookie), &role("admin"))
        .await;
    assert_eq!(promoted.status, StatusCode::SEE_OTHER, "{}", promoted.body);
    let tally = r.tally().await;
    let (won, lost) = r
        .at_once(
            kept,
            (&r.ada_cookie, &review_form("accept", kept, 1, "")),
            (&r.grace_cookie, &review_form("decline", kept, 1, "")),
        )
        .await;
    assert_flashed_to(&won, &at, "Proposal accepted.");
    assert_eq!(lost.status, StatusCode::OK, "shown again, not redirected");
    assert_eq!(refused_with(&lost.body), ALREADY_REVIEWED);
    assert_eq!(standing(&lost.body, kept, 1), "accepted");
    assert_eq!(added(tally, r.tally().await), [1, 1, 1, 1]);
    let sent = r.pulled(read).await;
    assert_eq!(sent.body.matches(r#""fact":"#).count(), 1, "{}", sent.body);
    for said in [
        r#""fact":"Run the gate first.""#,
        r#""proposer":"linus","review":{"proposal":1,"outcome":"accepted","accepted":2,"reviewer":"ada","#,
    ] {
        assert!(sent.body.contains(said), "{said}: {}", sent.body);
    }
    assert!(cursor(&sent) > read, "his place moved on");
    // Read from the start, the feed holds the two accepted, oldest first.
    let all = r.pulled(0).await;
    assert_eq!(cursor(&all), cursor(&sent));
    let places = [edited, kept].map(|id| {
        all.body
            .find(&format!(r#""id":"{id}""#))
            .unwrap_or_else(|| panic!("{id} was not sent"))
    });
    assert!(places.is_sorted(), "{}", all.body);
    assert_eq!(all.body.matches(r#""fact":"#).count(), 2, "{}", all.body);

    // Each decision is one audit event in its reviewer's name; a refused
    // form is none.
    assert_eq!(logged(&app.pool, r.lab, "memory.accepted").await, 2);
    assert_eq!(logged(&app.pool, r.lab, "memory.declined").await, 1);
    let audit = app.get(&ws(r.lab, "/audit-log"), Some(&r.ada_cookie)).await;
    assert_eq!(audit.status, StatusCode::OK);
    for (action, id, who, said, detail) in [
        (
            "memory.accepted",
            edited,
            r.grace,
            "Accepted a memory for the team",
            ", version 1, accepted as version 2",
        ),
        (
            "memory.declined",
            unwanted,
            r.ada,
            "Declined a memory for the team",
            ", version 1",
        ),
        (
            "memory.accepted",
            kept,
            r.ada,
            "Accepted a memory for the team",
            ", version 1, accepted as version 2",
        ),
    ] {
        let rows: Vec<_> = audit
            .body
            .split("<tr ")
            .filter(|row| {
                row.starts_with(&format!("data-action=\"{action}\""))
                    && row.contains(&id.to_string())
            })
            .collect();
        let [row] = rows.as_slice() else {
            panic!("{} events of {action} name {id}", rows.len())
        };
        for held in [said.to_owned(), who.to_string(), format!("{id}{detail}<")] {
            assert!(row.contains(&held), "{held}: {row}");
        }
    }

    let text = log.text();
    for id in [edited, kept] {
        assert!(
            text.lines().any(|line| {
                line.contains("event=\"memory.accepted\"")
                    && line.contains(&format!("memory_id={id}"))
            }),
            "the acceptance of {id} is logged by its id"
        );
    }
    for private in [
        "Squash",
        "migration",
        "first release",
        "npm",
        "gate first",
        "@example.com",
        "linus",
        "grace",
    ] {
        assert!(!text.contains(private), "{private} was logged");
    }
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn the_memory_page_credits_the_reviewers_edit(pool: PgPool) {
    let app = app(pool);
    let r = Reviewing::new(&app).await;
    let id = Uuid::now_v7();
    r.propose(id, 0, "Initial words").await;
    let response = r
        .review(
            &r.grace_cookie,
            "amend",
            (id, 1),
            &typed_words("Reviewer words", ""),
        )
        .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let page = app.get(&r.page, Some(&r.linus_cookie)).await;
    let card = between(&page.body, &format!("data-memory=\"{id}\""), "</li>");
    assert!(card.contains("Reviewer words"));
    assert!(card.contains("Edited and accepted by <bdi>grace</bdi>"));
    assert!(
        !card.contains("Written by you"),
        "author credited for reviewer rewrite"
    );
    // A delayed machine still working from the original proposal makes the
    // approval a competing version. Its attribution must follow it there.
    r.propose(id, 1, "From another machine").await;
    let page = app.get(&r.page, Some(&r.linus_cookie)).await;
    let conflict = between(&page.body, r#"data-slot="conflict""#, "</ul>");
    assert!(conflict.contains("Edited and accepted by <bdi>grace</bdi>"));
    assert!(conflict.contains("Given to the team now"));
    assert_eq!(page.body.matches("Reviewer words").count(), 1);
    assert!(!conflict.contains("Written by you"));
}

/// The credit belongs to the edit that made that version alone: a later
/// replacement another reviewer accepted unchanged is its author's, and a
/// personal rewrite is never a reviewer's. No machine is sent the credit.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_memory_page_credits_only_the_edit_that_made_a_version(pool: PgPool) {
    let app = app(pool);
    let r = Reviewing::new(&app).await;
    let id = Uuid::now_v7();
    r.propose(id, 0, "Agent words").await;
    let amended = r
        .review(
            &r.grace_cookie,
            "amend",
            (id, 1),
            &typed_words("Grace words", ""),
        )
        .await;
    assert_eq!(amended.status, StatusCode::SEE_OTHER);
    let rewrite = review_form("edit", id, 2, &typed_words("Linus words", ""));
    let rewritten = app.post(&r.page, Some(&r.linus_cookie), &rewrite).await;
    assert_eq!(rewritten.status, StatusCode::SEE_OTHER);
    let accepted = r.review(&r.ada_cookie, "accept", (id, 3), "").await;
    assert_eq!(accepted.status, StatusCode::SEE_OTHER);
    let mine = Uuid::now_v7();
    r.send(&r.linus_cli, &change_json(mine, 0, "Personal words", ""))
        .await;
    let personal = review_form("edit", mine, 1, &typed_words("Personal rewrite", ""));
    let saved = app.post(&r.page, Some(&r.linus_cookie), &personal).await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER);
    let page = app.get(&r.page, Some(&r.linus_cookie)).await;
    let card = between(&page.body, &format!("data-memory=\"{id}\""), "</li>");
    assert!(
        card.contains("<bdi>Written by you</bdi> · Accepted by <bdi>ada</bdi>"),
        "{card}"
    );
    let own = between(&page.body, &format!("data-memory=\"{mine}\""), "</li>");
    for card in [card, own] {
        assert!(!card.contains("Edited and accepted"), "{card}");
    }
    let author = cli_json(&app, "GET", &r.feed, &r.linus_cli, None).await;
    let teammate = r.pulled(0).await;
    for body in [&author.body, &teammate.body] {
        assert!(
            body.contains("Linus words") && !body.contains("edited_by"),
            "{body}"
        );
    }
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn the_memory_page_distinguishes_declined_and_waiting_replacements(pool: PgPool) {
    let app = app(pool);
    let r = Reviewing::new(&app).await;
    let id = Uuid::now_v7();
    r.propose(id, 0, "Still published").await;
    assert_eq!(
        r.review(&r.grace_cookie, "accept", (id, 1), "")
            .await
            .status,
        StatusCode::SEE_OTHER
    );
    r.propose(id, 2, "New draft").await;
    assert_eq!(
        r.review(&r.grace_cookie, "decline", (id, 3), "")
            .await
            .status,
        StatusCode::SEE_OTHER
    );
    let feed = cli_json(&app, "GET", &r.feed, &r.linus_cli, None).await;
    assert!(feed.body.contains("Still published") && feed.body.contains("declined"));
    let page = app.get(&r.page, Some(&r.linus_cookie)).await;
    let card = between(&page.body, &format!("data-memory=\"{id}\""), "</li>");
    assert!(card.contains("New draft"));
    assert!(card.contains(r#"data-state="proposed""#));
    assert!(
        card.contains(">declined</span>") && !card.contains(">proposed</span>"),
        "the declined version should be badged declined"
    );
    assert!(card.contains("Declined by <bdi>grace</bdi>"));
    assert!(card.contains("Still published"));
    assert!(!card.contains("Review pending"));
    r.propose(id, 3, "Another attempt").await;
    let page = app.get(&r.page, Some(&r.linus_cookie)).await;
    let card = between(&page.body, &format!("data-memory=\"{id}\""), "</li>");
    assert!(card.contains("Review pending") && card.contains("Still published"));
    assert!(card.contains(r#"data-state="proposed""#));
    assert!(
        card.contains(">proposed</span>") && !card.contains(">declined</span>"),
        "a new proposal should be badged proposed"
    );
    assert!(!card.contains("Declined by"));
    assert_eq!(
        r.review(&r.ada_cookie, "accept", (id, 4), "").await.status,
        StatusCode::SEE_OTHER
    );
    let page = app.get(&r.page, Some(&r.linus_cookie)).await;
    let card = between(&page.body, &format!("data-memory=\"{id}\""), "</li>");
    assert!(card.contains("Accepted by <bdi>ada</bdi>") && card.contains("Saved by"));
    assert!(!card.contains("Still published"));
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn the_memory_page_resolves_a_concurrent_cli_edit(pool: PgPool) {
    let app = app(pool);
    let r = Reviewing::new(&app).await;
    let id = Uuid::now_v7();
    r.send(&r.linus_cli, &change_json(id, 0, "Before", ""))
        .await;
    let page = app.get(&r.page, Some(&r.linus_cookie)).await;
    assert!(page.body.contains("name=\"base\" value=\"1\""));
    r.send(&r.linus_cli, &change_json(id, 1, "Concurrent", ""))
        .await;
    let words = typed_words("Resolved", "Explanation");
    let refused = app
        .post(
            &r.page,
            Some(&r.linus_cookie),
            &review_form("edit", id, 1, &words),
        )
        .await;
    for expected in [
        telmoni_auth::service::STALE_FORM,
        "Concurrent",
        "Resolved",
        "Explanation",
        "name=\"base\" value=\"2\"",
    ] {
        assert!(refused.body.contains(expected), "{expected}");
    }
    let saved = app
        .post(
            &r.page,
            Some(&r.linus_cookie),
            &review_form("edit", id, 2, &words),
        )
        .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER);
    let feed = cli_json(&app, "GET", &r.feed, &r.linus_cli, None).await;
    assert!(
        feed.body.contains("Resolved")
            && feed.body.contains("Explanation")
            && feed.body.contains("\"version\":3")
    );
    assert_eq!(
        telmoni_auth::test_support::logged(&app.pool, r.lab, "memory.changed").await,
        2
    );
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn the_memory_page_shows_where_each_conflicting_version_applies(pool: PgPool) {
    let app = app(pool);
    let r = Reviewing::new(&app).await;
    let id = Uuid::now_v7();
    r.send(&r.linus_cli, &change_json(id, 0, "Before", ""))
        .await;
    let rival = change_json(id, 1, "Keep this", "")
        .replace("acme/api", "acme/worker")
        .replace(
            r#""kind":"preference""#,
            r#""kind":"decision","clients":["editor"],"models":["compact"]"#,
        );
    r.send(&r.linus_cli, &rival).await;
    r.send(&r.linus_cli, &change_json(id, 1, "Keep this", ""))
        .await;
    let page = app.get(&r.page, Some(&r.linus_cookie)).await;
    assert!(page.body.contains("data-slot=\"conflict\"") && page.body.contains("acme/api"));
    let form = review_form("edit", id, 3, &typed_words("Keep this", ""));
    assert_eq!(
        app.post(&r.page, Some(&r.linus_cookie), &form).await.status,
        StatusCode::SEE_OTHER
    );
    let feed = cli_json(&app, "GET", &r.feed, &r.linus_cli, None).await;
    assert!(
        feed.body.contains("acme/api")
            && feed.body.contains(r#""rivals":[]"#)
            && !feed.body.contains("acme/worker")
    );
    let conflict = between(&page.body, r#"data-slot="conflict""#, "</ul>");
    for field in ["acme/worker", "decision", "editor", "compact"] {
        assert!(conflict.contains(field), "rival missing {field}");
    }
}

// MCP clients: OAuth's sign-in, the consent page and a workspace's endpoint.

/// Where the test's client takes its person back to.
const CLIENT_REDIRECT: &str = "http://127.0.0.1:7777/callback";
/// The test client's PKCE verifier.
const VERIFIER: &str = "a-pkce-verifier-of-at-least-forty-three-characters";

/// A JSON answer's string field `name`.
fn json_field<'a>(body: &'a str, name: &str) -> &'a str {
    between(body, &format!("\"{name}\":\""), "\"")
}

/// A workspace's MCP endpoint, as a client names it.
fn mcp_resource(workspace: WorkspaceId) -> String {
    format!("{BASE}/mcp/{workspace}")
}

/// A client registered as `name`, sending people back to [`CLIENT_REDIRECT`]: its id.
async fn registered_client(app: &App, name: &str) -> String {
    let body = format!(r#"{{"client_name":"{name}","redirect_uris":["{CLIENT_REDIRECT}"]}}"#);
    let reply = app
        .send(
            "POST",
            "/oauth/register",
            &[],
            Some(("application/json", &body)),
        )
        .await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    json_field(&reply.body, "client_id").to_owned()
}

/// The consent's query for `client` to reach `workspace`, with state `state`.
fn authorize_query(client: &str, workspace: WorkspaceId, state: &str) -> String {
    format!(
        "response_type=code&client_id={client}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&state={state}&resource={}",
        query_value(CLIENT_REDIRECT),
        telmoni_auth_provider::pkce_challenge(VERIFIER).unwrap(),
        query_value(&mcp_resource(workspace)),
    )
}

/// The value of `name` in the query of `url`, still encoded.
fn query_param(url: &str, name: &str) -> Option<String> {
    let (_, query) = url.split_once('?')?;
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.to_owned())
}

/// The consent answered `intent` by the browser `cookie`: the answer.
async fn consent(app: &App, cookie: &str, intent: &str, query: &str) -> Reply {
    app.post(
        "/oauth/authorize",
        Some(cookie),
        &format!("intent={intent}&{query}"),
    )
    .await
}

/// A code `cookie`'s person gave `client` for `workspace`.
async fn approved_code(app: &App, cookie: &str, client: &str, workspace: WorkspaceId) -> String {
    let reply = consent(
        app,
        cookie,
        "allow",
        &authorize_query(client, workspace, "s1"),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let to = reply.location().unwrap();
    assert!(to.starts_with(&format!("{CLIENT_REDIRECT}?")), "{to}");
    assert_eq!(query_param(to, "state").as_deref(), Some("s1"));
    assert_eq!(query_param(to, "iss"), Some(query_value(BASE)));
    query_param(to, "code").expect("no code")
}

/// A token request of `form`, as a native client sends it: no cookie, no origin.
async fn token_request(app: &App, form: &str) -> Reply {
    app.send("POST", "/oauth/token", &[], Some((FORM, form)))
        .await
}

/// `code` traded for tokens, proven by `verifier`.
async fn redeemed(
    app: &App,
    client: &str,
    code: &str,
    verifier: &str,
    workspace: WorkspaceId,
) -> Reply {
    token_request(
        app,
        &format!(
            "grant_type=authorization_code&client_id={client}&code={}&redirect_uri={}&code_verifier={verifier}&resource={}",
            query_value(code),
            query_value(CLIENT_REDIRECT),
            query_value(&mcp_resource(workspace)),
        ),
    )
    .await
}

/// `refresh` traded for a new pair.
async fn refreshed(app: &App, client: &str, refresh: &str) -> Reply {
    token_request(
        app,
        &format!(
            "grant_type=refresh_token&client_id={client}&refresh_token={}",
            query_value(refresh)
        ),
    )
    .await
}

/// An access and a refresh token.
struct McpTokens {
    access: String,
    refresh: String,
}

fn tokens_of(reply: &Reply) -> McpTokens {
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.cache_control(), Some(NO_STORE));
    assert_eq!(reply.header("pragma"), Some("no-cache"));
    assert!(reply.body.contains(r#""token_type":"Bearer""#));
    assert!(reply.body.contains(r#""scope":"mcp""#));
    McpTokens {
        access: json_field(&reply.body, "access_token").to_owned(),
        refresh: json_field(&reply.body, "refresh_token").to_owned(),
    }
}

/// `client` connected to `workspace` by the browser `cookie`'s person.
async fn connected_client(
    app: &App,
    cookie: &str,
    client: &str,
    workspace: WorkspaceId,
) -> McpTokens {
    let code = approved_code(app, cookie, client, workspace).await;
    tokens_of(&redeemed(app, client, &code, VERIFIER, workspace).await)
}

/// MCP's opening request.
const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"probe","version":"1"}}}"#;

/// `initialize` posted to `workspace`'s endpoint with `headers` besides MCP's own.
async fn mcp_call(app: &App, workspace: WorkspaceId, headers: &[(&str, &str)]) -> Reply {
    let mut all = vec![("accept", "application/json, text/event-stream")];
    all.extend_from_slice(headers);
    app.send(
        "POST",
        &format!("/mcp/{workspace}"),
        &all,
        Some(("application/json", INITIALIZE)),
    )
    .await
}

/// `initialize` with `token` as its bearer.
async fn mcp_as(app: &App, workspace: WorkspaceId, token: &str) -> Reply {
    let bearer = format!("Bearer {token}");
    mcp_call(app, workspace, &[("authorization", &bearer)]).await
}

/// Whether `reply` is the endpoint's 401, with `error` if one is named.
fn mcp_refused(reply: &Reply, workspace: WorkspaceId, error: Option<&str>) -> bool {
    let challenge = format!(
        r#"Bearer resource_metadata="{BASE}/.well-known/oauth-protected-resource/mcp/{workspace}", scope="mcp""#
    );
    let challenge = match error {
        Some(error) => format!(r#"{challenge}, error="{error}""#),
        None => challenge,
    };
    reply.status == StatusCode::UNAUTHORIZED
        && reply.header("www-authenticate") == Some(challenge.as_str())
        && reply.cache_control() == Some(NO_STORE)
}

/// A client finds how to sign in from the endpoint's 401, registers, is let in
/// by a member on the consent page, trades the code for tokens and reaches the
/// workspace as that member; the token reaches no other workspace, refreshing
/// replaces both tokens, and revoking it on the Privacy page ends it; no token
/// or code is ever logged.
#[sqlx::test(migrations = "../auth/migrations")]
async fn an_mcp_client_connects_through_consent_and_reaches_one_workspace(pool: PgPool) {
    let app = app(pool);
    let acme = app.peopled("Acme").await;
    let other = app.peopled("Other").await;
    let ws = acme.workspace_id;
    let log = Capture::start();

    // Discovery: the 401 points at the resource's metadata, which names this site.
    let anonymous = mcp_call(&app, ws, &[]).await;
    assert!(mcp_refused(&anonymous, ws, None), "{:?}", anonymous.headers);
    let resource = app
        .get(
            &format!("/.well-known/oauth-protected-resource/mcp/{ws}"),
            None,
        )
        .await;
    assert_eq!(resource.status, StatusCode::OK);
    assert_eq!(json_field(&resource.body, "resource"), mcp_resource(ws));
    assert!(
        resource
            .body
            .contains(&format!(r#""authorization_servers":["{BASE}"]"#))
    );
    let server = app
        .get("/.well-known/oauth-authorization-server", None)
        .await;
    assert_eq!(server.status, StatusCode::OK);
    assert_eq!(json_field(&server.body, "issuer"), BASE);
    for (field, value) in [
        ("authorization_endpoint", format!("{BASE}/oauth/authorize")),
        ("token_endpoint", format!("{BASE}/oauth/token")),
        ("registration_endpoint", format!("{BASE}/oauth/register")),
    ] {
        assert_eq!(json_field(&server.body, field), value);
    }
    assert!(
        server
            .body
            .contains(r#""code_challenge_methods_supported":["S256"]"#)
    );
    assert!(
        server
            .body
            .contains(r#""token_endpoint_auth_methods_supported":["none"]"#)
    );

    // The consent: signed out, it asks for a sign-in; signed in, it names
    // the client as text, the workspace and where the person goes back to.
    let client = registered_client(&app, "<b>Editor</b>").await;
    let query = authorize_query(&client, ws, "s1");
    let signed_out = app.get(&format!("/oauth/authorize?{query}"), None).await;
    assert!(signed_out.status.is_redirection() && signed_out.location().is_some());
    assert_eq!(signed_out.header("x-frame-options"), Some("DENY"));
    let page = app
        .get(
            &format!("/oauth/authorize?{query}"),
            Some(&acme.member_cookie),
        )
        .await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.header("x-frame-options"), Some("DENY"));
    assert_eq!(page.cache_control(), Some(NO_STORE));
    assert!(page.body.contains("&lt;b&gt;Editor&lt;/b&gt;") && !page.body.contains("<b>Editor"));
    assert!(page.body.contains(r#"<bdi data-workspace="">Acme</bdi>"#));
    assert!(page.body.contains("up to 90 days"));
    assert!(page.body.contains("http://127.0.0.1:7777"));
    assert!(page.body.contains(r#"value="allow""#));

    // A code is spent by its first trade, right or wrong.
    let code = approved_code(&app, &acme.member_cookie, &client, ws).await;
    let wrong = redeemed(&app, &client, &code, &format!("{VERIFIER}x"), ws).await;
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST);
    assert_eq!(json_field(&wrong.body, "error"), "invalid_grant");
    let spent = redeemed(&app, &client, &code, VERIFIER, ws).await;
    assert_eq!(json_field(&spent.body, "error"), "invalid_grant");
    let code = approved_code(&app, &acme.member_cookie, &client, ws).await;
    let issued = redeemed(&app, &client, &code, VERIFIER, ws).await;
    assert_eq!(issued.cache_control(), Some(NO_STORE));
    assert!(issued.body.contains(r#""expires_in":3600,"#));
    let lifetime: bool =
        sqlx::query_scalar("SELECT expires_at = created_at + interval '90 days' FROM mcp_grants")
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert!(lifetime, "the grant lasts as long as the consent page says");
    let tokens = tokens_of(&issued);
    assert!(tokens.access.starts_with("tma_") && tokens.refresh.starts_with("tmr_"));

    // The endpoint speaks MCP to the token's workspace, and to nothing else,
    // not even another workspace of the same member's.
    app.join(other.workspace_id, acme.member, Role::Member)
        .await;
    let reached = mcp_as(&app, ws, &tokens.access).await;
    assert_eq!(reached.status, StatusCode::OK, "{}", reached.body);
    assert!(
        reached.body.contains(r#""name":"telmoni""#),
        "{}",
        reached.body
    );
    assert_eq!(reached.cache_control(), Some(NO_STORE));
    let elsewhere = mcp_as(&app, other.workspace_id, &tokens.access).await;
    assert!(mcp_refused(
        &elsewhere,
        other.workspace_id,
        Some("invalid_token")
    ));
    let cli = signed_in_cli(&app, acme.member).await;
    assert!(mcp_refused(
        &mcp_as(&app, ws, &cli).await,
        ws,
        Some("invalid_token")
    ));
    let browser = mcp_call(&app, ws, &[("cookie", &acme.member_cookie)]).await;
    assert!(mcp_refused(&browser, ws, None));

    // Only this site's own name is served, not even another loopback one.
    let bearer = format!("Bearer {}", tokens.access);
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("http://localhost:3000/mcp/{ws}"))
        .header("host", "localhost:3000")
        .header("authorization", &bearer)
        .header("accept", "application/json, text/event-stream")
        .header("content-type", "application/json")
        .body(Body::from(INITIALIZE))
        .unwrap();
    let forged = Reply::read(app.router.handle(request).await).await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);

    // Refreshing replaces both tokens.
    let renewed = tokens_of(&refreshed(&app, &client, &tokens.refresh).await);
    assert!(mcp_refused(
        &mcp_as(&app, ws, &tokens.access).await,
        ws,
        Some("invalid_token")
    ));
    let replayed = refreshed(&app, &client, &tokens.refresh).await;
    assert_eq!(json_field(&replayed.body, "error"), "invalid_grant");
    assert_eq!(
        mcp_as(&app, ws, &renewed.access).await.status,
        StatusCode::OK
    );

    // The person sees the client under Privacy and revokes it there.
    let privacy = app
        .get("/settings/privacy", Some(&acme.member_cookie))
        .await;
    assert!(privacy.body.contains("&lt;b&gt;Editor&lt;/b&gt;"));
    let grant = between(&privacy.body, "data-grant=\"", "\"").to_owned();
    assert!(
        !app.get("/settings/privacy", Some(&acme.owner_cookie))
            .await
            .body
            .contains("data-grant=")
    );
    let theirs = app
        .post(
            "/settings/privacy",
            Some(&acme.owner_cookie),
            &format!("intent=revoke&grant={grant}"),
        )
        .await;
    assert_eq!(
        mcp_as(&app, ws, &renewed.access).await.status,
        StatusCode::OK
    );
    assert!(!theirs.flashed("That client's access ended."));
    let revoked = app
        .post(
            "/settings/privacy",
            Some(&acme.member_cookie),
            &format!("intent=revoke&grant={grant}"),
        )
        .await;
    assert!(revoked.flashed("That client's access ended."));
    assert!(mcp_refused(
        &mcp_as(&app, ws, &renewed.access).await,
        ws,
        Some("invalid_token")
    ));
    let after = refreshed(&app, &client, &renewed.refresh).await;
    assert_eq!(json_field(&after.body, "error"), "invalid_grant");

    let text = log.text();
    for secret in [
        &tokens.access,
        &tokens.refresh,
        &renewed.access,
        &renewed.refresh,
        &code,
    ] {
        assert!(!text.contains(secret.as_str()), "a secret was logged");
    }
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn mcp_notifications_match_the_guide(pool: PgPool) {
    let app = app(pool);
    let acme = app.peopled("Lab").await;
    let ws = acme.workspace_id;
    let client = registered_client(&app, "Editor").await;
    let tokens = connected_client(&app, &acme.member_cookie, &client, ws).await;
    let initialized = mcp_as(&app, ws, &tokens.access).await;
    assert_eq!(initialized.status, StatusCode::OK);
    assert!(
        initialized
            .header("content-type")
            .is_some_and(|value| value.starts_with("application/json"))
    );
    let reply = app
        .send(
            "POST",
            &format!("/mcp/{ws}"),
            &[
                ("authorization", &format!("Bearer {}", tokens.access)),
                ("accept", "application/json, text/event-stream"),
                ("mcp-protocol-version", "2025-06-18"),
            ],
            Some((
                "application/json",
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            )),
        )
        .await;
    assert_eq!(reply.status, StatusCode::ACCEPTED);
    assert!(reply.body.is_empty());
    let guide = app.get("/docs/mcp", None).await;
    assert_eq!(guide.status, StatusCode::OK);
    assert!(guide.body.contains("202 Accepted with no body"));
}

/// The consent page answers a request it cannot trust without following it,
/// sends any other fault back to the client in OAuth's words, and gives no
/// code for a workspace the person is not in.
#[sqlx::test(migrations = "../auth/migrations")]
async fn the_consent_page_refuses_what_it_cannot_grant(pool: PgPool) {
    let app = app(pool);
    let acme = app.peopled("Acme").await;
    let other = app.peopled("Other").await;
    let ws = acme.workspace_id;
    let client = registered_client(&app, "Editor").await;
    let cookie = acme.member_cookie.as_str();
    let page = async |query: &str| {
        app.get(&format!("/oauth/authorize?{query}"), Some(cookie))
            .await
    };
    let good = authorize_query(&client, ws, "s1");

    // Unknown client, or an address it never registered or left out: no
    // link out at all.
    for query in [
        good.replace(&client, &Uuid::now_v7().to_string()),
        good.replace(
            &format!("&redirect_uri={}", query_value(CLIENT_REDIRECT)),
            "",
        ),
        good.replace(
            &query_value(CLIENT_REDIRECT),
            &query_value("https://evil.test/callback"),
        ),
    ] {
        let shown = page(&query).await;
        assert_eq!(shown.status, StatusCode::OK);
        assert!(shown.body.contains("role=\"alert\""));
        for out in [
            "href=\"https://evil.test",
            "href=\"http://127.0.0.1:7777",
            "data-destination",
            "value=\"allow\"",
        ] {
            assert!(!shown.body.contains(out), "{out}");
        }
        let posted = consent(&app, cookie, "allow", &query).await;
        assert!(!posted.location().unwrap().contains("code="));
    }

    // Faults the client can hear go back to it, with its state.
    for (query, error) in [
        (
            good.replace("response_type=code", "response_type=token"),
            "unsupported_response_type",
        ),
        (
            good.replace("code_challenge_method=S256", "code_challenge_method=plain"),
            "invalid_request",
        ),
        (
            good.replace(
                &query_value(&mcp_resource(ws)),
                &query_value("https://elsewhere.test/mcp"),
            ),
            "invalid_target",
        ),
    ] {
        let posted = consent(&app, cookie, "allow", &query).await;
        let to = posted.location().unwrap();
        assert!(to.starts_with(CLIENT_REDIRECT), "{to}");
        assert_eq!(query_param(to, "error").as_deref(), Some(error));
        assert_eq!(query_param(to, "state").as_deref(), Some("s1"));
        assert!(query_param(to, "code").is_none());
    }

    // Another workspace's member gets no consent and no code.
    let foreign = authorize_query(&client, other.workspace_id, "s1");
    assert!(page(&foreign).await.body.contains("not a member"));
    let posted = consent(&app, cookie, "allow", &foreign).await;
    assert!(!posted.location().unwrap().contains("code="));
    let codes: i64 = sqlx::query_scalar("SELECT count(*) FROM mcp_codes")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(codes, 0);

    // Cancelling tells the client so.
    let denied = consent(&app, cookie, "deny", &good).await;
    let to = denied.location().unwrap();
    assert_eq!(query_param(to, "error").as_deref(), Some("access_denied"));
    assert!(query_param(to, "code").is_none());

    // A cross-site post is turned away before it is read.
    let forged = app
        .post_from(
            "https://evil.test",
            "/oauth/authorize",
            Some(cookie),
            &format!("intent=allow&{good}"),
        )
        .await;
    assert!(!forged.location().is_some_and(|to| to.contains("code=")));
    let codes: i64 = sqlx::query_scalar("SELECT count(*) FROM mcp_codes")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(codes, 0);
}

/// Registration takes only public clients that send people back to HTTPS,
/// loopback HTTP or an app's own scheme, and five addresses at most.
#[sqlx::test(migrations = "../auth/migrations")]
async fn mcp_registration_takes_only_public_clients_with_safe_addresses(pool: PgPool) {
    let app = app(pool);
    let register = async |body: &str| {
        app.send(
            "POST",
            "/oauth/register",
            &[],
            Some(("application/json", body)),
        )
        .await
    };
    for (uri, kept) in [
        ("https://client.test/callback", true),
        ("http://localhost:4000/cb", true),
        ("http://[::1]:4000/cb", true),
        ("com.example.editor:/callback", true),
        ("http://client.test/callback", false),
        ("javascript:alert(1)", false),
        ("data:text/html,hi", false),
        ("https://client.test/callback#frag", false),
        ("https://user@client.test/callback", false),
    ] {
        let reply = register(&format!(r#"{{"redirect_uris":["{uri}"]}}"#)).await;
        assert_eq!(
            reply.status == StatusCode::CREATED,
            kept,
            "{uri}: {}",
            reply.body
        );
        if !kept {
            assert_eq!(json_field(&reply.body, "error"), "invalid_redirect_uri");
        }
    }
    let six = vec![format!("\"{CLIENT_REDIRECT}\""); 6].join(",");
    let reply = register(&format!(r#"{{"redirect_uris":[{six}]}}"#)).await;
    assert_eq!(json_field(&reply.body, "error"), "invalid_redirect_uri");
    for metadata in [
        r#""token_endpoint_auth_method":"client_secret_basic""#,
        r#""grant_types":["client_credentials"]"#,
        r#""response_types":["token"]"#,
    ] {
        let reply = register(&format!(
            r#"{{"redirect_uris":["{CLIENT_REDIRECT}"],{metadata}}}"#
        ))
        .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_eq!(json_field(&reply.body, "error"), "invalid_client_metadata");
    }
    // The answer names the client as it is kept.
    let unnamed = register(&format!(r#"{{"redirect_uris":["{CLIENT_REDIRECT}"]}}"#)).await;
    assert_eq!(unnamed.status, StatusCode::CREATED);
    assert_eq!(unnamed.cache_control(), Some(NO_STORE));
    assert_eq!(json_field(&unnamed.body, "client_name"), "Unnamed client");
    let padded = register(&format!(
        r#"{{"client_name":"  Editor  ","redirect_uris":["{CLIENT_REDIRECT}"]}}"#
    ))
    .await;
    assert_eq!(json_field(&padded.body, "client_name"), "Editor");
}

/// The token endpoint answers each fault in OAuth's words: a token for one
/// workspace is not traded for another's, and an expired code, access token
/// or grant is refused.
#[sqlx::test(migrations = "../auth/migrations")]
async fn mcp_tokens_end_when_they_expire_or_are_traded_for_elsewhere(pool: PgPool) {
    let app = app(pool);
    let acme = app.peopled("Acme").await;
    let other = app.peopled("Other").await;
    let ws = acme.workspace_id;
    let client = registered_client(&app, "Editor").await;
    let cookie = acme.member_cookie.as_str();

    let code = approved_code(&app, cookie, &client, ws).await;
    let elsewhere = redeemed(&app, &client, &code, VERIFIER, other.workspace_id).await;
    assert_eq!(json_field(&elsewhere.body, "error"), "invalid_grant");
    let unknown = token_request(&app, "grant_type=authorization_code&code=x").await;
    assert_eq!(unknown.status, StatusCode::UNAUTHORIZED);
    assert_eq!(json_field(&unknown.body, "error"), "invalid_client");
    let grant = token_request(&app, &format!("grant_type=password&client_id={client}")).await;
    assert_eq!(json_field(&grant.body, "error"), "unsupported_grant_type");
    let target = token_request(
        &app,
        &format!(
            "grant_type=refresh_token&client_id={client}&refresh_token=x&resource={}",
            query_value("https://elsewhere.test/mcp")
        ),
    )
    .await;
    assert_eq!(json_field(&target.body, "error"), "invalid_target");

    let code = approved_code(&app, cookie, &client, ws).await;
    sqlx::query("UPDATE mcp_codes SET expires_at = now() - interval '1 second'")
        .execute(&app.pool)
        .await
        .unwrap();
    let late = redeemed(&app, &client, &code, VERIFIER, ws).await;
    assert_eq!(json_field(&late.body, "error"), "invalid_grant");

    let tokens = connected_client(&app, cookie, &client, ws).await;
    let stolen = refreshed(
        &app,
        &registered_client(&app, "Thief").await,
        &tokens.refresh,
    )
    .await;
    assert_eq!(json_field(&stolen.body, "error"), "invalid_grant");
    sqlx::query("UPDATE mcp_grants SET access_expires_at = now() - interval '1 second'")
        .execute(&app.pool)
        .await
        .unwrap();
    assert!(mcp_refused(
        &mcp_as(&app, ws, &tokens.access).await,
        ws,
        Some("invalid_token")
    ));
    let renewed = tokens_of(&refreshed(&app, &client, &tokens.refresh).await);
    assert_eq!(
        mcp_as(&app, ws, &renewed.access).await.status,
        StatusCode::OK
    );
    sqlx::query("UPDATE mcp_grants SET expires_at = now() - interval '1 second'")
        .execute(&app.pool)
        .await
        .unwrap();
    let lapsed = refreshed(&app, &client, &renewed.refresh).await;
    assert_eq!(json_field(&lapsed.body, "error"), "invalid_grant");
}

/// Leaving a workspace ends every client connected to it as that member.
#[sqlx::test(migrations = "../auth/migrations")]
async fn leaving_a_workspace_ends_its_mcp_clients(pool: PgPool) {
    let app = app(pool);
    let acme = app.peopled("Acme").await;
    let ws = acme.workspace_id;
    let client = registered_client(&app, "Editor").await;
    let tokens = connected_client(&app, &acme.member_cookie, &client, ws).await;
    assert_eq!(
        mcp_as(&app, ws, &tokens.access).await.status,
        StatusCode::OK
    );
    app.auth
        .remove_member(acme.member, ws, acme.member)
        .await
        .unwrap();
    assert!(mcp_refused(
        &mcp_as(&app, ws, &tokens.access).await,
        ws,
        Some("invalid_token")
    ));
    let after = refreshed(&app, &client, &tokens.refresh).await;
    assert_eq!(json_field(&after.body, "error"), "invalid_grant");
    let privacy = app
        .get("/settings/privacy", Some(&acme.member_cookie))
        .await;
    assert!(
        privacy
            .body
            .contains("No MCP client is connected to your workspaces.")
    );
}
