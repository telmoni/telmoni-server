use std::{fs, path::Path, process::Command};

fn refusal(dir: &Path, args: &[&str], settings: &[(&str, &str)], reason: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_telmoni-server"))
        .current_dir(dir)
        .env_clear()
        .env("PORT", "invalid")
        .envs(settings.iter().copied())
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let log =
        String::from_utf8(output.stdout).unwrap() + &String::from_utf8(output.stderr).unwrap();
    assert_eq!(log.matches("event=process.failed").count(), 1, "{log}");
    assert!(log.contains(reason), "{log}");
    assert!(!log.contains("private-marker"), "{log}");
    assert!(!log.contains("server.migrated"), "{log}");
}

/// The binary refuses local settings and arguments in order, before it starts any services.
#[test]
fn startup_refuses_once_before_building_parts() {
    let parent = std::env::temp_dir().join(telmoni_log::new_request_id());
    let working = parent.join("app");
    fs::create_dir_all(&working).unwrap();
    fs::write(parent.join(".env"), "KEY=private-marker parent").unwrap();
    refusal(&working, &["private-marker"], &[], "takes no arguments");
    refusal(&working, &[], &[], "PORT must be");
    refusal(
        &working,
        &[],
        &[
            ("PORT", "3000"),
            (
                "DATABASE_URL",
                "postgres://localhost/db?unrecognized=private-marker",
            ),
            ("APP_DATABASE_URL", "https://example.invalid/private-marker"),
            ("OIDC_CLIENT_ID", "incomplete"),
        ],
        "APP_DATABASE_URL must be a Postgres URL",
    );
    refusal(
        &working,
        &[],
        &[
            ("PORT", "3000"),
            ("DATABASE_URL", "postgres://owner@localhost/db"),
            ("APP_DATABASE_URL", "postgres://app@localhost/db"),
            ("AUTH_DISABLE_SIGNUP", ""),
        ],
        "AUTH_DISABLE_SIGNUP must be true or false",
    );
    refusal(
        &working,
        &[],
        &[
            ("PORT", "3000"),
            ("HOST", "invalid host"),
            ("PUBLIC_URL", "https://example.invalid"),
            ("APP_DATABASE_URL", "postgres://app@localhost/db"),
            ("TRUSTED_PROXY_HOPS", "private-marker"),
        ],
        "TRUSTED_PROXY_HOPS must be between 0 and 99",
    );
    refusal(
        &working,
        &[],
        &[
            ("PORT", "3000"),
            ("DATABASE_URL", "postgres://owner@localhost/db"),
            ("APP_DATABASE_URL", "postgres://app@localhost/db"),
            ("AGENT_MODEL_PROVIDER", "openai"),
            (
                "AGENT_MODEL_URL",
                "https://example.invalid/v1?key=private-marker",
            ),
        ],
        "AGENT_MODEL_URL: credentials, queries and fragments do not belong in endpoint URLs",
    );
    fs::write(working.join(".env"), "KEY=private-marker local").unwrap();
    refusal(&working, &["private-marker"], &[], ".env has a line");
    fs::remove_dir_all(parent).unwrap();
}

/// `migrate` reads the owner's login alone: no port, sign-in or mail, and a
/// refused URL or extra argument is never repeated.
#[test]
fn migrate_needs_only_the_owners_login() {
    let working = std::env::temp_dir().join(telmoni_log::new_request_id());
    fs::create_dir_all(&working).unwrap();
    refusal(&working, &["migrate"], &[], "DATABASE_URL is not set");
    refusal(
        &working,
        &["migrate"],
        &[
            ("DATABASE_URL", "https://example.invalid/private-marker"),
            ("APP_DATABASE_URL", "postgres://app@localhost/db"),
            ("OIDC_CLIENT_ID", "incomplete"),
        ],
        "DATABASE_URL must be a Postgres URL",
    );
    refusal(
        &working,
        &["migrate", "private-marker"],
        &[("DATABASE_URL", "postgres://owner@localhost/db")],
        "takes no arguments but `migrate`",
    );
    fs::remove_dir_all(working).unwrap();
}
