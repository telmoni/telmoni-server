//! The web app, on Topcoat: everything is rendered on the server, and the
//! interactive bits (menus, the rail, panels, search, shortcuts) are native
//! HTML or Topcoat runtime expressions compiled to JavaScript. No wasm, no
//! client build.
//!
//! The work is the backend's: `telmoni-auth` (sign-in, sessions,
//! workspaces, row-level security) assembled by `telmoni-server`.

// Topcoat views are deeply nested types.
#![recursion_limit = "256"]

mod app;
mod assistant;
mod audit;
mod components;
mod guard;
mod links;
mod load;
mod mcp;
mod notice;
mod request_log;

use std::{ffi::OsString, net::SocketAddr, path::Path, process::ExitCode};

use anyhow::Context;
use telmoni_auth::Auth;
use telmoni_mail::Mailer;
use telmoni_server::{Migrator, Parts, setting};
use topcoat::{
    asset::{AssetBundle, RouterBuilderAssetExt},
    context::BaseUrl,
    router::{HeaderMap, HeaderName, Router, TrustedProxies},
    session::{SessionTokenStore, cookie::CookieTokenStore},
};

/// The site's public address, for links people copy (invitations) and
/// `Secure` cookies: `PUBLIC_URL`, or the bind address when that is this
/// machine's own. Bound anywhere else, nothing could guess it.
fn public_url(set: Option<String>, host: &str, port: u16) -> anyhow::Result<String> {
    match set {
        Some(url) => Ok(url),
        None if telmoni_types::is_loopback_host(host) => Ok(listen_url(host, port)),
        None => anyhow::bail!(
            "PUBLIC_URL is required when HOST is not a loopback address: links and cookies need the address people use"
        ),
    }
}

/// `TRUSTED_PROXY_HOPS`: how many addresses the proxies in front of this
/// server append to `X-Forwarded-For`. Unset is 0, which trusts none.
fn proxy_hops(set: Option<&str>) -> anyhow::Result<u8> {
    set.map_or(Ok(0), str::parse)
        .ok()
        .filter(|hops| *hops <= 99)
        .context("TRUSTED_PROXY_HOPS must be between 0 and 99")
}

/// `LOCATION_HEADERS`: the request headers a trusted proxy puts a place name
/// in, most specific first, separated by commas. Unset is none.
fn location_headers(set: Option<&str>) -> anyhow::Result<Vec<HeaderName>> {
    let Some(set) = set else {
        return Ok(Vec::new());
    };
    let names: Vec<HeaderName> = set
        .split(',')
        .map(|name| HeaderName::from_bytes(name.trim().as_bytes()))
        .collect::<Result<_, _>>()
        .ok()
        .filter(|names: &Vec<HeaderName>| (1..=5).contains(&names.len()))
        .context("LOCATION_HEADERS must be one to five header names, separated by commas")?;
    Ok(names)
}

/// The proxies in front: how many `X-Forwarded-For` entries to believe, and
/// the headers they put a place name in (`LOCATION_HEADERS`).
#[derive(Clone, Default)]
pub struct Proxies {
    pub hops: u8,
    pub location_headers: Vec<HeaderName>,
}

/// Where a session begins, from the headers a trusted proxy sets; none when
/// no proxy is trusted, since then anyone could send them.
#[derive(Clone, Default)]
pub(crate) struct Locations(Vec<HeaderName>);

impl Locations {
    fn trusted(proxies: Proxies) -> Self {
        Self(if proxies.hops == 0 {
            Vec::new()
        } else {
            proxies.location_headers
        })
    }

