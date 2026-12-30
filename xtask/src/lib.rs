//! What `cargo xtask` is built from, here and in a deployment's own tasks:
//! the local settings, the Compose services with their Postgres, and running
//! other programs. The local settings (database URLs, `PORT`, `PUBLIC_URL`) come from the
//! environment, then `.env`, then `.env.example`.

use std::{
    env, fs,
    io::Write as _,
    path::Path,
    process::{Command, ExitCode, Stdio},
};

/// A repository's local services (`docker-compose.yml`) and where its app runs.
pub struct Stack {
    /// The Postgres container. The browser suite empties its database, so it
    /// runs against that one alone.
    pub postgres: &'static str,
    /// The Compose services the tasks start.
    pub services: &'static [&'static str],
    /// The app's package and its binary, whose `migrate` command applies the
    /// schema: the core's and the build's own.
    pub package: &'static str,
    pub bin: &'static str,
    /// The schemas whose tables `db reset` empties.
    pub schemas: &'static [&'static str],
    /// Where the app binds without a `HOST`.
    pub host: &'static str,
}

impl Stack {
    /// The services up, and the app's login in place.
    pub fn up(&self) -> Result<(), String> {
        ensure_env_file()?;
        let mut args = vec!["up", "-d", "--wait"];
        args.extend(self.services);
        compose(&args)?;
        self.ensure_app_login()?;
        println!(
            "postgres is up: {}",
            without_password(&local_setting("DATABASE_URL")?)
        );
        Ok(())
    }

    /// `cargo xtask db`, and its `stop`, `reset`, `wipe` and `shell`.
    pub fn db_task(&self, task: Option<&str>, help: &str) -> Result<(), String> {
        match task {
            None => self.db(),
            Some("stop") => compose(&["down"]),
            Some("reset") => self.up().and_then(|()| self.reset_database()),
            Some("wipe") => compose(&["down", "--volumes"]),
            Some("shell") => self.up().and_then(|()| self.shell()),
            Some(other) => Err(format!("unknown `db` task `{other}`\n\n{help}")),
        }
    }

    /// The services up, and the schema applied.
    pub fn db(&self) -> Result<(), String> {
        self.up()?;
        self.migrate()
    }

    /// The app's own `migrate` command, as the tables' owner: the server
    /// never migrates, so this runs before anything serves.
    pub fn migrate(&self) -> Result<(), String> {
        let url = local_setting("DATABASE_URL")?;
        run_env(
            "cargo",
            &[
                "run",
                "--package",
                self.package,
                "--bin",
                self.bin,
                "--",
                "migrate",
            ],
            &[("DATABASE_URL", &url)],
        )
    }

    /// [`Self::migrate`] with the binary already built, for the browser
    /// suite, whose build may carry features `cargo run` would rebuild away.
    pub fn migrate_built(&self, local: &Local) -> Result<(), String> {
        run_env(
            &format!("target/debug/{}", self.bin),
            &["migrate"],
            &[("DATABASE_URL", &local.database_url)],
        )
    }

    /// An interactive psql, as the tables' owner.
    fn shell(&self) -> Result<(), String> {
        let owner = owner_url()?;
        run(
            "docker",
            &[
                "exec",
                "-it",
                self.postgres,
                "psql",
                "-U",
                &owner.user,
                "-d",
                &owner.name,
            ],
        )
    }

    /// `topcoat dev` for the app: builds it, bundles its assets, serves it
    /// and rebuilds on change. The schema is applied first ([`Self::migrate`]).
    pub fn topcoat_dev(&self) -> Result<(), String> {
        let local = Local::read()?;
        let host = checked_setting("HOST")?.unwrap_or_else(|| self.host.to_owned());
        // Topcoat sets HOST and PORT before the app loads .env.
        run_env(
            "topcoat",
            &["dev", "--package", self.package, "--bin", self.bin],
            &[
                ("HOST", &host),
                ("PORT", &local.port.to_string()),
                ("PUBLIC_URL", &local.public_url),
            ],
        )
    }

    /// The host ports Docker publishes for the container's Postgres.
    pub fn published_ports(&self) -> Result<Vec<u16>, String> {
        let output = Command::new("docker")
            .args(["port", self.postgres, "5432"])
            .output()
            .map_err(|e| format!("could not run `docker port`: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "{} publishes no Postgres port; is it running?",
                self.postgres
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.rsplit_once(':')?.1.trim().parse().ok())
            .collect())
    }

    /// The server queries as `telmoni_app`, which row-level security binds. A
    /// migration creates the role without a login (a password does not belong
    /// in one); this gives it the password `APP_DATABASE_URL` names. Idempotent.
    fn ensure_app_login(&self) -> Result<(), String> {
        self.psql(&app_login_sql(&local_setting("APP_DATABASE_URL")?)?)
    }

    /// Empty every table but the migration logs, so the scenarios start
    /// clean. A database not migrated yet has nothing to empty.
    pub fn reset_database(&self) -> Result<(), String> {
        self.psql(&reset_sql(self.schemas))
    }

