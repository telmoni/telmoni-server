//! The built CLI, `TELMONI_CLI_BIN`, run as a person runs it against an app
//! served on loopback: what it may count on from every deployment.
use std::{
    path::PathBuf,
    process::{Output, Stdio},
    time::Duration,
};

use telmoni_types::{PersonId, RequestId, WorkspaceId};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    net::TcpListener,
    process::Command,
};
use topcoat::router::StatusCode;

use crate::{App, element_text};

/// The program, and a home of its own that goes when it does.
pub struct Cli {
    binary: PathBuf,
    home: PathBuf,
}

impl Drop for Cli {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

impl Cli {
    /// The program `TELMONI_CLI_BIN` names, signed in to nothing.
    #[must_use]
    pub fn from_env() -> Self {
        let binary =
            PathBuf::from(std::env::var_os("TELMONI_CLI_BIN").expect("set TELMONI_CLI_BIN"));
        assert!(binary.is_absolute(), "TELMONI_CLI_BIN must be absolute");
        let home = std::env::temp_dir().join(format!("telmoni-cli-{}", RequestId::generate()));
        let mut directory = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut directory, 0o700);
        directory.create(&home).unwrap();
        Self { binary, home }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.binary);
        command
            .args(args)
            .env_clear()
            .env("HOME", &self.home)
            .env("TELMONI_CONFIG_DIR", self.home.join("config"))
            .current_dir(&self.home)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    async fn output(&self, args: &[&str], code: i32) -> Output {
        let output = self.command(args).output().await.unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(code), "{args:?}: {error}");
        output
    }

    /// Its stdout, after it exits with `code`.
    pub async fn run(&self, args: &[&str], code: i32) -> String {
        String::from_utf8(self.output(args, code).await.stdout).unwrap()
    }

    /// Why it failed: its stderr, with nothing on stdout for a script to take.
    pub async fn refused(&self, args: &[&str]) -> String {
        let output = self.output(args, 1).await;
        assert!(output.stdout.is_empty(), "{args:?}");
        String::from_utf8(output.stderr).unwrap()
    }

    /// `workspace list` holds `line`.
    pub async fn lists(&self, line: &str) {
        let list = self.run(&["workspace", "list"], 0).await;
        assert!(list.lines().any(|found| found == line), "{line}: {list}");
    }

    /// Signs in to `app` through `cookie`'s browser, on this same computer: the
    /// page the CLI names sends the browser to the CLI's own port.
    pub async fn sign_in(&self, app: &App, cookie: &str) {
        // A desktop, for the CLI to expect a browser on, and no program to
        // open one with: the address is on stderr either way.
        let mut login = self
            .command(&["login", &app.base])
            .env("DISPLAY", ":test")
            .env("PATH", &self.home)
            .spawn()
            .unwrap();
        let mut stderr = BufReader::new(login.stderr.take().unwrap()).lines();
        let prefix = format!(" go to {}", app.base);
        let page = loop {
            let line = stderr
                .next_line()
                .await
                .unwrap()
                .expect("the CLI sign-in address");
            if let Some((_, page)) = line.split_once(&prefix) {
                break page.to_owned();
            }
        };
        let shown = app.get(&page, Some(cookie)).await;
        assert_eq!(shown.status, StatusCode::OK);
        assert!(element_text(&shown.body, "data-client").starts_with("Telmoni CLI "));
        let approved = app.post(&page, Some(cookie), "intent=approve").await;
        assert_eq!(approved.status, StatusCode::SEE_OTHER);
        let to = approved.location().unwrap();
        let (address, target) = to
            .strip_prefix("http://")
            .and_then(|rest| rest.split_once('/'))
            .expect("the CLI's own address");
        let mut browser = tokio::net::TcpStream::connect(address).await.unwrap();
        browser
            .write_all(format!("GET /{target} HTTP/1.1\r\nHost: {address}\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut answer = String::new();
        browser.read_to_string(&mut answer).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        assert!(login.wait_with_output().await.unwrap().status.success());
    }

    /// Signs in to `app` by its device flow: the device page approves the code
    /// the CLI shows, from `cookie`'s browser.
    pub async fn sign_in_by_code(&self, app: &App, cookie: &str) {
        let mut login = self
            .command(&["login", "--device", &app.base])
            .spawn()
            .unwrap();
        let mut stderr = BufReader::new(login.stderr.take().unwrap()).lines();
        let prefix = format!("To sign in, open {}/device and enter the code ", app.base);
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
        let answer = |intent: &str| format!("intent={intent}&code={code}");
        let review = app.post("/device", Some(cookie), &answer("look")).await;
        assert_eq!(review.status, StatusCode::OK);
        assert!(element_text(&review.body, "data-user-code") == code);
        let approved = app.post("/device", Some(cookie), &answer("approve")).await;
        assert_eq!(approved.status, StatusCode::OK);
        assert!(approved.body.contains("Approved: the device signs in as"));
        assert!(login.wait_with_output().await.unwrap().status.success());
    }
}

/// `exercise`, with `app` answering on `listener` until it is done.
pub async fn on_loopback(app: &App, listener: TcpListener, exercise: impl Future<Output = ()>) {
    let server = topcoat::router::internal_serve(
        listener,
        app.router.clone().into(),
        std::future::pending(),
    );
    tokio::select! {
        _ = server => panic!("the loopback server stopped during the CLI flow"),
        result = tokio::time::timeout(Duration::from_secs(45), exercise) => {
            result.expect("the CLI flow timed out");
        }
    }
}

/// Every command, across processes, as `person`, lab-member, in `cookie`'s
/// browser: a member of `lab`, called Lab, whose account may found others.
pub async fn every_command(app: &App, lab: WorkspaceId, person: PersonId, cookie: &str) {
    let cli = Cli::from_env();
    cli.sign_in_by_code(app, cookie).await;
    // Again, the other way: it replaces the first session.
    cli.sign_in(app, cookie).await;
    let who = cli.run(&["whoami"], 0).await;
    assert!(
        who.lines()
            .any(|line| line == "Signed in as lab-member (lab-member@example.com)")
    );

    let id = lab.to_string();
    cli.lists(&format!("  {id}  Lab")).await;
    cli.run(&["workspace", "select", &id], 0).await;
    cli.lists(&format!("* {id}  Lab")).await;
    let shown = cli.run(&["workspace", "show"], 0).await;
    assert_eq!(shown, format!("{id}  Lab\n"));

    let made = cli.run(&["workspace", "new", "Side project"], 0).await;
    let side = made.split("  ").next().unwrap().to_owned();
    assert_eq!(made, format!("{side}  Side project\n"));
    cli.lists(&format!("* {side}  Side project")).await;

    let secret = cli.run(&["api-key", "create"], 0).await;
    let keys = cli.run(&["api-key", "list"], 0).await;
    assert_eq!(keys.lines().count(), 1);
    let opened = app
        .send(
            "GET",
            &format!("/v1/workspaces/{side}"),
            &[("authorization", &format!("Bearer {}", secret.trim_end()))],
            None,
        )
        .await;
    assert_eq!(opened.status, StatusCode::OK);
    let unknown = RequestId::generate().to_string();
    cli.run(&["api-key", "revoke", &unknown], 1).await;
    cli.run(&["api-key", "revoke", keys.trim_end()], 0).await;
    assert!(cli.run(&["api-key", "list"], 0).await.is_empty());

    // The selected workspace, a member asking for a key, an unconfirmed
    // deletion and somebody else's workspace are all refused.
    cli.run(&["workspace", "delete", "Side project", "--force"], 1)
        .await;
    cli.run(&["workspace", "select", "Lab"], 0).await;
    cli.refused(&["api-key", "create"]).await;
    cli.run(&["workspace", "delete", "Side project"], 1).await;
    cli.lists(&format!("  {side}  Side project")).await;
    cli.run(&["workspace", "delete", &side, "--force"], 0).await;
    assert!(!cli.run(&["workspace", "list"], 0).await.contains(&side));
    let own = app.auth.create_workspace(person, "Spare").await;
    cli.run(&["workspace", "select", &own.unwrap().id.to_string()], 0)
        .await;
    cli.run(&["workspace", "delete", "Lab", "--force"], 1).await;
    cli.lists(&format!("  {id}  Lab")).await;

    assert_eq!(cli.run(&["logout"], 0).await, "Signed out\n");
    assert!(cli.run(&["whoami"], 4).await.is_empty());
    let still_signed_in: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sessions WHERE person_id = $1 AND kind = 'cli')",
    )
    .bind(person.0)
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert!(!still_signed_in, "logout must also end the server session");
}
