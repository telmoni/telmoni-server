//! [`main`] serves, or with `migrate` applies the schema as the tables'
//! owner and exits; [`router`] combines browser, CLI and MCP routes. Each
//! deployment supplies its own [`Parts`].

mod health;
mod request_log;
mod router;
mod startup;

pub use router::router;
pub use startup::main;
pub use telmoni_api::request::Proxies;
pub use telmoni_console::{Mail, Pages, SettingsLink, Website, ui};

use std::{path::Path, sync::Arc, time::Instant};

use anyhow::Context;
pub use sqlx::migrate::Migrator;
use sqlx::{
    ConnectOptions, PgPool,
    migrate::MigrateError,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use telmoni_auth::{Auth, Entitlements, NoLimits, service::DeletionCodes};
use telmoni_auth_provider::SignIn;
use telmoni_mail::MailSender;
use telmoni_oidc::{Oidc, OidcConfig};
use telmoni_types::millis;

/// The public guides shipped with this server version.
pub const BUNDLED_DOCS: &str = include_str!(concat!(env!("OUT_DIR"), "/llms-full.txt"));

/// A setting from the environment, trimmed: unset and blank are both `None`,
/// and a value that is no text is refused, without quoting it.
pub fn setting(name: &str) -> anyhow::Result<Option<String>> {
    Ok(raw_setting(name)?.filter(|value| !value.is_empty()))
}

fn raw_setting(name: &str) -> anyhow::Result<Option<String>> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value.trim().to_owned())),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => anyhow::bail!("{name} must contain text"),
    }
}

/// A setting that is `true` or `false`, and false when `get` finds none.
fn switch(
    get: impl Fn(&str) -> anyhow::Result<Option<String>>,
    name: &str,
) -> anyhow::Result<bool> {
    get(name)?
        .map_or(Ok(false), |value| value.parse())
        .with_context(|| format!("{name} must be true or false"))
}

/// What a build may replace; `None` is off. The core's own build is
/// [`Parts::from_env`]; another installs limits, its own sign-in
/// and mail transport. A build's own schema is the migrator it hands [`main`].
pub struct Parts {
    /// Optional assistant text and deployment-specific console links.
    pub pages: Pages,
    pub entitlements: Arc<dyn Entitlements>,
    /// `None`: sign-in is off.
    pub sign_in: Option<Arc<dyn SignIn>>,
    /// `None`: invitations are links to pass on, not mail.
    pub mail: Option<Arc<dyn MailSender>>,
    /// Every account deletion takes a mailed code, and one without a verified
    /// address is refused. Otherwise a code is asked for whenever mail goes
    /// and the address is verified. Needs `mail`.
    pub deletion_code_required: bool,
}

impl Default for Parts {
    /// Nothing installed: no limits, and every other part off.
    fn default() -> Self {
        Self {
            pages: Pages::default(),
            entitlements: Arc::new(NoLimits),
            sign_in: None,
            mail: None,
            deletion_code_required: false,
        }
    }
}

impl Parts {
    /// The core's own build uses the bundled guides unless `AGENT_DOCS_FILE`
    /// supplies a replacement, and serves the website unless `DISABLE_WEBSITE`
    /// is true. It checks the guides and mail settings before discovering the
    /// configured OpenID Connect provider.
    ///
    /// # Errors
    /// A setting refused, or a provider that cannot be discovered.
    pub async fn from_env(settings: &Settings) -> anyhow::Result<Self> {
        let mut pages = match setting("AGENT_DOCS_FILE")? {
            Some(path) => Pages::from_file(Path::new(&path))?,
            None => Pages::from_text(BUNDLED_DOCS)?,
        };
        if !switch(setting, "DISABLE_WEBSITE")? {
            pages = pages.with_local_website();
        }
        let oidc = OidcConfig::from_settings(setting, settings.public_url())?;
        let mail = telmoni_mail::smtp(setting)?;
        let sign_in = match oidc {
            Some(config) => Some(discover(config).await?),
            None => {
                tracing::warn!(
                    event = "server.sign_in_off",
                    "OIDC_* is not set: sign-in is off"
                );
                None
            }
        };
        Ok(Self {
            pages,
            sign_in,
            mail,
            ..Self::default()
        })
    }
}

/// The OIDC provider `config` names, discovered now.
async fn discover(config: OidcConfig) -> anyhow::Result<Arc<dyn SignIn>> {
    let started = Instant::now();
    let oidc = Oidc::discover(config)
        .await
        .context("discovering the OIDC provider OIDC_ISSUER names")?;
    tracing::info!(
        event = "server.sign_in_ready",
        duration_ms = millis(started.elapsed()),
        "sign-in through OIDC"
    );
    Ok(Arc::new(oidc))
}