    /// SQL as the tables' owner, inside the container. On stdin, so a
    /// password in it is neither printed nor in the process list.
    fn psql(&self, sql: &str) -> Result<(), String> {
        let postgres = self.postgres;
        let owner = owner_url()?;
        println!(
            "$ docker exec -i {postgres} psql -U {} -d {} (SQL on stdin)",
            owner.user, owner.name
        );
        let mut child = Command::new("docker")
            .args([
                "exec",
                "-i",
                postgres,
                "psql",
                "-q",
                "-v",
                "ON_ERROR_STOP=1",
                "-U",
                &owner.user,
                "-d",
                &owner.name,
            ])
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("could not start `docker exec`: {e}"))?;
        child
            .stdin
            .take()
            .ok_or_else(|| "psql has no stdin".to_owned())?
            .write_all(sql.as_bytes())
            .map_err(|e| format!("could not hand psql its SQL: {e}"))?;
        let status = child
            .wait()
            .map_err(|e| format!("psql did not finish: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("psql in {postgres} failed ({status})"))
        }
    }
}

/// The local settings the tasks share.
pub struct Local {
    pub database_url: String,
    pub app_database_url: String,
    pub port: u16,
    pub public_url: String,
}

/// Standalone docs tasks keep their asset manifest separate from the console.
pub fn docs_command(program: &str) -> Command {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut command = command(program);
    command
        .current_dir(&root)
        .env("CARGO_TARGET_DIR", root.join("target/docs"))
        .env_remove("TOPCOAT_DEV_URL");
    command
}

pub fn bundle_docs(release: bool) -> Result<(), String> {
    let mut command = docs_command("topcoat");
    command.args([
        "asset",
        "bundle",
        "--package",
        "telmoni-docs",
        "--bin",
        "telmoni-docs",
    ]);
    if release {
        command.arg("--release");
    }
    let status = command
        .status()
        .map_err(|e| format!("building telmoni-docs: {e}"))?;
    if !status.success() {
        return Err(format!("bundling telmoni-docs failed ({status})"));
    }
    Ok(())
}

const DEFAULT_POSTGRES_PORT: u16 = 5432;

fn local_port(value: &str) -> Result<u16, String> {
    value
        .trim()
        .parse::<std::num::NonZeroU16>()
        .map(std::num::NonZeroU16::get)
        .map_err(|_| "PORT must be a port number".to_owned())
}

impl Local {
    pub fn read() -> Result<Self, String> {
        let port = local_setting("PORT")?;
        Ok(Self {
            database_url: local_setting("DATABASE_URL")?,
            app_database_url: local_setting("APP_DATABASE_URL")?,
            port: local_port(&port)?,
            public_url: local_setting("PUBLIC_URL")?
                .trim_end_matches('/')
                .to_owned(),
        })
    }

    /// The suite empties its database, so even a bound port that has yet to
    /// accept connections must stop it.
    pub fn refuse_a_running_server(&self) -> Result<(), String> {
        if answers(self.port)
            || std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, self.port)).is_err()
        {
            return Err(format!(
                "port {} is in use; stop `cargo xtask dev` first",
                self.port
            ));
        }
        Ok(())
    }

    /// The settings the browser suite may run with. It empties the database in
    /// `stack`'s Postgres (published on `published`), so both URLs must reach
    /// that one, and the browser must stay on this machine.
    pub fn for_the_suite(self, stack: &Stack, published: &[u16]) -> Result<Self, String> {
        let owner = DbUrl::for_the_suite("DATABASE_URL", &self.database_url)?;
        let app = DbUrl::for_the_suite("APP_DATABASE_URL", &self.app_database_url)?;
        let ports = published
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(" or ");
        for (name, db) in [("DATABASE_URL", &owner), ("APP_DATABASE_URL", &app)] {
            if !is_loopback(&db.host) || !published.contains(&db.port) || db.name != owner.name {
                return Err(format!(
                    "the browser suite empties the database in {}, so {name} must \
                     reach it: a loopback host, port {ports} and the same database in both URLs",
                    stack.postgres
                ));
            }
        }
        match http_host_port(&self.public_url) {
            Some((host, port)) if is_loopback(&host) && port == self.port => Ok(self),
            _ => Err(format!(
                "the browser suite runs on this machine, so PUBLIC_URL must be \
                 http://{}:{} (a loopback host on PORT)",
                stack.host, self.port
            )),
        }
    }

    /// Pin the suite server to the addresses the tasks checked.
    pub fn configure_suite_server(&self, server: &mut Command, stack: &Stack) {
        server
            .env("PGPORT", DEFAULT_POSTGRES_PORT.to_string())
            .env("PORT", self.port.to_string())
            .envs([
                ("DATABASE_URL", self.database_url.as_str()),
                ("APP_DATABASE_URL", self.app_database_url.as_str()),
                ("HOST", stack.host),
                ("PUBLIC_URL", self.public_url.as_str()),
                ("AUTH_DISABLE_SIGNUP", "false"),
                ("TRUSTED_PROXY_HOPS", "0"),
            ]);
    }
}