    /// The headers' nonblank place names, in order, joined. One sent
    /// twice is none: which copy the proxy set is not ours to guess.
    pub(crate) fn place(&self, headers: &HeaderMap) -> Option<String> {
        let parts: Vec<_> = self
            .0
            .iter()
            .filter_map(|name| guard::single_header(headers, name))
            .filter_map(|value| std::str::from_utf8(value.as_bytes()).ok())
            .filter_map(telmoni_auth::session::location)
            .collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

fn listen_url(host: &str, port: u16) -> String {
    match host.parse::<std::net::IpAddr>() {
        Ok(ip) => format!("http://{}", std::net::SocketAddr::new(ip, port)),
        Err(_) => format!("http://{host}:{port}"),
    }
}

/// Who sends mail, if anyone: invitations to an address are mailed when this
/// holds a mailer, and shown as a link to pass on when it does not.
#[derive(Clone, Default)]
pub struct Mail(pub Option<Mailer>);

/// The app's router: its routes, the auth service, the asset bundle (the
/// stylesheet, fonts and runtime script), the public address, the mailer,
/// the assistant (`Agent::disabled` for none), and the proxies in front.
///
/// # Errors
/// When `base_url` is not an absolute HTTP(S) URL.
pub fn router(
    auth: Auth,
    assets: AssetBundle,
    base_url: &str,
    mail: Mail,
    assistant: telmoni_agent::Agent,
    proxies: Proxies,
) -> anyhow::Result<Router> {
    let base = checked_base_url(base_url)?;
    Ok(build_router(auth, assets, base, mail, assistant, proxies))
}

fn build_router(
    auth: Auth,
    assets: AssetBundle,
    base: BaseUrl,
    mail: Mail,
    assistant: telmoni_agent::Agent,
    proxies: Proxies,
) -> Router {
    tracing::debug!(trusted_proxy_hops = proxies.hops, "router configured");
    let endpoint = mcp::Endpoint::new(&authority(&base));
    app::router()
        .layer(request_log::RequestLog)
        .trusted_proxies(TrustedProxies::new().nearest(usize::from(proxies.hops)))
        .assets(assets)
        .with(base)
        // Topcoat carries the session token in a `__Host-` cookie (Secure,
        // HttpOnly, SameSite=Lax); `telmoni-auth` keeps only its hash.
        .with(SessionTokenStore::new(
            CookieTokenStore::new().name("telmoni_session"),
        ))
        .with(auth)
        .with(assistant)
        .with(Locations::trusted(proxies))
        .with(app::docs::Corpus::default())
        .with(mail)
        .with(endpoint)
        .build()
}

/// The host people reach the site at, and its port when the address names
/// one: what a request's `Host` must say.
fn authority(base: &BaseUrl) -> String {
    url::Url::parse(base.as_str())
        .ok()
        .and_then(|url| {
            let host = url.host_str()?;
            Some(match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            })
        })
        .unwrap_or_default()
}

/// `PORT`: 3000 when unset; refused when set to something that is no port,
/// rather than quietly serving somewhere else.
fn port(set: Option<&str>) -> anyhow::Result<u16> {
    set.map_or(Ok(3000), |p| {
        p.parse()
            .ok()
            .filter(|&port: &u16| port != 0)
            .context("PORT must be a port number (1 to 65535)")
    })
}

/// A build's binary: serve, or with the one argument `migrate` apply the
/// core's schema and then `migrations`, the build's own, and exit. Migrating
/// reads `DATABASE_URL` and the log settings alone; serving validates every
/// setting before any provider call, and never signs in as the tables' owner.
pub fn main(
    service: telmoni_log::Service,
    migrations: Option<Migrator>,
    parts: impl AsyncFnOnce(&telmoni_server::Settings) -> anyhow::Result<Parts>,
) -> ExitCode {
    // dotenvy sets variables while the process still has a single thread.
    let env_file = load_env_file(Path::new(".env"));
    // A refusal is reported by `init` itself.
    if telmoni_log::init(service).is_err() {
        return ExitCode::FAILURE;
    }
    let done = env_file
        .and_then(|()| command(std::env::args_os()))
        .and_then(|command| Ok((command, runtime()?)))
        .and_then(|(command, runtime)| match command {
            Command::Serve => runtime.block_on(start(migrations.as_ref(), parts)),
            Command::Migrate => runtime.block_on(telmoni_server::migrate(migrations.as_ref())),
        });
    telmoni_log::finish(done)
}

fn load_env_file(path: &Path) -> anyhow::Result<()> {
    // A parent directory's credentials belong to a different application.
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !path.is_symlink() => return Ok(()),
        Err(e) => anyhow::bail!(".env cannot be read: {}", e.kind()),
    };
    // dotenvy passes values to set_var, which panics on a NUL.
    anyhow::ensure!(!bytes.contains(&0), ".env contains a NUL byte");
    env_file_loaded(dotenvy::from_read(bytes.as_slice()))
}