/// What serving reads, checked before anything is touched:
/// `APP_DATABASE_URL`, the `telmoni_app` login every request uses, which
/// row-level security binds; `APP_DATABASE_MAX_CONNECTIONS`; and
/// `AUTH_DISABLE_SIGNUP`. Serving never reads `DATABASE_URL`, the tables'
/// owner: that is `migrate`'s alone.
pub struct Settings {
    app: PgConnectOptions,
    connections: u32,
    signups_open: bool,
    public: String,
}

impl Settings {
    /// # Errors
    /// A setting missing or refused. No error quotes a URL.
    pub fn from_env(public: String) -> anyhow::Result<Self> {
        Self::read(raw_setting, public)
    }

    /// The address people reach the site at: `PUBLIC_URL`, or the loopback
    /// address it serves on.
    #[must_use]
    pub fn public_url(&self) -> &str {
        &self.public
    }

    fn read(
        get: impl Fn(&str) -> anyhow::Result<Option<String>>,
        public: String,
    ) -> anyhow::Result<Self> {
        let app = get("APP_DATABASE_URL")?
            .context("APP_DATABASE_URL is not set (copy .env.example to .env)")?;
        let app = postgres_url("APP_DATABASE_URL", &app)?;
        let connections = get("APP_DATABASE_MAX_CONNECTIONS")?
            .map_or(Ok(APP_CONNECTIONS), |value| value.parse())
            .ok()
            .filter(|connections| (1..=1000).contains(connections))
            .context("APP_DATABASE_MAX_CONNECTIONS must be between 1 and 1000")?;
        let closed = switch(&get, "AUTH_DISABLE_SIGNUP")?;
        Ok(Self {
            app,
            connections,
            signups_open: !closed,
            public,
        })
    }

    /// Separate pool capacity for a part, with the same login the server checks at startup.
    pub fn app_pool(&self, max_connections: u32) -> PgPool {
        PgPoolOptions::new()
            .max_connections(max_connections)
            .connect_lazy_with(self.app.clone())
    }
}

/// Refused without quoting the URL, which holds a password.
fn postgres_url(name: &str, url: &str) -> anyhow::Result<PgConnectOptions> {
    let invalid = || anyhow::anyhow!("{name} must be a Postgres URL (postgresql://…)");
    let url = url::Url::parse(url).map_err(|_| invalid())?;
    anyhow::ensure!(matches!(url.scheme(), "postgres" | "postgresql"), invalid());
    // SQLx logs unknown parameter values and malformed password-file lines during parsing.
    tracing::dispatcher::with_default(&tracing::Dispatch::none(), || {
        PgConnectOptions::from_url(&url)
    })
    .map_err(|_| invalid())
}

fn database_failure(error: sqlx::Error) -> anyhow::Error {
    if let Some(db) = error.as_database_error()
        && let Some(code) = db.code()
    {
        return anyhow::anyhow!("database refused the operation (SQLSTATE {code})");
    }
    match error {
        sqlx::Error::Io(io) => anyhow::anyhow!("database connection failed: {}", io.kind()),
        sqlx::Error::PoolTimedOut => anyhow::anyhow!("database connection timed out"),
        sqlx::Error::Tls(_) => anyhow::anyhow!("database TLS connection failed"),
        _ => anyhow::anyhow!("database operation failed"),
    }
}

fn migration_failure(error: MigrateError) -> anyhow::Error {
    match error {
        MigrateError::Execute(e) => database_failure(e),
        MigrateError::ExecuteMigration(e, version) => {
            database_failure(e).context(format!("migration {version}"))
        }
        MigrateError::VersionMismatch(_)
        | MigrateError::VersionMissing(_)
        | MigrateError::Dirty(_)
        | MigrateError::VersionTooOld(..)
        | MigrateError::VersionTooNew(..)
        | MigrateError::VersionNotPresent(_) => anyhow::Error::new(error),
        _ => anyhow::anyhow!("migration failed"),
    }
}

/// Apply the schema as the tables' owner (`DATABASE_URL`): the core's, then
/// `build`'s own, whose grants may name the core's role. The one use of the
/// owner's login: an admin step run before serving, never by it.
///
/// # Errors
/// `DATABASE_URL` missing or refused, the database unreachable, or a
/// migration failing. No error quotes the URL.
pub(crate) async fn migrate(build: Option<&Migrator>) -> anyhow::Result<()> {
    let owner = raw_setting("DATABASE_URL")?
        .context("DATABASE_URL is not set: migrating signs in as the tables' owner")?;
    migrate_as(postgres_url("DATABASE_URL", &owner)?, build).await
}

