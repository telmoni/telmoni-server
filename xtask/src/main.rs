//! Project tasks: `cargo xtask <task>`. Run `cargo xtask` for the list.
//! The local settings (the database URLs, `PORT`, `PUBLIC_URL`) come from the
//! environment, then `.env`, then `.env.example`.

use std::{
    env,
    process::{Command, ExitCode},
};

mod docs;

use xtask::{Local, Stack, has, run, run_env};

/// The local services, and the app's address: 127.0.0.1, not `localhost`,
/// since cookies ignore ports and other local servers use `localhost`.
const STACK: Stack = Stack {
    postgres: "telmoni-postgres",
    services: &["postgres", "dex", "mailpit"],
    package: "telmoni-server",
    bin: "telmoni-server",
    schemas: &["public"],
    host: "127.0.0.1",
};
/// The scenarios the suite adds here, since Mailpit runs.
const MAILED: &str = "invite_by_mail,mail_invite";

const HELP: &str = "\
cargo xtask <task>

  dev              run the app: starts Postgres, Dex and Mailpit, applies the
                   migrations, then `topcoat dev` on PORT and PUBLIC_URL from
                   .env (http://127.0.0.1:3000 by default; rebuilds and
                   reloads on change). DISABLE_WEBSITE in .env says what
                   / opens: the console when true; when false, the
                   website, with /docs for guides and /auth for the
                   console.
  db               start Postgres, Dex and Mailpit and apply the migrations
                   (`telmoni-server migrate`)
    db stop        stop the containers; the data survives
    db reset       empty every table (keeps the schema)
    db wipe        stop the containers and delete the data volume
    db shell       psql into the database
  all              the whole suite: `check`, then `e2e`; stops at the first
                   failure and EMPTIES the dev database

  check            cargo fmt and topcoat fmt, clippy, tests, cargo-deny
  check-cli <bin>  test a separate machine client against the core on loopback
  docs dev         preview the public site with live reload, without Postgres
  docs check       check the public site and its static export without Postgres
  docs build       export the release site to an empty or absent dist/
  e2e              a real browser (Chrome or Chromium) through the default
                   scenarios and both mailed invitations on PORT;
                   EMPTIES the dev database
";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str);
    xtask::exit(match arg(0) {
        Some("dev") => dev(),
        Some("db") => STACK.db_task(arg(1), HELP),
        Some("all") => check().and_then(|()| e2e()),
        Some("check") => check(),
        Some("docs") => docs::task(&args[1..]),
        Some("check-cli") if args.len() == 2 => check_cli(&args[1]),
        Some("check-cli") => Err("usage: cargo xtask check-cli <path to the telmoni CLI>".into()),
        Some("e2e") => e2e(),
        Some("-h" | "--help" | "help") | None => {
            print!("{HELP}");
            Ok(())
        }
        Some(other) => Err(format!("unknown task `{other}`\n\n{HELP}")),
    })
}

/// The app as the browser suite runs it: on the database just emptied, with
/// the local Dex and Mailpit (`.env` never overrides a set variable).
fn e2e_app(local: &Local) -> Command {
    let mut app = Command::new(format!("target/debug/{}", STACK.bin));
    local.configure_suite_server(&mut app, &STACK);
    let redirect = format!("{}/auth/callback", local.public_url);
    app.envs([
        ("OIDC_ISSUER", "http://127.0.0.1:5556/dex"),
        ("OIDC_CLIENT_ID", "telmoni"),
        ("OIDC_CLIENT_SECRET", "telmoni-dex-secret"),
        ("OIDC_REDIRECT_URL", redirect.as_str()),
        ("SMTP_URL", "smtp://127.0.0.1:1025"),
        ("MAIL_FROM", "Telmoni <noreply@localhost>"),
        ("DISABLE_WEBSITE", "false"),
        ("AGENT_DOCS_FILE", ""),
        ("AGENT_MODEL_PROVIDER", ""),
    ]);
    app
}

/// The auth tests run against a real Postgres, and `.cargo/config.toml`
/// raises the test threads' stack.
fn check() -> Result<(), String> {
    STACK.up()?;
    xtask::check_with_tests(
        || {
            // `cargo fmt` leaves macro bodies alone; `topcoat fmt` formats `view!`.
            if !has("topcoat") {
                return Err("topcoat-cli is missing: cargo install topcoat-cli --locked".into());
            }
            run("topcoat", &["fmt", "--check", "crates/console/src"])?;
            docs::format()?;
            // The startup tests run the built binary, which loads its assets
            // before it reads the deployment's parts: a clean checkout has none.
            run(
                "topcoat",
                &[
                    "asset",
                    "bundle",
                    "--package",
                    STACK.package,
                    "--bin",
                    STACK.bin,
                ],
            )
        },
        || {
            run(
                "cargo",
                &[
                    "test",
                    "--locked",
                    "--workspace",
                    "--exclude",
                    "telmoni-docs",
                ],
            )?;
            docs::test()
        },
    )
}