/// The gate once the services are up: `cargo fmt`, the repository's own
/// `formatters`, clippy with warnings denied, every test, and cargo-deny.
pub fn check(formatters: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    check_with_tests(formatters, || run("cargo", &["test", "--workspace"]))
}

/// Workspaces with multiple Topcoat applications can test each against its own bundle.
pub fn check_with_tests(
    formatters: impl FnOnce() -> Result<(), String>,
    tests: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    run("cargo", &["fmt", "--all", "--check"])?;
    formatters()?;
    run(
        "cargo",
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
    )?;
    tests()?;
    if has("cargo-deny") {
        run("cargo", &["deny", "--all-features", "check"])?;
    } else {
        eprintln!("xtask: skipping cargo-deny (not installed)");
    }
    Ok(())
}

/// The built CLI at `binary` against `package`'s app on loopback: its ignored
/// `tests`, in fresh test databases.
pub fn check_cli(stack: &Stack, package: &str, tests: &[&str], binary: &str) -> Result<(), String> {
    let path = fs::canonicalize(binary).map_err(|e| format!("locating the CLI: {e}"))?;
    if !path.is_file() {
        return Err("the CLI path must name a built executable".into());
    }
    stack.up()?;
    let output = command("cargo")
        .args([
            "test",
            "--locked",
            "-p",
            package,
            "--test",
            "routes",
            "--",
            "--ignored",
            "--exact",
            "--format=pretty",
            "--color=never",
        ])
        .args(tests)
        .env("TELMONI_CLI_BIN", path)
        .env("DATABASE_URL", local_setting("DATABASE_URL")?)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("starting the CLI integration test: {e}"))?;
    let report = String::from_utf8_lossy(&output.stdout);
    print!("{report}");
    if !output.status.success() {
        return Err(format!("CLI integration test failed ({})", output.status));
    }
    // A renamed or removed test also gives Cargo a successful exit.
    for test in tests {
        let passed = format!("test {test} ... ok");
        if !report.lines().any(|line| line == passed) {
            return Err(format!("Cargo did not run the required test: {test}"));
        }
    }
    Ok(())
}

/// The suite's `E2E_EXTRA`: what the developer named, and the repository's
/// `own` scenarios, which join those and never replace them.
#[must_use]
pub fn e2e_extra(asked: Option<&str>, own: &str) -> String {
    match asked.map(str::trim) {
        Some(asked) if !asked.is_empty() => format!("{asked},{own}"),
        _ => own.to_owned(),
    }
}

/// How the process ends: a task's failure goes to stderr.
pub fn exit(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("xtask: {message}");
            ExitCode::FAILURE
        }
    }
}

fn authority_and_tail(rest: &str) -> (&str, &str) {
    rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()))
}

/// A colon inside an IPv6 address is part of the host.
fn explicit_port(host: &str) -> Option<(&str, &str)> {
    host.rsplit_once(':')
        .filter(|(_, port)| !port.contains(']'))
}

/// What a URL's part says before its query or fragment.
fn before_query(part: &str) -> &str {
    part.split(['?', '#']).next().unwrap_or_default()
}

/// An IPv6 host without the brackets a URL writes it in.
fn unbracketed(host: &str) -> String {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned()
}

/// The tables' owner's database URL, from the local settings.
fn owner_url() -> Result<DbUrl, String> {
    DbUrl::parse("DATABASE_URL", &local_setting("DATABASE_URL")?)
}

/// A database URL to print: its user, host and database, never the query
/// (sqlx reads `?password=` too) or anything unreadable.
fn without_password(url: &str) -> String {
    let unreadable = || "(not a database URL)".to_owned();
    let Some((scheme, rest)) = url.split_once("://") else {
        return unreadable();
    };
    if !matches!(scheme, "postgres" | "postgresql") || url.chars().any(char::is_control) {
        return unreadable();
    }
    // Split as sqlx reads it: the authority ends at `/`, `?` or `#`.
    let (authority, tail) = authority_and_tail(rest);
    let path = before_query(tail);
    // A raw delimiter in a password can make its first digits look like a port.
    if path.contains('@')
        || (!authority.contains('@') && authority.contains(':') && tail.contains('@'))
    {
        return unreadable();
    }
    let (user, host) = match authority.rsplit_once('@') {
        Some((login, host)) => (login.split_once(':').map_or(login, |(user, _)| user), host),
        None => ("", authority),
    };
    // A port that is no number is a password cut short by a raw `/`, `?` or `#`.
    if explicit_port(host).is_some_and(|(_, port)| !port.bytes().all(|b| b.is_ascii_digit())) {
        return unreadable();
    }
    let at = if authority.contains('@') { "@" } else { "" };
    format!("{scheme}://{user}{at}{host}{path}")
}