async fn migrate_as(owner: PgConnectOptions, build: Option<&Migrator>) -> anyhow::Result<()> {
    let started = Instant::now();
    let owner = PgPoolOptions::new()
        .max_connections(1)
        .connect_lazy_with(owner);
    let mut connection = owner
        .acquire()
        .await
        .map_err(database_failure)
        .context("connecting to the database (is it up? `cargo xtask db`)")?;
    tracing::debug!(
        duration_ms = millis(started.elapsed()),
        "connected as the tables' owner"
    );
    let started = Instant::now();
    telmoni_auth::migrate(&mut *connection)
        .await
        .map_err(migration_failure)
        .context("applying migrations")?;
    if let Some(build) = build {
        build
            .run(&mut *connection)
            .await
            .map_err(migration_failure)
            .context("applying the build's own migrations")?;
    }
    tracing::info!(
        event = "server.migrated",
        duration_ms = millis(started.elapsed()),
        "the schema is up to date"
    );
    drop(connection);
    owner.close().await;
    Ok(())
}

/// Connect to the database as the app and assemble the service from `parts`.
/// The schema must be this build's already ([`migrate`]), its own tables
/// (`build`) included, and the login one that row-level security binds.
///
/// # Errors
/// The database cannot be reached, is not migrated, or the login is the
/// tables' owner or may bypass row-level security.
pub(crate) async fn assemble(
    settings: Settings,
    parts: Parts,
    build: Option<&Migrator>,
) -> anyhow::Result<Auth> {
    let codes = match (parts.mail.is_some(), parts.deletion_code_required) {
        (true, true) => DeletionCodes::Required,
        (true, false) => DeletionCodes::WhenVerified,
        (false, false) => DeletionCodes::Off,
        (false, true) => anyhow::bail!("account deletion codes are required, and no mail goes"),
    };
    let started = Instant::now();
    let pool = PgPoolOptions::new()
        .max_connections(settings.connections)
        .connect_with(settings.app)
        .await
        .map_err(database_failure)
        .context("connecting to the database as the app (APP_DATABASE_URL)")?;
    anyhow::ensure!(
        telmoni_auth::schema_is_current(&pool, build)
            .await
            .map_err(database_failure)
            .context("reading the schema's version as the app")?,
        "the database does not hold this build's schema: run the `migrate` command first, with DATABASE_URL"
    );
    anyhow::ensure!(
        telmoni_auth::login_is_bound(&pool)
            .await
            .map_err(database_failure)
            .context("checking the app's login")?,
        "APP_DATABASE_URL must sign in as a role row-level security binds: not the tables' owner, a superuser or one with BYPASSRLS"
    );
    tracing::info!(
        event = "server.database_ready",
        max_connections = settings.connections,
        duration_ms = millis(started.elapsed()),
        "connected to the database as the app"
    );
    tracing::info!(sign_ups_open = settings.signups_open, "access settings");
    Ok(Auth::new(pool, parts.sign_in, parts.entitlements)
        .with_signups(settings.signups_open)
        .with_deletion_codes(codes))
}

/// Connections in the app's pool unless `APP_DATABASE_MAX_CONNECTIONS` says
/// otherwise: every request's queries share them.
pub const APP_CONNECTIONS: u32 = 10;

#[cfg(test)]
mod tests {
    use sqlx::{
        SqlStr,
        migrate::{Migration, MigrationType},
    };
    use telmoni_log::test_support::{passed, rerun};

    use super::*;

