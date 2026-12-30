use std::{fs, path::Path, process::Command};

use telmoni_server::BUNDLED_DOCS;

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
            ("APP_DATABASE_URL", "postgres://app@localhost/db"),
            ("DISABLE_WEBSITE", "private-marker"),
        ],
        "DISABLE_WEBSITE must be true or false",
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
    let custom = [
        ("PORT", "3000"),
        ("APP_DATABASE_URL", "postgres://app@localhost/db"),
        ("AGENT_DOCS_FILE", "private-marker.txt"),
    ];
    refusal(&working, &[], &custom, "could not read AGENT_DOCS_FILE");
    fs::write(working.join("private-marker.txt"), "invalid private-marker").unwrap();
    refusal(&working, &[], &custom, "invalid AGENT_DOCS_FILE");
    fs::write(working.join(".env"), "KEY=private-marker local").unwrap();
    refusal(&working, &["private-marker"], &[], ".env has a line");
    fs::remove_dir_all(parent).unwrap();
}

/// Exercise the self-hosted parts with a configured model and no provider calls.
#[tokio::test]
async fn assistant_uses_bundled_guides_unless_a_file_replaces_them() {
    use telmoni_log::test_support::{passed, rerun};
    use telmoni_server::{Parts, Settings, setting};

    const EXPECTED: &str = "TELMONI_TEST_EXPECTED_GUIDE";
    if let Ok(guide) = std::env::var(EXPECTED) {
        let settings = Settings::from_env("http://127.0.0.1:3000".into()).unwrap();
        let config = telmoni_agent::Config::from_settings(setting).unwrap();
        assert!(config.is_some());
        let pages = Parts::from_env(&settings).await.unwrap().pages;
        pages.check_assistant(config.is_some()).unwrap();
        assert_eq!(pages.source("/docs"), Some(guide.as_str()));
        assert_eq!(
            pages.source("/docs/mcp").is_some(),
            guide == "https://telmoni.com/docs"
        );
        return;
    }

    let mut child = rerun("assistant_uses_bundled_guides_unless_a_file_replaces_them");
    child.env_clear().envs([
        ("APP_DATABASE_URL", "postgres://app@localhost/db"),
        ("AGENT_MODEL_PROVIDER", "openai"),
        ("AGENT_MODEL_URL", "http://127.0.0.1:11434/v1"),
        ("AGENT_MODEL", "chat"),
        ("EMBEDDINGS_URL", "http://127.0.0.1:11434/v1"),
        ("EMBEDDINGS_MODEL", "embeddings"),
        (EXPECTED, "https://telmoni.com/docs"),
    ]);
    passed(&mut child);
    passed(child.env("AGENT_DOCS_FILE", "  "));

    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join(telmoni_log::new_request_id());
    fs::write(
        &file,
        "# Local\nSource: https://guides.example/docs\n\nCustom guide.",
    )
    .unwrap();
    passed(
        child
            .env("AGENT_DOCS_FILE", &file)
            .env(EXPECTED, "https://guides.example/docs"),
    );
    #[cfg(debug_assertions)]
    {
        let mut pages = telmoni_server::Pages::from_file(&file)
            .unwrap()
            .with_website(telmoni_server::Website {
                home: "https://site.example".into(),
                docs: "https://site.example/docs".into(),
                mcp_guide: "https://site.example/docs/mcp".into(),
            });
        pages.preview(&topcoat::context::BaseUrl::new("http://localhost:3000").unwrap());
        assert_eq!(pages.source("/docs"), Some("https://guides.example/docs"));
    }
    fs::remove_file(file).unwrap();
}