/// The parts of a `postgres://user:password@host:port/database` URL the tasks
/// use, decoded.
struct DbUrl {
    user: String,
    password: Option<String>,
    host: String,
    port: u16,
    name: String,
}

impl DbUrl {
    fn for_the_suite(setting: &str, url: &str) -> Result<Self, String> {
        // SQLx applies query options after the authority and database path.
        let before_fragment = url.split('#').next().unwrap_or_default();
        if let Some((_, query)) = before_fragment.split_once('?') {
            for pair in query.split('&') {
                let key = pair.split('=').next().unwrap_or_default();
                if matches!(
                    decode(key).as_str(),
                    "host" | "hostaddr" | "port" | "dbname"
                ) {
                    return Err(format!(
                        "{setting} must specify the suite database in its authority and path"
                    ));
                }
            }
        }
        Self::parse(setting, url)
    }

    fn parse(setting: &str, url: &str) -> Result<Self, String> {
        let invalid =
            || format!("{setting} must be a postgres:// URL with a user, host and database");
        if url.trim_end() != url || url.chars().any(char::is_control) {
            return Err(invalid());
        }
        let rest = url
            .strip_prefix("postgresql://")
            .or_else(|| url.strip_prefix("postgres://"))
            .ok_or_else(invalid)?;
        let (authority, tail) = authority_and_tail(rest);
        let (login, host_port) = authority.rsplit_once('@').ok_or_else(invalid)?;
        let (user, password) = match login.split_once(':') {
            Some((user, password)) => (user, Some(decode(password))),
            None => (login, None),
        };
        let (host, port) = match explicit_port(host_port) {
            Some((host, port)) => (host, port.parse().map_err(|_| invalid())?),
            None => (host_port, DEFAULT_POSTGRES_PORT),
        };
        let name = tail.strip_prefix('/').map_or("", before_query);
        if user.is_empty() || host.is_empty() || name.is_empty() {
            return Err(invalid());
        }
        // SQLx normalizes the URL path; psql also accepts connection strings in -d.
        if name.starts_with('/')
            || name
                .split('/')
                .any(|part| matches!(decode(part).as_str(), "." | ".."))
        {
            return Err(invalid());
        }
        let name = decode(name);
        if name.contains('=')
            || name.starts_with("postgres://")
            || name.starts_with("postgresql://")
        {
            return Err(invalid());
        }
        Ok(Self {
            user: decode(user),
            password,
            host: unbracketed(host),
            port,
            name,
        })
    }
}

/// Percent-decoding: a URL carries reserved characters in a password that way.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = bytes
            .get(i + 1..i + 3)
            .filter(|hex| hex.iter().all(u8::is_ascii_hexdigit))
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        match (bytes[i], escaped) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether a host, as the tasks parse one, is this machine.
#[must_use]
pub fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

/// An `http://` URL's host and port (80 when it names none).
#[must_use]
pub fn http_host_port(url: &str) -> Option<(String, u16)> {
    let rest = url.strip_prefix("http://")?;
    let authority = authority_and_tail(rest).0;
    let (host, port) = match explicit_port(authority) {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (authority, 80),
    };
    Some((unbracketed(host), port))
}

/// The statement giving `telmoni_app` its login, with the password in `url`.
fn app_login_sql(url: &str) -> Result<String, String> {
    let app = DbUrl::parse("APP_DATABASE_URL", url)?;
    if app.user != "telmoni_app" {
        return Err(
            "APP_DATABASE_URL must sign in as telmoni_app, the role the migrations grant".into(),
        );
    }
    let password = app
        .password
        .filter(|password| !password.is_empty())
        .ok_or_else(|| "APP_DATABASE_URL names no password for telmoni_app".to_owned())?;
    if password.contains("$login$") {
        return Err("APP_DATABASE_URL's password may not contain `$login$`".into());
    }
    let password = password.replace('\'', "''");
    Ok(format!(
        "DO $login$ BEGIN \
        IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'telmoni_app') THEN \
            CREATE ROLE telmoni_app LOGIN PASSWORD '{password}' NOSUPERUSER NOBYPASSRLS; \
        ELSE ALTER ROLE telmoni_app LOGIN PASSWORD '{password}'; END IF; END $login$;"
    ))
}