/// The CLI's release gate uses only Postgres and a fresh test database.
fn check_cli(binary: &str) -> Result<(), String> {
    let stack = Stack {
        services: &["postgres"],
        ..STACK
    };
    xtask::check_cli(
        &stack,
        "telmoni-router-tests",
        &["built_cli_signs_in_and_lists_its_workspaces"],
        binary,
    )
}

/// `topcoat dev`: builds the app, bundles its assets (the Tailwind stylesheet
/// and the runtime script), serves it and rebuilds on change.
fn dev() -> Result<(), String> {
    STACK.db()?;
    STACK.topcoat_dev()
}

fn e2e() -> Result<(), String> {
    let local = Local::read()?;
    local.refuse_a_running_server()?;
    STACK.up()?;
    let local = local.for_the_suite(&STACK, &STACK.published_ports()?)?;
    run(
        "cargo",
        &[
            "build",
            "--package",
            STACK.package,
            "--package",
            "telmoni-e2e",
        ],
    )?;
    // The server never migrates: the schema first, then empty tables.
    STACK.migrate_built(&local)?;
    STACK.reset_database()?;
    // The stylesheet and the runtime script are bundled beside the binary.
    run(
        "topcoat",
        &[
            "asset",
            "bundle",
            "--package",
            STACK.package,
            "--bin",
            STACK.bin,
        ],
    )?;

    println!("$ target/debug/{}", STACK.bin);
    let mut server = e2e_app(&local)
        .spawn()
        .map_err(|e| format!("could not start the app: {e}"))?;
    let ready = (0..120).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(250));
        xtask::answers_on((STACK.host, local.port))
    });
    let result = if ready {
        // The app just started, whatever the environment says.
        let extra = xtask::e2e_extra(env::var("E2E_EXTRA").ok().as_deref(), MAILED);
        run_env(
            "target/debug/telmoni-e2e",
            &[],
            &[("E2E_BASE_URL", &local.public_url), ("E2E_EXTRA", &extra)],
        )
    } else {
        Err(format!(
            "the app did not start listening on :{}",
            local.port
        ))
    };
    let _ = server.kill();
    let _ = server.wait();
    result
}

#[cfg(test)]
mod tests {
    use xtask::{Local, e2e_extra};

    use super::{MAILED, STACK, e2e_app};

    /// `.env.example`'s local settings, as the tasks read them.
    fn local() -> Local {
        Local {
            database_url: "postgresql://telmoni:owner_pw@127.0.0.1:5432/telmoni".into(),
            app_database_url: "postgresql://telmoni_app:app_pw@127.0.0.1:5432/telmoni".into(),
            port: 3000,
            public_url: "http://127.0.0.1:3000".into(),
        }
    }

    /// The browser suite's app uses the database the suite empties, which
    /// these settings may run on.
    #[test]
    fn the_e2e_app_uses_the_database_it_empties() {
        let app = e2e_app(&local());
        assert_eq!(app.get_program(), "target/debug/telmoni-server");
        let envs: Vec<_> = app.get_envs().collect();
        for (key, value) in [
            ("DATABASE_URL", local().database_url.as_str()),
            ("APP_DATABASE_URL", local().app_database_url.as_str()),
            ("HOST", "127.0.0.1"),
            ("PGPORT", "5432"),
            ("PORT", "3000"),
            ("PUBLIC_URL", "http://127.0.0.1:3000"),
            ("AUTH_DISABLE_SIGNUP", "false"),
            ("TRUSTED_PROXY_HOPS", "0"),
            ("OIDC_ISSUER", "http://127.0.0.1:5556/dex"),
            ("OIDC_CLIENT_ID", "telmoni"),
            ("OIDC_CLIENT_SECRET", "telmoni-dex-secret"),
            ("OIDC_REDIRECT_URL", "http://127.0.0.1:3000/auth/callback"),
            ("SMTP_URL", "smtp://127.0.0.1:1025"),
            ("MAIL_FROM", "Telmoni <noreply@localhost>"),
            ("DISABLE_WEBSITE", "false"),
            ("AGENT_DOCS_FILE", ""),
            ("AGENT_MODEL_PROVIDER", ""),
        ] {
            assert!(
                envs.contains(&(key.as_ref(), Some(value.as_ref()))),
                "{key}"
            );
        }
        assert!(local().for_the_suite(&STACK, &[5432]).is_ok());
        assert!(local().for_the_suite(&STACK, &[5433]).is_err());
    }

    /// The mailed invitations join the scenarios `E2E_EXTRA` names, never
    /// replace them.
    #[test]
    fn the_suite_adds_the_mailed_invitations() {
        assert_eq!(e2e_extra(None, MAILED), "invite_by_mail,mail_invite");
        assert_eq!(e2e_extra(Some(" "), MAILED), "invite_by_mail,mail_invite");
        assert_eq!(
            e2e_extra(Some("tour"), MAILED),
            "tour,invite_by_mail,mail_invite"
        );
    }
}