/// The home page and guides are served unless `DISABLE_WEBSITE` is true.
#[tokio::test]
async fn the_website_is_served_unless_it_is_disabled() {
    use telmoni_log::test_support::{passed, rerun};
    use telmoni_server::{Parts, Settings};

    const EXPECTED: &str = "TELMONI_TEST_EXPECTED_WEBSITE";
    if let Ok(expected) = std::env::var(EXPECTED) {
        let settings = Settings::from_env("http://127.0.0.1:3000".into()).unwrap();
        let pages = Parts::from_env(&settings).await.unwrap().pages;
        assert_eq!(pages.site_at_root().to_string(), expected);
        return;
    }

    let mut child = rerun("the_website_is_served_unless_it_is_disabled");
    child.env_clear().envs([
        ("APP_DATABASE_URL", "postgres://app@localhost/db"),
        (EXPECTED, "true"),
    ]);
    passed(&mut child);
    for (disabled, served) in [(" ", "true"), ("false", "true"), ("true", "false")] {
        passed(child.env("DISABLE_WEBSITE", disabled).env(EXPECTED, served));
    }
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

#[test]
fn the_assistant_export_loads_as_a_local_file() {
    let file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("docs-{}.txt", telmoni_log::new_request_id()));
    std::fs::write(&file, BUNDLED_DOCS).unwrap();
    let loaded = telmoni_server::Pages::from_file(&file);
    std::fs::remove_file(file).unwrap();
    let pages = loaded.unwrap();
    assert_eq!(pages.source("/docs"), Some("https://telmoni.com/docs"));
    assert_eq!(
        pages.source("/docs/mcp"),
        Some("https://telmoni.com/docs/mcp")
    );
    assert!(BUNDLED_DOCS.contains("# Workspaces\nSource: https://telmoni.com/docs/workspaces\n"));
    assert!(BUNDLED_DOCS.contains("## Your default workspace"));
    assert!(BUNDLED_DOCS.contains("it goes with your account."));
    assert!(BUNDLED_DOCS.contains("Anyone but the owner can leave."));
    assert!(BUNDLED_DOCS.contains("Export CSV downloads every event of the workspace"));
    assert!(
        BUNDLED_DOCS
            .contains("With the website enabled, a local server also serves its bundled guides without internet access.")
    );
    assert!(BUNDLED_DOCS.contains("A server with no chat provider set up takes no new questions."));
    assert!(BUNDLED_DOCS.contains("The server bundles a copy of the Telmoni guides."));
    assert!(BUNDLED_DOCS.contains("AGENT_DOCS_FILE | Optional path to a local file"));
    assert!(!BUNDLED_DOCS.contains("Required when AGENT_MODEL_PROVIDER is set."));
    assert!(!BUNDLED_DOCS.contains("<h2>"));
    // The assistant of a server somebody runs knows no guide to the hosted one.
    assert_eq!(pages.source("/docs/cloud"), None);
    assert!(!BUNDLED_DOCS.contains("Telmoni Cloud"));
}

#[test]
fn the_guides_state_this_builds_defaults_and_limits() {
    use telmoni_agent::{
        DEFAULT_MAX_TOKENS, DEFAULT_QUESTIONS_PER_HOUR, DIMENSIONS, FORM_DAYS, HISTORY_DAYS,
        MAX_TOKENS, QUESTION_MAX_CHARS, SLOTS, TURN_TIMEOUT,
    };
    use telmoni_auth::service::{DELETION_CODE_MINUTES, DELETION_WORD, DEVICE_CLAIM_WINDOW};
    let full = BUNDLED_DOCS;
    for said in [
        format!("it mails a 6-digit code that works for {DELETION_CODE_MINUTES} minutes"),
        "The page shows up to 500 events, newest first.".to_owned(),
        "PUBLIC_URL | Set this to the HTTPS address people visit".to_owned(),
        "POST /v1/auth/device-codes".to_owned(),
        format!("AGENT_QUESTIONS_PER_HOUR to {DEFAULT_QUESTIONS_PER_HOUR}, at most 1000"),
        format!("AGENT_MAX_TOKENS defaults to {DEFAULT_MAX_TOKENS}, at most {MAX_TOKENS}"),
        format!("History expires after {HISTORY_DAYS} days without a new question."),
        format!("A form that was never answered can be sent for {FORM_DAYS} days"),
        format!("{SLOTS} in all on a server"),
        format!("A question holds at most {QUESTION_MAX_CHARS} characters"),
        format!(
            "a response can run for at most {} minutes",
            TURN_TIMEOUT.as_secs() / 60
        ),
        format!("explicitly for {DIMENSIONS} values"),
        format!("an embedding endpoint returning {DIMENSIONS} values"),
        format!("Approving it leaves at most {DEVICE_CLAIM_WINDOW} for the client"),
        format!("In Privacy, type {DELETION_WORD} followed by each workspace's name"),
        format!("1 to 1000; {} if unset.", telmoni_server::APP_CONNECTIONS),
    ] {
        assert!(full.contains(&said), "{said}");
    }
}