/// dotenvy's parse errors include the original line.
fn env_file_loaded(loaded: Result<(), dotenvy::Error>) -> anyhow::Result<()> {
    match loaded {
        Ok(()) => Ok(()),
        Err(dotenvy::Error::Io(e)) => anyhow::bail!(".env cannot be read: {}", e.kind()),
        Err(_) => {
            anyhow::bail!(".env has a line that cannot be read: quote any value with a space")
        }
    }
}

/// What the binary was started to do.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Serve,
    /// Apply the schema as the tables' owner, then exit.
    Migrate,
}

/// Nothing after the program's name serves; `migrate` alone migrates. Any
/// other argument is refused unrepeated: it could contain a secret.
fn command(mut args: impl Iterator<Item = OsString>) -> anyhow::Result<Command> {
    match (args.nth(1), args.next()) {
        (None, _) => Ok(Command::Serve),
        (Some(only), None) if only == "migrate" => Ok(Command::Migrate),
        _ => anyhow::bail!(
            "the server takes no arguments but `migrate`: its settings come from the environment"
        ),
    }
}

/// The runtime to serve on: Tokio's multi-threaded one, with worker stacks
/// of 8 MiB rather than 2. A console page is one deep async render, and an
/// unoptimised build's frames are large enough to overflow the default.
fn runtime() -> anyhow::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(8 * 1024 * 1024)
        .build()
        .context("starting the runtime")
}

/// The core's settings first, then the build's parts, then the database: a
/// setting refused stops the server before anything is connected or called.
async fn start(
    build: Option<&Migrator>,
    parts: impl AsyncFnOnce(&telmoni_server::Settings) -> anyhow::Result<Parts>,
) -> anyhow::Result<()> {
    let settings = Settings::from_env().await?;
    let parts = parts(&settings.server).await?;
    serve(settings, parts, build).await
}

/// Every setting the core reads, checked together.
struct Settings {
    addresses: Vec<SocketAddr>,
    base: BaseUrl,
    proxies: Proxies,
    assets: AssetBundle,
    assistant: Option<telmoni_agent::Config>,
    server: telmoni_server::Settings,
}

impl Settings {
    async fn from_env() -> anyhow::Result<Self> {
        let host = setting("HOST")?.unwrap_or_else(|| "127.0.0.1".into());
        let port = port(setting("PORT")?.as_deref())?;
        let public = public_url(setting("PUBLIC_URL")?, &host, port)?;
        let base = checked_base_url(&public)?;
        let server = telmoni_server::Settings::from_env(public)?;
        let proxies = Proxies {
            hops: proxy_hops(setting("TRUSTED_PROXY_HOPS")?.as_deref())?,
            location_headers: location_headers(setting("LOCATION_HEADERS")?.as_deref())?,
        };
        let assistant = telmoni_agent::Config::from_settings(setting)?;
        let addresses = tokio::net::lookup_host((host.as_str(), port))
            .await
            .map_err(|_| anyhow::anyhow!("HOST could not be resolved"))?
            .collect::<Vec<_>>();
        anyhow::ensure!(!addresses.is_empty(), "HOST has no addresses");
        Ok(Self {
            base,
            proxies,
            assistant,
            // Last: every setting is refused before the filesystem is read.
            assets: AssetBundle::load()
                .context("the asset bundle beside the binary (run `topcoat asset bundle`)")?,
            server,
            addresses,
        })
    }
}

fn checked_base_url(value: &str) -> anyhow::Result<BaseUrl> {
    let base = BaseUrl::new(value).context("PUBLIC_URL")?;
    let url = url::Url::parse(base.as_str()).context("PUBLIC_URL")?;
    anyhow::ensure!(
        url.username().is_empty() && url.password().is_none(),
        "PUBLIC_URL must not contain credentials"
    );
    Ok(base)
}