    fn read(pairs: &[(&str, &str)]) -> anyhow::Result<Settings> {
        Settings::read(
            |name| {
                Ok(pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned()))
            },
            "http://127.0.0.1:3000".into(),
        )
    }

    const APP: (&str, &str) = (
        "APP_DATABASE_URL",
        "postgresql://telmoni_app@127.0.0.1/telmoni",
    );

    /// The app's login in the test's own database.
    fn app_login(owner: &PgConnectOptions) -> PgConnectOptions {
        postgres_url(
            "APP_DATABASE_URL",
            &std::env::var("APP_DATABASE_URL").unwrap(),
        )
        .unwrap()
        .database(owner.get_database().unwrap())
    }

    fn serving(app: PgConnectOptions) -> Settings {
        Settings {
            app,
            connections: APP_CONNECTIONS,
            signups_open: true,
            public: String::new(),
        }
    }

    /// A URL that is no Postgres URL is refused by name, its password unquoted.
    #[test]
    fn a_refused_database_url_is_never_quoted() {
        let bad = "postgresql://telmoni:secret-marker@127.0.0.1:port/telmoni";
        let app = read(&[("APP_DATABASE_URL", bad)])
            .err()
            .expect("a bad app URL");
        let owner = postgres_url("DATABASE_URL", bad).expect_err("a bad owner URL");
        for (name, error) in [("DATABASE_URL", owner), ("APP_DATABASE_URL", app)] {
            let text = format!("{error:#}");
            assert!(text.starts_with(name), "{text}");
            assert!(!text.contains("secret-marker"), "{text}");
        }
        let missing = read(&[]).err().expect("APP_DATABASE_URL is required");
        assert!(
            missing
                .to_string()
                .starts_with("APP_DATABASE_URL is not set")
        );
        for url in ["https://localhost/db", "file:///tmp/private", ""] {
            assert!(read(&[("APP_DATABASE_URL", url)]).is_err());
            assert!(postgres_url("DATABASE_URL", url).is_err());
        }
    }

    /// Serving reads the app's login alone: the owner's is never asked for.
    #[test]
    fn serving_never_reads_the_owners_login() {
        let asked = std::cell::RefCell::new(Vec::new());
        Settings::read(
            |name| {
                asked.borrow_mut().push(name.to_owned());
                Ok((name == APP.0).then(|| APP.1.to_owned()))
            },
            String::new(),
        )
        .unwrap();
        assert_eq!(
            asked.into_inner(),
            [
                "APP_DATABASE_URL",
                "APP_DATABASE_MAX_CONNECTIONS",
                "AUTH_DISABLE_SIGNUP"
            ]
        );
    }

    /// The app's pool is ten connections unless a count from 1 to 1000 is set.
    #[test]
    fn the_pool_size_is_a_bounded_count() {
        assert_eq!(read(&[APP]).unwrap().connections, APP_CONNECTIONS);
        let sized = |value| read(&[APP, ("APP_DATABASE_MAX_CONNECTIONS", value)]);
        assert_eq!(sized("1").unwrap().connections, 1);
        assert_eq!(sized("1000").unwrap().connections, 1000);
        for bad in ["0", "1001", "-1", "ten", ""] {
            assert!(sized(bad).is_err(), "{bad:?}");
        }
    }

    /// A setting is trimmed, a blank one is unset, and one that is no text is
    /// refused by name; set in a child, since setting a variable here is unsafe.
    #[test]
    fn a_setting_is_trimmed_and_a_blank_one_unset() {
        const CHILD: &str = "TELMONI_SERVER_SETTING_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            assert_eq!(setting("TRIMMED").unwrap().as_deref(), Some("value"));
            assert_eq!(setting("BLANK").unwrap(), None);
            assert_eq!(setting("ABSENT").unwrap(), None);
            #[cfg(unix)]
            assert_eq!(
                setting("NOT_TEXT").unwrap_err().to_string(),
                "NOT_TEXT must contain text"
            );
            return;
        }
        let mut child = rerun("tests::a_setting_is_trimmed_and_a_blank_one_unset");
        child
            .env_clear()
            .env(CHILD, "1")
            .env("TRIMMED", " value\n")
            .env("BLANK", " \t ");
        #[cfg(unix)]
        child.env(
            "NOT_TEXT",
            <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"\xff"),
        );
        passed(&mut child);
    }

    /// Serving as the tables' owner, whom row-level security does not bind, is refused.
    #[sqlx::test(migrations = false)]
    async fn the_migration_login_cannot_serve(_: PgPoolOptions, owner: PgConnectOptions) {
        migrate_as(owner.clone(), None).await.unwrap();
        let error = assemble(serving(owner), Parts::default(), None)
            .await
            .err()
            .expect("the owner's login was accepted for serving");
        assert!(
            error.to_string().contains("row-level security binds"),
            "{error:#}"
        );
    }

    /// Sign-ups are open unless `AUTH_DISABLE_SIGNUP` says otherwise.
    #[test]
    fn sign_ups_close_only_when_asked() {
        assert!(read(&[APP]).unwrap().signups_open);
        assert!(
            read(&[APP, ("AUTH_DISABLE_SIGNUP", "false")])
                .unwrap()
                .signups_open
        );
        assert!(
            !read(&[APP, ("AUTH_DISABLE_SIGNUP", "true")])
                .unwrap()
                .signups_open
        );
        assert!(read(&[APP, ("AUTH_DISABLE_SIGNUP", "yes")]).is_err());
        assert!(read(&[APP, ("AUTH_DISABLE_SIGNUP", "")]).is_err());
    }

    /// A deployment that requires deletion codes and sends no mail stops
    /// before anything is touched.
    #[sqlx::test(migrations = false)]
    async fn required_deletion_codes_need_mail(_: PgPoolOptions, owner: PgConnectOptions) {
        let parts = Parts {
            deletion_code_required: true,
            ..Parts::default()
        };
        let error = assemble(serving(owner), parts, None)
            .await
            .err()
            .expect("refused");
        assert_eq!(
            error.to_string(),
            "account deletion codes are required, and no mail goes"
        );
    }

    /// A bad application login stops startup without exposing Postgres's error text.
    #[sqlx::test(migrations = false)]
    async fn assembly_checks_the_same_login_as_the_lazy_pool(
        _: PgPoolOptions,
        owner: PgConnectOptions,
    ) {
        let user = "private-startup-test-role";
        let settings = serving(owner.username(user));
        let extra = settings.app_pool(5);
        assert_eq!(extra.size(), 0);
        assert_eq!(extra.connect_options().get_username(), user);
        let error = assemble(settings, Parts::default(), None)
            .await
            .err()
            .expect("a rejected login");
        let message = format!("{error:#}");
        assert!(
            message.contains("APP_DATABASE_URL") && message.contains("SQLSTATE"),
            "{message}"
        );
        assert!(!message.contains(user), "{message}");
    }

    /// Serving refuses a database nothing migrated, or another edition of
    /// the schema did, and changes nothing in it; once migrated, twice over,
    /// it starts as the app alone.
    #[sqlx::test(migrations = false)]
    async fn serving_needs_a_migrated_database_and_never_migrates(
        _: PgPoolOptions,
        owner: PgConnectOptions,
    ) {
        let app = app_login(&owner);
        let refused = async || {
            let error = assemble(serving(app.clone()), Parts::default(), None)
                .await
                .err()
                .expect("an unmigrated database was served");
            assert!(error.to_string().contains("`migrate`"), "{error:#}");
        };
        let pool = PgPool::connect_with(owner.clone()).await.unwrap();
        let tables = async || -> i64 {
            sqlx::query_scalar("SELECT count(*) FROM pg_tables WHERE schemaname = 'public'")
                .fetch_one(&pool)
                .await
                .unwrap()
        };
        refused().await;
        assert_eq!(tables().await, 0, "serving created tables");
        for _ in 0..2 {
            migrate_as(owner.clone(), None).await.unwrap();
            assemble(serving(app.clone()), Parts::default(), None)
                .await
                .unwrap();
        }
        sqlx::query("UPDATE _sqlx_migrations SET checksum = '\\x00'")
            .execute(&pool)
            .await
            .unwrap();
        refused().await;
    }

    /// A build's schema is applied after the core's, whose tables it may name,
    /// and serving refuses a database without it.
    #[sqlx::test(migrations = false)]
    async fn a_builds_schema_follows_the_cores(_: PgPoolOptions, owner: PgConnectOptions) {
        let mut build = Migrator::with_migrations(vec![Migration::new(
            1,
            "notes".into(),
            MigrationType::Simple,
            SqlStr::from_static(
                "CREATE TABLE extra.notes (person uuid NOT NULL REFERENCES public.persons (id));
                 GRANT USAGE ON SCHEMA extra TO telmoni_app;
                 GRANT SELECT (version, checksum, success) ON extra._sqlx_migrations TO telmoni_app;",
            ),
            false,
        )]);
        build.create_schema("extra");
        build.dangerous_set_table_name("extra._sqlx_migrations");
        migrate_as(owner.clone(), None).await.unwrap();
        let Err(error) = assemble(serving(app_login(&owner)), Parts::default(), Some(&build)).await
        else {
            panic!("served without the build's own tables");
        };
        assert!(
            error
                .to_string()
                .contains("run the `migrate` command first"),
            "{error:#}"
        );
        for _ in 0..2 {
            migrate_as(owner.clone(), Some(&build)).await.unwrap();
            assemble(serving(app_login(&owner)), Parts::default(), Some(&build))
                .await
                .unwrap();
        }
        let pool = PgPool::connect_with(owner).await.unwrap();
        let applied: i64 = sqlx::query_scalar("SELECT count(*) FROM extra._sqlx_migrations")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(applied, 1);
    }
}