/// The statement emptying every table in `schemas` but the migration logs.
/// The names are constants defined by each repository, never input.
fn reset_sql(schemas: &[&str]) -> String {
    let schemas = schemas
        .iter()
        .map(|schema| format!("'{schema}'"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "DO $$ DECLARE tables text; BEGIN \
        SELECT string_agg(format('%I.%I', schemaname, tablename), ', ') INTO tables \
        FROM pg_tables WHERE schemaname IN ({schemas}) AND tablename <> '_sqlx_migrations'; \
        IF tables IS NOT NULL THEN EXECUTE 'TRUNCATE ' || tables || ' CASCADE'; END IF; END $$;"
    )
}

/// A local setting: from the environment, then `.env`, then `.env.example`,
/// whose defaults match the local containers.
pub fn local_setting(name: &str) -> Result<String, String> {
    if let Some(value) = checked_setting(name)? {
        return Ok(value);
    }
    file_setting(".env.example", name)?
        .ok_or_else(|| format!("set {name} in .env (see .env.example)"))
}

/// An optional setting for callers that only need to know whether it is configured.
#[must_use]
pub fn setting(name: &str) -> Option<String> {
    checked_setting(name).ok().flatten()
}

fn checked_setting(name: &str) -> Result<Option<String>, String> {
    match env::var(name) {
        Ok(value) => Ok(nonblank(value)),
        Err(env::VarError::NotPresent) => file_setting(".env", name),
        Err(env::VarError::NotUnicode(_)) => Err(format!("{name} must contain text")),
    }
}

fn nonblank(value: String) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn file_setting(file: &str, name: &str) -> Result<Option<String>, String> {
    match fs::read_to_string(file) {
        Ok(text) => dotenv_value(&text, name)
            .map(|value| value.and_then(nonblank))
            .map_err(|()| format!("{file} has a setting that cannot be read")),
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && !std::path::Path::new(file).is_symlink() =>
        {
            Ok(None)
        }
        Err(e) => Err(format!("{file} cannot be read: {}", e.kind())),
    }
}

/// Let dotenvy parse each assignment without exporting other settings to subprocesses.
/// Its loader keeps the first definition, including when later values interpolate it.
fn dotenv_value(text: &str, name: &str) -> Result<Option<String>, ()> {
    if text.contains('\0') {
        return Err(());
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut keys = std::collections::HashSet::new();
    let mut firsts = Vec::new();
    let mut remaining = text.as_bytes();
    let unread = std::cell::Cell::new(remaining);
    for pair in dotenvy::from_read_iter(DotenvLines(&unread)) {
        let (key, _) = pair.map_err(|_| ())?;
        let next = unread.get();
        if keys.insert(key) {
            firsts.extend_from_slice(&remaining[..remaining.len() - next.len()]);
        }
        remaining = next;
    }
    for pair in dotenvy::from_read_iter(firsts.as_slice()) {
        let (key, value) = pair.map_err(|_| ())?;
        if key == name {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

/// Stop read-ahead at each newline so dotenvy tells us where a quoted assignment ends.
struct DotenvLines<'a>(&'a std::cell::Cell<&'a [u8]>);

impl std::io::Read for DotenvLines<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let unread = self.0.get();
        let available = &unread[..unread.len().min(buf.len())];
        let len = available
            .iter()
            .position(|b| *b == b'\n')
            .map_or(available.len(), |i| i + 1);
        buf[..len].copy_from_slice(&unread[..len]);
        self.0.set(&unread[len..]);
        Ok(len)
    }
}

/// First run: create `.env` from `.env.example` so the server finds its
/// database. Real secrets go in it, so only its owner may read it.
fn ensure_env_file() -> Result<(), String> {
    if fs::metadata(".env").is_err() && fs::metadata(".env.example").is_ok() {
        let example = fs::read(".env.example").map_err(|e| format!("reading .env.example: {e}"))?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options
            .open(".env")
            .and_then(|mut file| file.write_all(&example))
            .map_err(|e| format!("creating .env: {e}"))?;
        println!("created .env from .env.example");
    }
    Ok(())
}

/// Whether a server answers on `port` at either loopback: `topcoat dev` on
/// `localhost` may bind `[::1]` alone, which an IPv4 bind does not collide with.
#[must_use]
pub fn answers(port: u16) -> bool {
    let loopbacks = [
        std::net::Ipv4Addr::LOCALHOST.into(),
        std::net::Ipv6Addr::LOCALHOST.into(),
    ];
    loopbacks
        .into_iter()
        .any(|ip: std::net::IpAddr| answers_on((ip, port)))
}

/// Probe the address assigned to the child without waiting on a full accept queue.
#[must_use]
pub fn answers_on(address: impl std::net::ToSocketAddrs) -> bool {
    address.to_socket_addrs().is_ok_and(|mut addresses| {
        addresses.any(|address| {
            std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_millis(500))
                .is_ok()
        })
    })
}

#[must_use]
pub fn has(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// `docker compose` without its own reading of `.env`, which holds secrets
/// and which Compose quotes in its warnings.
fn compose(args: &[&str]) -> Result<(), String> {
    let args: Vec<&str> = std::iter::once("compose")
        .chain(args.iter().copied())
        .collect();
    run_env("docker", &args, &[("COMPOSE_DISABLE_ENV_FILE", "1")])
}

/// `program`, without the variables Cargo sets for this package: `ring`'s build
/// script watches them, so a task and a plain `cargo` would rebuild it in turns.
#[must_use]
pub fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    for (name, _) in env::vars_os() {
        let text = name.to_string_lossy();
        if text.starts_with("CARGO_PKG_") || text.starts_with("CARGO_MANIFEST_") {
            command.env_remove(&name);
        }
    }
    command
}

pub fn run(program: &str, args: &[&str]) -> Result<(), String> {
    run_env(program, args, &[])
}

pub fn run_env(program: &str, args: &[&str], envs: &[(&str, &str)]) -> Result<(), String> {
    println!("$ {program} {}", args.join(" "));
    let status = command(program)
        .args(args)
        .envs(envs.iter().copied())
        .status()
        .map_err(|e| format!("could not start `{program}`: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("`{program} {}` failed ({status})", args.join(" ")))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DbUrl, Local, Stack, answers, answers_on, app_login_sql, dotenv_value, reset_sql,
        without_password,
    };

    /// A child being started holds a copy of every open socket until it runs
    /// its program, so a test that closes a listener and one that starts a
    /// child take turns.
    static CHILDREN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A server on `[::1]` alone stops the suite before it empties the database.
    #[test]
    fn a_server_on_ipv6_loopback_alone_counts_as_running() {
        let _no_child = CHILDREN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Ok(server) = std::net::TcpListener::bind("[::1]:0") else {
            return; // no IPv6 loopback here
        };
        let port = server.local_addr().unwrap().port();
        assert!(answers(port));
        assert!(!answers_on((STACK.host, port)));
        assert!(Local { port, ..local() }.refuse_a_running_server().is_err());
        drop(server);
        assert!(!answers(port));
        assert!(Local { port, ..local() }.refuse_a_running_server().is_ok());
    }

    /// Even a socket that owns the port without listening stops the database reset.
    #[test]
    fn a_bound_ipv4_port_stops_the_suite() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = std::net::TcpStream::connect(server.local_addr().unwrap()).unwrap();
        let port = client.local_addr().unwrap().port();
        assert!(Local { port, ..local() }.refuse_a_running_server().is_err());
    }

    const STACK: Stack = Stack {
        postgres: "example-postgres",
        services: &["postgres"],
        package: "app",
        bin: "app-server",
        schemas: &["public"],
        host: "127.0.0.1",
    };

    fn local() -> Local {
        Local {
            database_url: "postgresql://telmoni:owner_pw@127.0.0.1:5432/telmoni".into(),
            app_database_url: "postgresql://telmoni_app:app_pw@127.0.0.1:5432/telmoni".into(),
            port: 3000,
            public_url: "http://127.0.0.1:3000".into(),
        }
    }

    #[test]
    fn the_preview_uses_the_core_workspace_and_its_own_assets() {
        let command = super::docs_command("topcoat");
        let root = command.get_current_dir().unwrap();
        assert!(root.join("crates/docs/Cargo.toml").is_file());
        assert!(command.get_envs().any(|(key, value)| {
            key == "CARGO_TARGET_DIR" && value == Some(root.join("target/docs").as_os_str())
        }));
    }

    #[test]
    fn the_standalone_docs_build_uses_its_own_live_reload_server() {
        let command = super::docs_command("topcoat");
        assert!(
            command
                .get_envs()
                .any(|(key, value)| { key == "TOPCOAT_DEV_URL" && value.is_none() })
        );
    }

    /// Cargo sets the same variables for a test as for a task.
    #[test]
    fn a_task_keeps_its_own_package_s_variables_from_what_it_starts() {
        let command = super::command("cargo");
        for name in ["CARGO_MANIFEST_DIR", "CARGO_PKG_NAME"] {
            assert!(
                command
                    .get_envs()
                    .any(|(key, value)| key == name && value.is_none()),
                "{name}"
            );
        }
    }

    /// The suite refuses settings that reach another database or leave this
    /// machine.
    #[test]
    fn the_suite_runs_only_on_the_database_it_empties() {
        assert!(local().for_the_suite(&STACK, &[5432]).is_ok());
        for refused in [
            Local {
                database_url: "postgresql://telmoni:pw@db.example:5432/telmoni".into(),
                ..local()
            },
            Local {
                app_database_url: "postgresql://telmoni_app:pw@127.0.0.1:5433/telmoni".into(),
                ..local()
            },
            Local {
                app_database_url: "postgresql://telmoni_app:pw@127.0.0.1:5432/other".into(),
                ..local()
            },
            Local {
                public_url: "https://telmoni.example".into(),
                ..local()
            },
            Local {
                public_url: "http://127.0.0.1:3001".into(),
                ..local()
            },
        ] {
            assert!(refused.for_the_suite(&STACK, &[5432]).is_err());
        }
        let another = local().for_the_suite(&STACK, &[5433]).err();
        assert!(
            another.is_some_and(|refusal| refusal.contains("example-postgres")),
            "another container"
        );
    }

    /// SQLx must use the same database destination as the local tasks.
    #[test]
    fn suite_database_options_cannot_choose_the_destination() {
        for key in ["host", "hostaddr", "port", "dbname", "%64bname"] {
            for app in [false, true] {
                let mut trial = local();
                let url = if app {
                    &mut trial.app_database_url
                } else {
                    &mut trial.database_url
                };
                url.push_str(&format!("?application_name=test&{key}=other"));
                assert!(trial.for_the_suite(&STACK, &[5432]).is_err(), "{key}");
            }
        }
        let mut trial = local();
        trial.app_database_url.push_str("?application_name=test");
        assert!(trial.for_the_suite(&STACK, &[5432]).is_ok());
    }

    /// Local configuration errors name the setting without echoing its value.
    #[test]
    fn local_settings_refusals_do_not_repeat_values() {
        assert_eq!(super::local_port(" 3000 ").unwrap(), 3000);
        assert!(super::local_port("0").is_err());
        assert_eq!(
            super::local_port("private-marker").unwrap_err(),
            "PORT must be a port number"
        );
        let mut trial = local();
        trial.database_url = "postgres://reader@localhost:5432/private-marker".into();
        let refusal = trial.for_the_suite(&STACK, &[5432]).err().unwrap();
        assert!(!refusal.contains("private-marker"));
    }

    /// The tasks require a database name that psql and SQLx will both use literally.
    #[test]
    fn local_database_names_must_agree_between_clients() {
        for path in [
            "//reports",
            "/reports/../archive",
            "/%2e",
            "/one%3Dtwo",
            "/postgresql%3A%2F%2Fexample",
            "/reports\t",
        ] {
            let url = format!("postgres://reader@localhost{path}");
            assert!(DbUrl::parse("DATABASE_URL", &url).is_err());
        }
        let db = DbUrl::parse(
            "DATABASE_URL",
            "postgres://reader@localhost/monthly%20reports",
        )
        .unwrap();
        assert_eq!(db.name, "monthly reports");
    }

    /// Only the named schemas' tables are emptied, never a migration log.
    #[test]
    fn a_reset_empties_the_named_schemas_and_keeps_the_migration_logs() {
        let one = reset_sql(&["public"]);
        assert!(one.contains("schemaname IN ('public') AND"), "{one}");
        let two = reset_sql(&["public", "other"]);
        assert!(
            two.contains("schemaname IN ('public', 'other') AND"),
            "{two}"
        );
        assert!(two.contains("tablename <> '_sqlx_migrations'"), "{two}");
    }

    #[test]
    fn dotenv_values_are_read_as_the_app_reads_them() {
        let text = "\u{feff}# PORT=1\nPORTAL=2\nexport PORT = 4100 # the app\n\
                    PUBLIC_URL=\"http://127.0.0.1:4100\"\nMAIL_FROM='A <a@b.c>'\nPORT=9\n\
                    TELMONI_XTASK_TEST_HOST='first\nline'\nTELMONI_XTASK_TEST_HOST=second\n\
                    COPIED=\"${TELMONI_XTASK_TEST_HOST}\"\n";
        for (key, expected) in [
            ("PORT", Some("4100")),
            ("PUBLIC_URL", Some("http://127.0.0.1:4100")),
            ("MAIL_FROM", Some("A <a@b.c>")),
            ("COPIED", Some("first\nline")),
            ("DATABASE_URL", None),
        ] {
            assert_eq!(dotenv_value(text, key).unwrap().as_deref(), expected);
        }
        for malformed in ["PORT=4100\nBROKEN=unquoted private value", "PORT=41\0"] {
            assert_eq!(dotenv_value(malformed, "PORT"), Err(()));
        }
    }

    /// A synthetic `.env`: spaces around `=`, quotes, a value over two lines,
    /// a repeated key, and values copied from the file and from the environment.
    const SYNTHETIC: &str = "\u{feff}# PORT=1\nexport PORT = 4100 # the app\nHOST=local\n\
        PUBLIC_URL=\"http://127.0.0.1:${PORT}\"\nMAIL_FROM='A <a@b.c>'\n\
        LINES=\"first\nsecond\"\nLINES=later\nCOPIED=\"${LINES}\"\nPORT=9\n\
        PADDED=\" kept \"\nBLANK=\nUNSET_COPY=${NOWHERE}\nLAST=end";

    /// In the child: what these tasks read from `.env` is what the server's
    /// loader (`dotenvy::from_read`, then a trimmed, non-blank variable) leaves
    /// in its environment.
    fn the_server_reads_the_same() {
        let keys = [
            "PORT",
            "HOST",
            "PUBLIC_URL",
            "MAIL_FROM",
            "LINES",
            "COPIED",
            "PADDED",
            "BLANK",
            "UNSET_COPY",
            "LAST",
            "ABSENT",
        ];
        let read = keys.map(|key| super::checked_setting(key).unwrap());
        assert!(keys[1..].iter().all(|key| std::env::var_os(key).is_none()));
        dotenvy::from_read(std::fs::read(".env").unwrap().as_slice()).unwrap();
        let served = keys.map(|key| {
            std::env::var(key)
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        });
        assert_eq!(read, served);
        // The exported PORT wins inside a copied value too, and a repeated
        // key keeps its first value.
        let expected = [
            Some("4200"),
            Some("local"),
            Some("http://127.0.0.1:4200"),
            Some("A <a@b.c>"),
            Some("first\nsecond"),
            Some("first\nsecond"),
            Some("kept"),
            None,
            None,
            Some("end"),
            None,
        ];
        assert_eq!(read.each_ref().map(Option::as_deref), expected);
    }

    /// A file that cannot be parsed is refused whole, and never quoted.
    #[test]
    fn a_malformed_settings_file_is_refused_without_its_values() {
        let file =
            std::env::temp_dir().join(format!("telmoni-xtask-broken-{}", std::process::id()));
        let path = file.to_str().unwrap();
        for text in [
            "PORT=4100\nMAIL_FROM=Telmoni <secret-marker@example.com>\n",
            "PORT=4100\nTOKEN=\"secret-marker\n",
            "PORT=4100\nsecret-marker\n",
            "PORT=4100\nTOKEN=secret-marker\0\n",
        ] {
            std::fs::write(&file, text).unwrap();
            let refused = super::file_setting(path, "PORT").unwrap_err();
            assert_eq!(refused, format!("{path} has a setting that cannot be read"));
        }
        std::fs::write(&file, [b'P', b'=', 0xff]).unwrap();
        let refused = super::file_setting(path, "P").unwrap_err();
        assert_eq!(refused, format!("{path} cannot be read: invalid data"));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(super::file_setting(path, "PORT"), Ok(None));
    }

    /// Local commands prefer an exported value, then the local file, then the example.
    #[test]
    fn local_settings_preserve_precedence_without_exporting_the_file() {
        const CHILD: &str = "TELMONI_XTASK_SETTINGS_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            assert_eq!(super::local_setting("PORT").unwrap(), "4200");
            assert_eq!(super::local_setting("HOST").unwrap(), "local");
            assert_eq!(super::local_setting("EXAMPLE_ONLY").unwrap(), "default");
            assert_eq!(std::env::var_os("HOST"), None);
            the_server_reads_the_same();
            return;
        }
        let dir =
            std::env::temp_dir().join(format!("telmoni-xtask-settings-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(".env"), SYNTHETIC).unwrap();
        std::fs::write(
            dir.join(".env.example"),
            "PORT=3000\nHOST=example\nEXAMPLE_ONLY=default\n",
        )
        .unwrap();
        let no_listener = CHILDREN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .current_dir(&dir)
            .env_clear()
            .env(CHILD, "1")
            .env("PORT", "4200")
            .args([
                "--exact",
                "tests::local_settings_preserve_precedence_without_exporting_the_file",
            ])
            .output()
            .unwrap();
        drop(no_listener);
        std::fs::remove_dir_all(dir).unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
    }

    /// The app's login takes its password from `APP_DATABASE_URL`, quoted.
    #[test]
    fn the_app_login_takes_its_password_from_its_url() {
        let sql =
            app_login_sql("postgresql://telmoni_app:it%27s%40p@127.0.0.1:5432/telmoni").unwrap();
        assert!(sql.contains("PASSWORD 'it''s@p'"), "{sql}");
        for refused in [
            "postgresql://telmoni:pw@127.0.0.1:5432/telmoni",
            "postgresql://telmoni_app@127.0.0.1:5432/telmoni",
            "postgresql://telmoni_app:a$login$b@127.0.0.1:5432/telmoni",
            "not a url",
        ] {
            assert!(app_login_sql(refused).is_err(), "{refused}");
        }
        let url = DbUrl::parse("X", "postgresql://u:p@[::1]/d").unwrap();
        assert_eq!(
            (url.host.as_str(), url.port, url.name.as_str()),
            ("::1", 5432, "d")
        );
    }

    #[test]
    fn a_printed_url_leaves_the_password_out() {
        assert_eq!(
            without_password("postgresql://telmoni:telmoni_dev@127.0.0.1:5432/telmoni"),
            "postgresql://telmoni@127.0.0.1:5432/telmoni"
        );
        assert_eq!(
            without_password("postgresql://u:p@ss@db.example/x"),
            "postgresql://u@db.example/x"
        );
        assert_eq!(
            without_password("postgresql://127.0.0.1/telmoni"),
            "postgresql://127.0.0.1/telmoni"
        );
        for (url, printed) in [
            ("postgresql://u@db/x?password=p", "postgresql://u@db/x"),
            ("postgresql://db/x?user=u&password=p", "postgresql://db/x"),
            (
                "postgresql://u:p@db/x?application_name=a@b",
                "postgresql://u@db/x",
            ),
            ("postgresql://[::1]:5432/x", "postgresql://[::1]:5432/x"),
            ("postgresql://u:p/ss@db/x", "(not a database URL)"),
            ("postgresql://u:123/private@db/x", "(not a database URL)"),
            ("unknown://private-value", "(not a database URL)"),
            ("host=db password=p", "(not a database URL)"),
        ] {
            assert_eq!(without_password(url), printed, "{url}");
        }
    }
}