/// Assemble the backend with `parts` and serve until stopped, on `HOST` and
/// `PORT` (default 127.0.0.1:3000).
async fn serve(settings: Settings, parts: Parts, build: Option<&Migrator>) -> anyhow::Result<()> {
    let Settings {
        addresses,
        base,
        proxies,
        assets,
        assistant,
        server,
    } = settings;
    if proxies.hops == 0 && !proxies.location_headers.is_empty() {
        tracing::warn!(
            event = "server.location_headers_ignored",
            "LOCATION_HEADERS is set but TRUSTED_PROXY_HOPS is 0: no proxy is trusted to set them"
        );
    }
    // Auth reads it too: whether deleting an account takes a mailed code.
    let mail = Mail(parts.mail.clone().map(Mailer::new));
    if mail.0.is_some() {
        tracing::info!(
            event = "server.mail_ready",
            "invitations to an address are mailed"
        );
    } else {
        tracing::info!(
            event = "server.mail_off",
            "no mail transport: invitations are links to pass on"
        );
    }
    let auth = telmoni_server::assemble(server, parts, build).await?;
    let assistant = telmoni_agent::Agent::configured(auth.clone(), assistant)?;
    let router = build_router(auth, assets, base, mail, assistant.clone(), proxies);
    let listener = tokio::net::TcpListener::bind(addresses.as_slice())
        .await
        .map_err(|e| anyhow::anyhow!("binding the server socket: {}", e.kind()))?;
    let bound = listener
        .local_addr()
        .map_err(|e| anyhow::anyhow!("reading the server socket: {}", e.kind()))?;
    assistant.maintain();
    tracing::info!(
        event = "server.listening",
        port = bound.port(),
        loopback = bound.ip().is_loopback(),
        "listening"
    );
    let listener = Accepting(listener);
    #[cfg(debug_assertions)]
    topcoat::dev::notify_ready(Some(bound)).await;
    let served = topcoat::router::internal_serve(listener, router.into(), shutdown()).await;
    // Answers outlive their requests; end them before the runtime drops them.
    assistant.shutdown().await;
    served?;
    tracing::info!(
        event = "server.stopped",
        "stopped serving: every request finished or timed out"
    );
    Ok(())
}

/// The server's socket, for Topcoat to accept from. Topcoat stops serving,
/// and cuts every connection, on the first `accept` that fails; this one
/// waits and tries again, so running out of file descriptors costs a moment,
/// not the server.
struct Accepting(tokio::net::TcpListener);

impl topcoat::router::Listener for Accepting {
    type Io = tokio::net::TcpStream;

    async fn accept(&mut self) -> std::io::Result<(Self::Io, Option<SocketAddr>)> {
        use std::io::ErrorKind::{ConnectionAborted, ConnectionRefused, ConnectionReset};
        loop {
            match self.0.accept().await {
                Ok((stream, address)) => return Ok((stream, Some(address))),
                // The client gave up before it was taken: the next one is waiting.
                Err(e)
                    if matches!(
                        e.kind(),
                        ConnectionAborted | ConnectionRefused | ConnectionReset
                    ) => {}
                Err(e) => {
                    tracing::warn!(
                        event = "server.accept_failed",
                        kind = %e.kind(),
                        "a connection could not be accepted; trying again in a second"
                    );
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
        }
    }

    fn tcp_addr(&self) -> Option<SocketAddr> {
        self.0.local_addr().ok()
    }
}

/// Ctrl+C, or SIGTERM on Unix, as Topcoat's own `serve` waits for, logged as
/// it arrives. A signal that cannot be watched is logged and never fires.
async fn shutdown() {
    let interrupt = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::warn!(event = "server.signal_unwatched", signal = "interrupt", error = %e, "cannot watch for Ctrl+C");
            std::future::pending::<()>().await;
        }
        "interrupt"
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                terminate.recv().await;
            }
            Err(e) => {
                tracing::warn!(event = "server.signal_unwatched", signal = "SIGTERM", error = %e, "cannot watch for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
        "SIGTERM"
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<&str>();
    let signal = tokio::select! {
        signal = interrupt => signal,
        signal = terminate => signal,
    };
    tracing::info!(
        event = "server.shutting_down",
        signal,
        "shutting down: taking no new connections, finishing the requests in flight"
    );
}

#[cfg(test)]
mod tests {
    use super::{
        Command, HeaderMap, Locations, Proxies, checked_base_url, command, env_file_loaded,
        listen_url, load_env_file, location_headers, port, proxy_hops, public_url,
    };
    use telmoni_log::test_support::{passed, rerun};

    /// The template copied to a first `.env` must start the server: its
    /// assistant settings are read as `setting` reads them.
    #[test]
    fn the_env_template_starts_the_assistant_settings() {
        let template = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.env.example");
        let settings = dotenvy::from_path_iter(template)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let get = |name: &str| {
            Ok(settings
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.trim().to_owned())
                .filter(|value| !value.is_empty()))
        };
        telmoni_agent::Config::from_settings(get).unwrap();
    }

    /// `LOCATION_HEADERS` names one to five headers, and is read only behind a trusted proxy.
    #[test]
    fn location_headers_are_named_and_trusted_only_behind_a_proxy() {
        assert!(location_headers(None).unwrap().is_empty());
        let names = location_headers(Some("x-city, x-country")).unwrap();
        for bad in ["", "x-city,", "bad header", "a,b,c,d,e,f"] {
            assert!(location_headers(Some(bad)).is_err(), "{bad:?}");
        }
        let mut headers = HeaderMap::new();
        headers.insert("x-city", " Lisbon ".parse().unwrap());
        headers.insert("x-country", "PT".parse().unwrap());
        let read = |hops, headers: &HeaderMap| {
            Locations::trusted(Proxies {
                hops,
                location_headers: names.clone(),
            })
            .place(headers)
        };
        assert_eq!(read(1, &headers).as_deref(), Some("Lisbon, PT"));
        assert_eq!(read(0, &headers), None, "anyone could send them");
        headers.append("x-city", "Porto".parse().unwrap());
        assert_eq!(
            read(1, &headers).as_deref(),
            Some("PT"),
            "a header sent twice is none"
        );
        headers.insert("x-city", "\u{200d}".parse().unwrap());
        assert_eq!(read(1, &headers).as_deref(), Some("PT"));
        headers.insert("x-country", "\u{3164}".parse().unwrap());
        assert_eq!(read(1, &headers), None);
    }

    /// Unexpected arguments exit before the server asks for its parts.
    #[test]
    fn main_rejects_unexpected_arguments_before_loading_parts() {
        const CHILD: &str = "TELMONI_ARGUMENTS_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let service = telmoni_log::Service {
                name: "test",
                version: "42.test",
            };
            let code = super::main(service, None, async |_| panic!("the harness has arguments"));
            assert_eq!(code, std::process::ExitCode::FAILURE);
            return;
        }
        let dir = std::env::temp_dir().join(telmoni_log::new_request_id());
        std::fs::create_dir(&dir).unwrap();
        passed(
            rerun("tests::main_rejects_unexpected_arguments_before_loading_parts")
                .current_dir(&dir)
                .env_clear()
                .env(CHILD, "1"),
        );
        std::fs::remove_dir(dir).unwrap();
    }

    /// Parse and read failures never quote the contents of the settings file.
    #[test]
    fn an_unreadable_env_file_is_refused_unquoted() {
        let file = "PORT=3000\nMAIL_FROM=Telmoni <secret-marker@example.com>\nPUBLIC_URL=x\n";
        let loaded = dotenvy::from_read_iter(file.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .map(drop);
        let refused = format!("{:#}", env_file_loaded(loaded).unwrap_err());
        assert!(refused.starts_with(".env has a line"), "{refused}");
        assert!(!refused.contains("secret-marker"), "{refused}");
        let denied = dotenvy::Error::Io(std::io::ErrorKind::PermissionDenied.into());
        let refused = env_file_loaded(Err(denied)).unwrap_err().to_string();
        assert_eq!(refused, ".env cannot be read: permission denied");
    }

    /// A child with no settings cannot inherit its parent's file.
    #[test]
    fn only_the_local_settings_file_is_loaded() {
        let parent = std::env::temp_dir().join(telmoni_log::new_request_id());
        let child = parent.join("child");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(parent.join(".env"), "BROKEN=not quoted").unwrap();
        let file = child.join(".env");
        assert!(load_env_file(&file).is_ok());
        std::fs::write(&file, b"TEST_VALUE=private\0text").unwrap();
        assert_eq!(
            load_env_file(&file).unwrap_err().to_string(),
            ".env contains a NUL byte"
        );
        std::fs::remove_dir_all(parent).unwrap();
    }

    /// Public links may carry a mount prefix but never login credentials.
    #[test]
    fn public_links_exclude_credentials() {
        assert_eq!(
            checked_base_url("https://example.com/app")
                .unwrap()
                .prefix(),
            "/app"
        );
        let error = checked_base_url("https://user:marker@example.com/app").unwrap_err();
        assert_eq!(error.to_string(), "PUBLIC_URL must not contain credentials");
        assert!(checked_base_url("https://example.com:65536/app").is_err());
    }

    /// The program's name alone serves and `migrate` alone migrates; any
    /// other argument is refused, unrepeated.
    #[test]
    fn arguments_are_refused_without_being_repeated() {
        let run = |args: &[&str]| command(args.iter().map(Into::into));
        assert_eq!(run(&["telmoni"]).unwrap(), Command::Serve);
        assert_eq!(run(&["telmoni", "migrate"]).unwrap(), Command::Migrate);
        for refused in [
            &["telmoni", "--secret-marker"][..],
            &["telmoni", "migrate", "--secret-marker"],
            &["telmoni", "secret-marker", "migrate"],
            &["telmoni", "Migrate"],
        ] {
            let refused = run(refused).unwrap_err().to_string();
            assert!(!refused.contains("secret-marker"), "{refused}");
        }
    }

    /// Every bind address, IPv6 included, makes an origin Topcoat accepts.
    #[test]
    fn bind_addresses_form_valid_public_origins() {
        for (host, expected) in [
            ("::1", "http://[::1]:3000"),
            ("2001:db8::1", "http://[2001:db8::1]:3000"),
            ("127.0.0.1", "http://127.0.0.1:3000"),
            ("localhost", "http://localhost:3000"),
        ] {
            let url = listen_url(host, 3000);
            assert_eq!(url, expected);
            assert!(topcoat::context::BaseUrl::new(&url).is_ok());
        }
    }

    /// Unset is 3000; anything set must be a port.
    #[test]
    fn a_port_is_a_port() {
        assert_eq!(port(None).unwrap(), 3000);
        assert_eq!(port(Some("3001")).unwrap(), 3001);
        assert_eq!(port(Some("65535")).unwrap(), 65535);
        for bad in ["65536", "0", "-1", "3000x", "eighty"] {
            assert!(port(Some(bad)).is_err(), "{bad}");
        }
    }

    /// A refused port is named, never quoted.
    #[test]
    fn invalid_port_values_do_not_reach_startup_errors() {
        let value = "private-config-fixture";
        let error = port(Some(value)).unwrap_err();
        assert_eq!(error.to_string(), "PORT must be a port number (1 to 65535)");
        assert!(!format!("{error:?}").contains(value));
    }

    /// Unset trusts no proxy; anything else is a count up to 99.
    #[test]
    fn proxy_hops_are_counted() {
        assert_eq!(proxy_hops(None).unwrap(), 0);
        assert_eq!(proxy_hops(Some("2")).unwrap(), 2);
        assert_eq!(proxy_hops(Some("99")).unwrap(), 99);
        for bad in ["100", "-1", "two", "256"] {
            assert!(proxy_hops(Some(bad)).is_err(), "{bad}");
        }
    }

    /// Only a loopback bind may go without `PUBLIC_URL`: nothing else could
    /// guess the address people use.
    #[test]
    fn the_public_address_is_set_unless_bound_to_this_machine() {
        let set = Some("https://telmoni.example.com".to_owned());
        for host in ["0.0.0.0", "::", "10.0.0.5", "telmoni.internal"] {
            assert!(public_url(None, host, 3000).is_err(), "{host}");
            assert_eq!(
                public_url(set.clone(), host, 3000).unwrap(),
                "https://telmoni.example.com"
            );
        }
        for (host, expected) in [
            ("127.0.0.1", "http://127.0.0.1:3000"),
            ("::1", "http://[::1]:3000"),
            ("localhost", "http://localhost:3000"),
        ] {
            assert_eq!(public_url(None, host, 3000).unwrap(), expected);
        }
    }
}
