//! The site's pages and files, as a browser, a crawler and a static host
//! get them. The assets are the bundle `topcoat asset bundle` writes beside
//! the executable, for this profile: run it before these tests.

use std::path::{Path, PathBuf};

use telmoni_docs::{Settings, export, router};
use topcoat::{
    asset::AssetBundle,
    router::{Body, Router, StatusCode, request::Request, to_bytes},
};

const SITE: &str = "https://site.test";
// Keep the published URLs independent of the table of contents so a removed
// or renamed guide fails the tests even if all generated links change with it.
const GUIDES: &[&str] = &[
    "/docs",
    "/docs/quickstart",
    "/docs/add-agents",
    "/docs/permissions",
    "/docs/screen",
    "/docs/hand-offs",
    "/docs/notes",
    "/docs/changes",
    "/docs/reviewers",
    "/docs/threads",
    "/docs/reference",
    "/docs/local-data",
    "/docs/cloud",
    "/docs/server",
    "/docs/sign-in",
    "/docs/workspaces",
    "/docs/members",
    "/docs/audit-log",
    "/docs/account",
    "/docs/assistant",
    "/docs/connect",
    "/docs/mcp",
    "/docs/self-hosting",
];
/// The start of the theme switch, a group of its own inside its row.
const THEME_SWITCH: &str = r#"<div role="group" aria-label="Theme""#;
const CONSOLE: &str = "https://console.test";

/// Use the exact binary Cargo built, including custom profiles and targets.
fn assets() -> AssetBundle {
    let dir = Path::new(env!("CARGO_BIN_EXE_telmoni-docs"))
        .parent()
        .expect("Cargo supplies the binary's full path")
        .join("assets");
    AssetBundle::load_dir(&dir).unwrap_or_else(|e| {
        panic!(
            "no asset bundle at {} ({e}): run `cargo xtask docs check`",
            dir.display()
        )
    })
}

fn site() -> Router {
    router(assets(), Settings::new(SITE, CONSOLE).unwrap())
}

struct Reply {
    status: StatusCode,
    content_type: String,
    body: String,
}

async fn get(site: &Router, path: &str) -> Reply {
    let request = Request::<()>::builder()
        .uri(path)
        .body(Body::empty())
        .unwrap();
    let response = site.handle(request).await;
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .map(|value| value.to_str().unwrap().to_owned())
        .unwrap_or_default();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    Reply {
        status,
        content_type,
        body: String::from_utf8_lossy(&body).into_owned(),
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

fn assert_site_header(header: &str) {
    assert!(header.contains(r#"data-sign-in-status="https://console.test/auth/status""#));
    // No line under it: the page fades out there (site-shell.css).
    let bar = header.split_once('>').unwrap().0;
    assert!(bar.contains("site-header row-fade sticky ") && bar.contains("h-(--public-header)"));
    assert!(!bar.contains("border"), "{bar}");
    // Open, the phone menu fills the screen below the header and its button closes it.
    let menu = between(header, r#"<details class="site-menu "#, "</details>");
    let (button, screen) = menu.split_once("</summary>").unwrap();
    assert!(menu.starts_with("group/menu lg:hidden") && button.contains(r#"aria-label="Menu""#));
    for icon in [
        "size-icon group-open/menu:hidden",
        "hidden size-icon group-open/menu:block",
    ] {
        assert_eq!(button.matches(&format!(r#"class="{icon}""#)).count(), 1);
    }
    assert!(start_tag(screen, "top-full").contains("h-[calc(100dvh-100%)]"));
    let rows = start_tag(screen, r#"aria-label="Primary""#);
    assert!(rows.contains("text-lg font-medium"), "{rows}");
    let links = start_tag(header, r#"aria-label="Primary""#);
    assert!(
        links.contains("hidden") && links.contains("lg:flex"),
        "{links}"
    );
    assert!(!header.contains(r#"popovertarget="docs-site-menu""#));
    let brand = between(header, r#"aria-label="Telmoni""#, "</a>");
    // The mark and the word are each 24px tall.
    assert!(brand.contains("0 -820 1070.1 827.35"), "the mark");
    assert!(brand.contains("0 -1000 4614.38 1010.5"), "the word");
    assert!(start_tag(header, r#"aria-label="Telmoni""#).contains("gap-3"));
    assert_eq!(header.matches(r#"aria-label="Primary""#).count(), 2);
    let navs = header.split(r#"aria-label="Primary""#).skip(1);
    for (nav, in_menu) in navs.zip([false, true]) {
        let nav = nav.split("</nav>").next().unwrap();
        let look = if in_menu {
            "gap-gutter text-lg font-medium"
        } else {
            "gap-6"
        };
        assert!(nav.split_once('>').unwrap().0.contains(look));
        let (docs, rest) = nav.split_once(">Docs</a>").unwrap();
        assert!(docs.contains(r#"href="/docs""#));
        let link = start_tag(nav, r#"href="/docs""#);
        assert_eq!(link.contains("text-base font-medium"), !in_menu, "{link}");
        assert!(!rest.contains(">Plans</a>"));
        let row = start_tag(rest, if in_menu { "flex-col" } else { "lg:ml-auto" });
        assert!(
            row.contains("gap-gutter") && !row.contains("gap-1"),
            "{row}"
        );
        if in_menu {
            // The buttons stack, each stretched to the menu's width.
            assert!(row.contains("w-full") && !row.contains("items-"), "{row}");
            // GitHub is a row in words, above the buttons.
            let (github, actions) = rest.split_once(">GitHub</a>").unwrap();
            assert!(github.contains(r#"href="https://github.com/telmoni/telmoni""#));
            assert!(!github.contains(row) && !rest.contains("<svg"));
            assert_account_actions(actions);
        } else {
            assert_site_actions(rest);
        }
    }
}

fn assert_site_actions(rest: &str) {
    let repository = start_tag(rest, r#"aria-label="GitHub""#);
    assert!(repository.contains(r#"href="https://github.com/telmoni/telmoni""#));
    assert!(repository.contains("github-link") && repository.contains("size-control"));
    assert!(repository.contains("text-muted-foreground") && !repository.contains("hover:"));
    assert!(between(rest, "<svg", ">").contains("size-5"));
    assert!(!rest.contains("GitHub</a>"));
    assert_account_actions(rest);
}

fn assert_account_actions(actions: &str) {
    for (label, path, signed_in) in [
        ("Sign in", "/auth/sign-in", false),
        ("Sign up", "/auth/sign-up", false),
        ("Console", "/", true),
        ("Sign out", "/auth/logout", true),
    ] {
        let href = format!(r#"href="{CONSOLE}{path}""#);
        let link = start_tag(actions, &href);
        assert!(between(actions, &href, "</a>").ends_with(label));
        assert!(link.contains(&format!(r#"data-signed-in="{signed_in}""#)));
        assert_eq!(link.contains("hidden"), signed_in);
        assert!(link.contains("h-control"));
    }
}

/// The home page: what Telmoni does, how to start, and the way to the docs
/// and the console.
#[tokio::test]
async fn the_home_page_shows_telmoni_and_the_ways_on() {
    let site = site();
    let splash = get(&site, "/").await;
    assert_eq!(splash.status, StatusCode::OK);
    let header = between(&splash.body, "<header", "</header>");
    assert_site_header(header);
    assert!(!start_tag(&splash.body, "<footer").contains("border"));
    let hero = between(&splash.body, "<main", "</main>");
    assert_eq!(splash.body.matches("<h1").count(), 1);
    assert!(hero.contains("In development"));
    assert!(!hero.contains("~/"));
    let intro = hero.split_once("<figure").unwrap().0;
    let caption = between(hero, "<figcaption", "</figcaption>");
    let lead = "Plan with Claude Code, build with Codex and review with Antigravity in one terminal. Each agent gets the context it missed.";
    assert!(intro.contains(lead));
    assert!(
        caption.contains("You choose who works next") && caption.contains("Preview the hand-off")
    );
    let head = between(&splash.body, "<head>", "</head>");
    for tag in [r#"name="description""#, r#"property="og:description""#] {
        let description = between(start_tag(head, tag), "content=\"", "\"");
        assert_eq!(description, lead);
    }
    let heading = between(hero, "<h1", "</h1>");
    assert_eq!(between(heading, ">", "<"), "Your coding agents. ");
    assert_eq!(element_text(heading, "<span"), "One thread.");
    assert!(!intro.contains("/auth/sign-up"));
    let example = between(hero, "<fieldset", "</fieldset>");
    let panel = example.split_once('>').unwrap().0;
    assert!(panel.contains("bg-card") && panel.contains("dark:bg-background"));
    assert!(example.contains("bg-secondary") && example.contains("dark:bg-card"));
    assert!(example.contains("Example · CSV export"));
    for step in ["plan", "build", "review"] {
        let control = start_tag(example, &format!(r#"id="show-{step}""#));
        assert!(control.contains(r#"type="radio""#));
        assert!(control.contains(&format!(r#"aria-controls="{step}-example""#)));
        assert_eq!(control.contains(" checked"), step == "plan");
        assert!(example.contains(&format!(r#"id="{step}-example""#)));
    }
    let plan = between(example, r#"id="plan-example""#, r#"id="build-example""#);
    assert!(plan.contains("telmoni chat --agent claude-acp"));
    assert!(plan.contains("Claude Code") && plan.contains("Call the first column account_id."));
    let build = between(example, r#"id="build-example""#, r#"id="review-example""#);
    assert!(build.contains("/codex Implement the agreed plan."));
    assert!(build.contains("Codex") && build.contains("account_id,name,email"));
    assert!(build.contains("/changes"));
    let review = example.split_once(r#"id="review-example""#).unwrap().1;
    assert!(review.contains("/antigravity Review the diff") && review.contains("Antigravity"));
    assert!(review.contains("Quote fields") && review.contains("/codex Fix that"));
    for obsolete in [
        "The groundwork for",
        "Example · Acme",
        "memory",
        "evaluation",
        "install.sh",
        "/docs/cli",
        "/docs/relay",
        "opencode",
        "gemini",
    ] {
        assert!(
            !hero.to_lowercase().contains(&obsolete.to_lowercase()),
            "{obsolete}"
        );
    }
    let steps = between(hero, r#"aria-labelledby="getting-started""#, "</section>");
    assert_eq!(steps.matches("<li").count(), 3);
    for (slug, label) in [
        ("quickstart", "Start your first thread"),
        ("hand-offs", "Hand work to another agent"),
        ("changes", "Inspect a turn and undo it"),
    ] {
        let link = start_tag(steps, &format!(">{label}</a>"));
        assert!(link.contains(&format!(r#"href="/docs/{slug}""#)));
        assert!(link.contains("min-h-control"));
    }
    let questions = between(hero, r#"aria-labelledby="questions""#, "</section>");
    assert_eq!(questions.matches("<details").count(), 4);
    assert_eq!(questions.matches("<summary").count(), 4);
    assert!(!questions.contains("separate permission"));
    for answer in [
        "Each agent handles its own sign-in",
        "Agent Client Protocol (ACP)",
        "send messages and code to their own providers",
        "Thread sync and sharing are planned",
    ] {
        assert!(questions.contains(answer), "{answer}");
    }
    let start = between(hero, r#"aria-labelledby="start""#, "</section>");
    for (label, path, signed_in) in [
        ("Create an account", "/auth/sign-up", false),
        ("Console", "/", true),
    ] {
        let link = start_tag(start, &format!(">{label}</a>"));
        assert!(link.contains(&format!(r#"href="{CONSOLE}{path}""#)));
        assert!(link.contains(&format!(r#"data-signed-in="{signed_in}""#)));
        assert_eq!(link.contains("hidden"), signed_in);
    }
    for (section, label, path) in [
        (intro, "Start a local chat", "/docs/quickstart"),
        (start, "What the server does", "/docs/server"),
        (start, "Self-host Telmoni", "/docs/self-hosting"),
    ] {
        let link = start_tag(section, &format!(">{label}</a>"));
        assert!(link.contains(&format!(r#"href="{path}""#)));
        assert!(
            link.contains("min-h-control") && link.contains(" underline ") && !link.contains("bg-")
        );
    }
    assert_site_footer(&splash.body);
}

fn assert_site_footer(body: &str) {
    assert_eq!(body.matches("<footer").count(), 1);
    let footer = between(body, "<footer", "</footer>");
    assert!(footer.contains("© ") && footer.contains(" Telmoni</p>"));
    assert!(start_tag(footer, r#"aria-label="Telmoni""#).contains(r#"href="/""#));
    let navigation = between(footer, r#"aria-label="Footer""#, "</nav>");
    let (docs, rest) = navigation.split_once(">Docs</a>").unwrap();
    assert!(docs.contains(r#"href="/docs""#));
    let (github, rest) = rest.split_once(">GitHub</a>").unwrap();
    assert!(github.contains(r#"href="https://github.com/telmoni/telmoni""#));
    assert!(
        !rest.contains("<a "),
        "only the publisher adds more: {rest}"
    );
    for field in ["theme", "corners"] {
        assert!(footer.contains(&format!(r#"data-preference="{field}""#)));
    }
}

/// The publisher's own pages follow the site's links in every footer, in the
/// order given.
#[tokio::test]
async fn the_footer_takes_the_publishers_own_links() {
    let settings = Settings::new(SITE, CONSOLE)
        .and_then(|settings| {
            settings.with_footer_links(
                "Terms=https://console.test/terms?v=2, Status page = https://status.test ,",
            )
        })
        .unwrap();
    let site = router(assets(), settings);
    for path in ["/", "/docs/members"] {
        let page = get(&site, path).await.body;
        let footer = between(&page, "<footer", "</footer>");
        let navigation = between(footer, r#"aria-label="Footer""#, "</nav>");
        let own = navigation.split_once(">GitHub</a>").unwrap().1;
        assert_eq!(own.matches("<a ").count(), 2, "{path}: {own}");
        let (terms, status) = own.split_once(">Terms</a>").unwrap();
        assert!(terms.contains(r#"href="https://console.test/terms?v=2""#));
        assert!(
            start_tag(status, ">Status page</a>").contains(r#"href="https://status.test""#),
            "{path}: {own}"
        );
    }
}

/// A footer link is a title and a full address; a refusal never repeats it.
#[test]
fn a_footer_link_needs_a_title_and_a_full_address() {
    let with = |links: &str| {
        Settings::new(SITE, CONSOLE)
            .unwrap()
            .with_footer_links(links)
    };
    for none in ["", " ", ","] {
        assert!(with(none).is_ok(), "{none:?}");
    }
    for bad in [
        "marker",
        "=https://example.com/marker",
        "marker=",
        "marker=/terms",
        "marker=example.com/terms",
        "marker=ftp://example.com",
        "marker=javascript:alert(1)",
        "Terms=https://example.com/terms,marker",
    ] {
        let error = with(bad).err().unwrap_or_else(|| panic!("{bad} accepted"));
        assert!(
            error.starts_with("FOOTER_LINKS") && !error.contains("marker"),
            "{error}"
        );
    }
}

/// Without JavaScript a phone still reaches sign-in and sign-up from the menu.
#[tokio::test]
async fn a_phone_without_javascript_can_still_get_around() {
    let splash = get(&site(), "/").await.body;
    let menu = between(&splash, r#"<summary aria-label="Menu""#, "</details>");
    assert!(
        menu.contains(r#"href="https://console.test/auth/sign-in""#),
        "sign-in in it"
    );
    assert!(
        menu.contains(r#"href="https://console.test/auth/sign-up""#),
        "sign-up in it"
    );
}

/// The appearance switches need the site script. Copy page can open its file without it.
#[tokio::test]
async fn what_needs_the_script_is_hidden_without_it() {
    let site = site();
    let docs = get(&site, "/docs/members").await.body;
    let body = between(&docs, "<body>", "</body>");
    assert!(start_tag(body, r#"popovertarget="appearance-menu""#).contains(r#"hidden="""#));
    for field in ["theme", "corners"] {
        assert_eq!(
            body.matches(&format!(r#"data-preference="{field}""#))
                .count(),
            2
        );
        for tag in body.split(&format!(r#"data-preference="{field}""#)).skip(1) {
            let tag = tag.split('>').next().unwrap();
            assert!(tag.contains(r#"hidden="""#), "{field}: {tag}");
        }
    }
    assert!(!start_tag(body, r#"aria-label="Copy page""#).contains("hidden"));
    assert!(!start_tag(body, r#"popovertarget="docs-copy""#).contains("hidden"));
    // Search still lists the guides. Only its field waits for the script.
    assert!(!start_tag(body, r#"popovertarget="docs-search""#).contains("hidden"));
    let field = between(body, r#"id="docs-search""#, r#"id="docs-search-input""#);
    assert!(field.contains(r#"hidden="""#), "{field}");
    let head = between(&docs, "<head>", "</head>");
    assert_eq!(head.matches("<script").count(), 1, "docs.js alone");
    assert!(!docs.contains("data-topcoat"), "no runtime");
}

#[tokio::test]
async fn the_home_page_aligns_its_header_content_and_footer() {
    let page = get(&site(), "/").await;
    let header = between(&page.body, "<header", "</header>");
    let main = between(&page.body, "<main", "</main>");
    let footer = between(&page.body, "<footer", "</footer>");
    for frame in [
        between(header, "<div", ">"),
        start_tag(header, "scroll-fade"),
        start_tag(main, "splash-intro"),
        between(footer, "<div", ">"),
    ] {
        for class in ["max-w-[84rem]", "px-gutter", "md:px-10", "lg:px-16"] {
            assert!(frame.contains(class), "needs {class} in {frame}");
        }
    }
}

/// The files machines read: robots, the sitemap, the docs' index and full
/// text, and the icon.
#[tokio::test]
async fn the_files_machines_read_are_served() {
    let site = site();
    let robots = get(&site, "/robots.txt").await;
    assert_eq!(robots.status, StatusCode::OK);
    assert_eq!(
        robots.body,
        format!("User-agent: *\nAllow: /\n\nSitemap: {SITE}/sitemap.xml\n")
    );

    let sitemap = get(&site, "/sitemap.xml").await;
    assert_eq!(sitemap.status, StatusCode::OK);
    assert!(!sitemap.body.contains("/plans"));
    for path in ["/", "/docs", "/docs/members"] {
        assert!(
            sitemap.body.contains(&format!("<loc>{SITE}{path}</loc>")),
            "{path}"
        );
    }

    let llms = get(&site, "/llms.txt").await;
    assert_eq!(llms.status, StatusCode::OK);
    assert!(llms.body.starts_with("# Telmoni"));
    assert!(
        llms.body
            .contains(&format!("[Workspaces]({SITE}/docs/workspaces)"))
    );

    let full = get(&site, "/llms-full.txt").await;
    assert_eq!(full.status, StatusCode::OK);
    assert!(full.body.starts_with(&format!(
        "# Overview\nSource: {SITE}/docs\n\nTelmoni docs\n"
    )));
    assert!(
        full.body
            .contains(&format!("# Workspaces\nSource: {SITE}/docs/workspaces\n"))
    );
    assert!(full.body.contains("## Your default workspace"));
    assert!(full.body.contains("it goes with your account."));
    assert!(full.body.contains("Anyone but the owner can leave."));
    assert!(
        full.body
            .contains("Export CSV downloads every event of the workspace")
    );
    assert!(!full.body.contains("<h2>"));
    assert!(full.body.lines().all(|line| line == line.trim_end()));
    assert!(full.body.ends_with('\n') && !full.body.ends_with("\n\n"));
    // A document starts at its title and source, and nowhere else.
    assert_eq!(full.body.matches("\nSource: ").count(), GUIDES.len());
    for path in GUIDES {
        assert!(
            full.body.contains(&format!("\nSource: {SITE}{path}\n")),
            "{path}"
        );
    }
    for line in full.body.lines().filter(|line| line.starts_with("# ")) {
        assert!(
            full.body.contains(&format!("{line}\nSource: {SITE}/docs")),
            "{line}"
        );
    }

    let favicon = get(&site, "/favicon.ico").await;
    assert_eq!(favicon.status, StatusCode::OK);
    assert_eq!(favicon.content_type, "image/x-icon");

    let splash = get(&site, "/").await;
    let image = start_tag(&splash.body, r#"property="og:image""#);
    assert!(
        image.contains(&format!("content=\"{SITE}/_topcoat/assets/")),
        "{image}"
    );
    let alt = start_tag(&splash.body, r#"property="og:image:alt""#);
    assert!(alt.contains(r#"content="Telmoni""#), "{alt}");
}

/// The docs say what a server does on `main` and its defaults, for anyone:
/// no page names the installation it is served from.
#[tokio::test]
async fn the_docs_state_defaults_for_every_server() {
    let full = get(&site(), "/llms-full.txt").await.body;
    let lowercase = full.to_lowercase();
    for wording in [
        "this installation",
        "this deployment",
        "this site",
        "previously",
        "site_url",
        "console_url",
        "required when agent_model_provider is set",
        "your plan",
        "invoices",
        "prices",
    ] {
        assert!(!lowercase.contains(wording), "{wording}");
    }
    for default in [
        "by default there is no such cap.",
        "A server with no chat provider set up takes no new questions.",
        "If AGENT_MODEL_PROVIDER is unset or blank, the assistant starts no model clients or answer workers.",
        "A server can limit how many workspaces you own.",
        "Check the New workspace form for any conditions",
        "The server bundles a copy of the Telmoni guides.",
        "Leave AGENT_DOCS_FILE unset to use the guides included with your server version.",
        "To replace the guides with your own articles, set AGENT_DOCS_FILE to a readable UTF-8 file",
        "The public /docs pages and downloads still show the bundled guides.",
        "A missing or malformed custom file stops startup.",
        "The Docker image, the Helm chart and .env.example set DISABLE_WEBSITE=true, so / opens the console.",
        "Set it to false to serve the home page at / and the guides for your version at /docs, even offline.",
        "Sign in opens your provider directly.",
        "Sign up is beside it only when your provider has a sign-up screen and AUTH_DISABLE_SIGNUP isn't true.",
        "Otherwise, add people at your provider.",
        "Sign up appears only if the discovery document's prompt_values_supported lists create.",
        "Once you're signed in, Console takes the place of Sign in on the home page and opens your workspace.",
        "The server repository includes the public website and guides in crates/docs.",
        "set DISABLE_WEBSITE to false and run cargo xtask dev to serve the website and console together at http://127.0.0.1:3000",
        "cargo xtask docs dev",
        "explicitly for 768 values",
        "The server reads the file at startup.",
        "A server allows 30 questions per person in a rolling hour",
        "AGENT_QUESTIONS_PER_HOUR to 30, at most 1000",
        "History expires after 30 days without a new question.",
        "8 in all on a server",
        "A question holds at most 4000 characters",
        "a response can run for at most 3 minutes",
        "an embedding endpoint returning 768 values",
        "AGENT_MAX_TOKENS defaults to 2048, at most 4096",
        "Approving it leaves at most two minutes for the client to claim the session.",
        "1 to 1000; 10 if unset.",
        "In Privacy, type delete followed by each workspace's name",
        "Accepted notifications get HTTP 202 Accepted with no body.",
        "POST /v1/auth/device-codes",
        "AGENT_DOCS_FILE | Optional path to a local file that replaces the bundled guides.",
        "telmoni_server::request_log",
        "telmoni_console",
        "telmoni_api",
        "telmoni_mcp",
    ] {
        assert!(full.contains(default), "{default}");
    }
}

/// The terminal app is what people use and the server is optional, so its
/// guides come last in the index, the sidebar and the overview. Having the
/// server run for you comes between the two.
#[tokio::test]
async fn the_terminal_guides_come_before_the_servers() {
    let site = site();
    let index = get(&site, "/llms.txt").await.body;
    let place = |path: &&str| {
        index
            .find(&format!("]({SITE}{path})"))
            .unwrap_or_else(|| panic!("{path}"))
    };
    let (terminal, optional) = GUIDES.split_at(12);
    let (cloud, server) = optional.split_at(1);
    assert_eq!(terminal.last(), Some(&"/docs/local-data"));
    assert_eq!(cloud, ["/docs/cloud"]);
    assert_eq!(server.first(), Some(&"/docs/server"));
    let last_terminal = terminal.iter().map(place).max().unwrap();
    let first_server = server.iter().map(place).min().unwrap();
    assert!(last_terminal < place(&cloud[0]), "{index}");
    assert!(place(&cloud[0]) < first_server, "{index}");

    let page = get(&site, "/docs").await.body;
    let mut rest = between(&page, r#"aria-label="Docs""#, "</nav>");
    let sitemap = get(&site, "/sitemap.xml").await.body;
    let full = get(&site, "/llms-full.txt").await.body;
    let markdown = get(&site, "/docs/export/index.md").await.body;
    let (_, contents) = markdown.split_once("## Every page").unwrap();
    for (text, prefix, suffix, expected) in [
        (rest, r#"href=""#, "\"", GUIDES),
        (index.as_str(), "](https://site.test", ")", GUIDES),
        (full.as_str(), "\nSource: https://site.test", "\n", GUIDES),
        (sitemap.as_str(), "<loc>https://site.test", "</loc>", GUIDES),
        (contents, "](https://site.test", ")", &GUIDES[1..]),
    ] {
        let paths: Vec<_> = text
            .split(prefix)
            .skip(1)
            .map(|entry| entry.split_once(suffix).unwrap().0)
            .filter(|path| path.starts_with("/docs"))
            .collect();
        assert_eq!(paths, expected, "{prefix}");
    }
    for (heading, first) in [
        ("Get started", "/docs"),
        ("In a thread", "/docs/permissions"),
        ("Reference", "/docs/reference"),
        ("Telmoni Cloud", "/docs/cloud"),
        ("Telmoni Server", "/docs/server"),
    ] {
        let (_, group) = rest
            .split_once(&format!(">{heading}</p>"))
            .unwrap_or_else(|| panic!("{heading}"));
        let link = between(group, "<a ", ">");
        assert!(link.contains(&format!(r#"href="{first}""#)), "{heading}");
        rest = group;
    }
    assert!(!rest.contains("docs-group"), "the server's guides are last");
    for path in server {
        assert!(rest.contains(&format!(r#"href="{path}""#)), "{path}");
    }

    let overview = get(&site, "/docs/export/index.txt").await.body;
    let mut rest = overview.as_str();
    for step in [
        "you need no Telmoni account or server",
        "Start in your terminal",
        "Start your first thread",
        "Work in a thread",
        "The server is optional",
        "Everything above works without one",
        "Every page",
        "Get started",
        "In a thread",
        "Reference",
        "Telmoni Cloud",
        "Telmoni Server",
    ] {
        rest = rest.split_once(step).unwrap_or_else(|| panic!("{step}")).1;
    }
    // The console's first steps are in the server's own guide.
    assert!(!overview.contains("Manage → Members"));
}

/// Only the published site includes the hosted guide.
#[tokio::test]
async fn the_hosted_guide_is_published_and_left_out_of_the_bundled_text() {
    let site = site();
    let guide = get(&site, "/docs/export/cloud.md").await;
    assert_eq!(guide.status, StatusCode::OK);
    let mut rest = guide.body.as_str();
    for step in [
        "# Start on Telmoni Cloud",
        "the Telmoni server, run for you",
        &format!("[Sign up]({CONSOLE}/auth/sign-up)"),
        &format!("[sign in]({CONSOLE}/auth/sign-in)"),
        "Manage → Members",
        "```\ntelmoni login\ntelmoni whoami\ntelmoni workspace list\n```",
        "`telmoni login --device`",
        "`https://cloud.telmoni.com`",
        "| What | Telmoni Cloud | A server you run |",
        "Settings → Billing",
        "workspace owner’s daily allowance",
        "It resets at midnight UTC.",
        "Signing in does not upload your threads or file snapshots.",
        "Settings → Privacy",
    ] {
        rest = rest.split_once(step).unwrap_or_else(|| panic!("{step}")).1;
    }

    let index = get(&site, "/llms.txt").await.body;
    assert!(index.contains(&format!("- [Start on Telmoni Cloud]({SITE}/docs/cloud): ")));
    let sitemap = get(&site, "/sitemap.xml").await.body;
    assert!(sitemap.contains(&format!("<loc>{SITE}/docs/cloud</loc>")));
    let overview = get(&site, "/docs/export/index.md").await.body;
    assert!(overview.contains(&format!(
        "[Telmoni Cloud]({SITE}/docs/cloud) runs the server for you. To run a server yourself"
    )));
    let server = get(&site, "/docs/export/server.md").await.body;
    assert!(server.contains(&format!(
        "For [Telmoni Cloud]({SITE}/docs/cloud), leave the address out."
    )));

    let bundled = telmoni_docs::bundled_docs().await.unwrap();
    let bundled = std::str::from_utf8(&bundled).unwrap();
    for absent in ["Telmoni Cloud", "cloud.telmoni.com", "/docs/cloud"] {
        assert!(!bundled.contains(absent), "{absent}");
    }
    // Every other guide is there, each with the address it is published at.
    assert_eq!(bundled.matches("\nSource: ").count(), GUIDES.len() - 1);
    for path in GUIDES.iter().filter(|path| **path != "/docs/cloud") {
        let source = format!("\nSource: https://telmoni.com{path}\n");
        assert!(bundled.contains(&source), "{path}");
    }
    assert!(bundled.contains("Thread sync and sharing are planned. To run a server yourself"));
    assert!(bundled.contains("Replace the example hostname with yours.\n"));
}

/// One task runs through the thread guides: planned by one agent, built by
/// another, inspected, reviewed by a third and brought back to the first with
/// nothing pasted. The index lists those guides as the task meets them.
#[tokio::test]
async fn the_thread_guides_follow_one_task_to_its_review_and_back() {
    let site = site();
    let guide = get(&site, "/docs/export/hand-offs.txt").await.body;
    let full = get(&site, "/llms-full.txt").await.body;
    for text in [guide.as_str(), between(&full, "/docs/hand-offs\n", "\n# ")] {
        let mut rest = text;
        for step in [
            "/codex Implement",
            "Returning agents get what they missed",
            "/antigravity Review",
        ] {
            rest = rest.split_once(step).unwrap_or_else(|| panic!("{step}")).1;
        }
    }
    let mut rest = guide.as_str();
    for step in [
        "Plan a CSV export. Keep the usual output unchanged.\nUse account_id, name and email in that order.",
        "@codex Implement the agreed plan.",
        "@agy",
        "/changes\n@antigravity Review the diff against the plan.",
        "It receives the findings without you quoting them.",
        "@codex Address the review findings",
        "@claude Which findings still need work?",
        "You paste nothing in.",
        "/retry",
        "without your earlier manual edits",
        "holds it back on a retry or transfer until you use /include",
    ] {
        rest = rest.split_once(step).unwrap_or_else(|| panic!("{step}")).1;
    }
    let notes = get(&site, "/docs/export/notes.txt").await.body;
    assert!(notes.contains("/note decision: The columns are account_id, name and email"));
    assert!(notes.contains("/note all"));
    assert!(notes.contains("/note 2 answered"));
    assert!(notes.contains("/note 3 done (#5)"));
    assert!(notes.contains("blocks retrying an excluded message"));

    let index = get(&site, "/llms.txt").await.body;
    let mut rest = index.as_str();
    for path in [
        "/docs/permissions",
        "/docs/screen",
        "/docs/hand-offs",
        "/docs/notes",
        "/docs/changes",
        "/docs/reviewers",
        "/docs/threads",
    ] {
        let link = format!("]({SITE}{path})");
        rest = rest.split_once(&link).unwrap_or_else(|| panic!("{path}")).1;
    }
}

#[tokio::test]
async fn the_terminal_guides_distinguish_local_threads_from_the_server() {
    let site = site();
    let full = get(&site, "/llms-full.txt").await.body;
    for (slug, steps) in [
        (
            "quickstart",
            [
                "no Telmoni account or server",
                "telmoni agent scan",
                "telmoni agent add codex-acp",
                "telmoni agent install codex-acp",
                "telmoni agent list",
                "telmoni chat",
            ],
        ),
        (
            "add-agents",
            [
                "telmoni agent install claude-acp",
                "telmoni agent scan",
                "--command /usr/local/bin/my-agent -- acp",
                "telmoni agent list --json",
                "telmoni agent protocol codex-acp v2",
                "telmoni agent remove ID",
            ],
        ),
        (
            "permissions",
            [
                "first 40 lines",
                "Type the number of your answer",
                "git reset --hard",
                "typed in full",
                "/stop",
                "/keep",
            ],
        ),
        (
            "screen",
            [
                "telmoni chat --screen",
                "telmoni resume ID --screen",
                "Shift+Tab",
                "Ctrl-G",
                "Ctrl-O",
                "Ctrl-Y",
            ],
        ),
        (
            "hand-offs",
            [
                "telmoni chat --agent claude-acp",
                "/brief codex",
                "@codex Implement",
                "nothing is sent until you type yes",
                "@antigravity Review",
                "/retry",
            ],
        ),
        (
            "notes",
            [
                "/thread 4",
                "/note decision:",
                "/note 3 done",
                "/pin 4",
                "/exclude 4 @codex",
                "not a lock",
            ],
        ),
        (
            "reviewers",
            [
                "telmoni agent review-mode antigravity-acp MODE",
                "/reviewer @antigravity Review",
                "sends nothing",
                "declines its permission requests",
                "/reviewer off @antigravity",
                "--clear",
            ],
        ),
        (
            "changes",
            [
                "/changes src/main.rs",
                "/undo all",
                "/redo",
                "/usr/bin/git",
                "256 MiB",
                ".env*",
            ],
        ),
        (
            "threads",
            [
                "telmoni resume ID",
                "--agent",
                "telmoni search column order",
                "up to five",
                "telmoni forget ID",
                "~/.config/telmoni/chats/",
            ],
        ),
        (
            "reference",
            [
                "telmoni search WORDS",
                "telmoni agent protocol ID VERSION",
                "/thread all",
                "Ctrl-D",
                "2 for a mistyped command",
                "TELMONI_CONFIG_DIR",
            ],
        ),
        (
            "local-data",
            [
                "~/.config/telmoni",
                "config.json",
                "credentials.json",
                "can read any file you can",
                "ACP Registry",
                "does not upload your threads",
            ],
        ),
        (
            "server",
            [
                "telmoni login telmoni.example.com",
                "telmoni workspace list",
                "telmoni workspace select ID",
                "telmoni logout",
                "Signing in does not upload your threads",
                "remote approvals are planned",
            ],
        ),
    ] {
        let guide = get(&site, &format!("/docs/export/{slug}.txt")).await.body;
        let mut rest = guide.as_str();
        for step in steps {
            rest = rest
                .split_once(step)
                .unwrap_or_else(|| panic!("{slug}: {step}"))
                .1;
            assert!(full.contains(step), "{step}");
        }
    }
}

#[tokio::test]
async fn the_guides_walk_from_a_workspace_to_its_audit_log() {
    let site = site();
    let server = get(&site, "/docs/export/server.txt").await.body;
    let mut rest = server.as_str();
    for step in [
        "Sign in",
        "dashboard",
        "Manage → Members",
        "Manage → API keys",
        "If your server includes audit access, owners and admins",
        "Manage → Audit log",
        "downloaded guides offline",
    ] {
        rest = rest.split_once(step).unwrap_or_else(|| panic!("{step}")).1;
    }
    let mcp = get(&site, "/docs/export/mcp.txt").await.body;
    assert!(mcp.contains("get_workspace") && mcp.contains("It changes nothing."));
    let connect = get(&site, "/docs/export/connect.txt").await.body;
    for entry in [
        "POST /v1/auth/browser-sign-ins",
        "code_challenge",
        "1024 to 65535",
        "For HTTP 400 from POST /v1/auth/token, read the protocol error from error",
        "telmoni-cli/1.2.0 (linux; x86_64)",
        "Exchanging an approved code creates a device session",
        "error=access_denied",
        "POST /v1/auth/device-codes",
        "user_code",
        "verification_uri",
        "device_code",
        "POST /v1/auth/token",
        "authorization_pending",
        "slow_down",
        "Authorization: Bearer <access_token>",
        "GET /v1/workspaces",
        "POST /v1/workspaces",
        "DELETE /v1/workspaces/{workspace}",
        "GET /v1/auth/session",
        "DELETE /v1/auth/session",
        "GET /v1/workspaces/{workspace}",
        "DELETE /v1/workspaces/{workspace}/api-keys/{key}",
        "422 invalid when issuing an API key and 400 invalid_grant when polling",
        "Repeating the same ID returns 409 conflict",
    ] {
        assert!(connect.contains(entry), "{entry}");
    }
    let full = get(&site, "/llms-full.txt").await.body;
    for entry in [
        "the part of an app that comes before the product",
        "telmoni eval ",
        "install.sh",
        "Remote answers",
        "the relay",
        "/agents/waiting",
        "memories",
        "propose_memory",
        "Evaluations",
        "Judge",
    ] {
        assert!(!full.contains(entry), "{entry}");
    }
}

/// Every page `/llms.txt` lists is public, shows its own heading and links
/// its text and Markdown editions, which hold the article alone; an unknown
/// page is not found.
#[tokio::test]
async fn the_docs_are_public_and_an_unknown_page_is_not_found() {
    let site = site();
    let index = get(&site, "/llms.txt").await.body;
    let pages: Vec<(&str, &str)> = index
        .lines()
        .filter_map(|line| {
            let (title, rest) = line.strip_prefix("- [")?.split_once("](")?;
            let path = rest.split_once(')')?.0.strip_prefix(SITE)?;
            Some((title, path))
        })
        .collect();
    assert_eq!(pages.len(), GUIDES.len(), "{index}");
    for path in GUIDES {
        assert!(pages.iter().any(|(_, url)| url == path), "{path}");
    }
    for (title, path) in pages {
        let reply = get(&site, path).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        for target in reply.body.split(r#"href="/docs"#).skip(1) {
            let suffix = target.split_once('"').unwrap().0;
            if !suffix.starts_with("/export/") {
                let link = format!("/docs{suffix}");
                assert!(GUIDES.contains(&link.as_str()), "{path} links to {link}");
            }
        }
        let heading = if path == "/docs" {
            "Telmoni docs"
        } else {
            title
        };
        assert!(
            reply.body.contains(&format!(">{heading}</h1>")),
            "{path} shows {heading}"
        );
        let slug = download_stem(path);
        for (extension, first_line) in [("txt", heading.to_owned()), ("md", format!("# {heading}"))]
        {
            let edition = format!("/docs/export/{slug}.{extension}");
            assert!(
                reply.body.contains(&format!(r#"href="{edition}""#)),
                "{path} links to its {extension} edition"
            );
            let copied = get(&site, &edition).await;
            assert_eq!(copied.status, StatusCode::OK);
            assert!(copied.content_type.starts_with("text/plain"));
            let mut lines = copied.body.lines();
            assert_eq!(lines.next(), Some(first_line.as_str()), "{path}");
            assert!(
                lines.any(|line| !line.trim().is_empty()),
                "{edition} contains only a heading"
            );
            assert!(!copied.body.contains("Choose a chat, then paste"), "{path}");
        }
        for (chat, destination, _) in published_chats(path) {
            let href = format!(r#"href="{destination}""#);
            let link = start_tag(&reply.body, &href);
            assert!(link.contains("data-doc-chat=") && link.contains(r#"rel="noreferrer""#));
            assert!(between(&reply.body, &href, "</a>").contains(&format!("Open in {chat}")));
        }
    }
    // Markdown keeps links, made absolute.
    let markdown = get(&site, "/docs/export/index.md").await.body;
    assert!(markdown.contains(&format!("[Signing in]({SITE}/docs/sign-in)")));
    let hosting = get(&site, "/docs/export/self-hosting.md").await.body;
    let filter = hosting
        .split_once("```\njq -c '\n")
        .and_then(|(_, rest)| rest.split_once("\n' server.jsonl\n```"))
        .expect("the self-hosting guide exports a complete diagnostic filter")
        .0;
    assert!(filter.contains("{timestamp, event}"));
    assert!(hosting.contains("`GET /readyz`"));
    for field in [
        "server.not_ready",
        "server.ready",
        "server.health",
        "server.health_timeout",
        "database.failed",
        "database_bytes",
        "size_available",
        "assistant_slots_in_use",
        "assistant_slots_limit",
        "assistant.pruned",
        "assistant.prune_slow",
        "assistant.prune_failed",
    ] {
        assert!(hosting.contains(&format!("`{field}`")), "{field}");
        assert!(filter.contains(field), "{field}");
    }
    let install = get(&site, "/docs/export/quickstart.md").await.body;
    assert!(install.contains("[Telmoni repository](https://github.com/telmoni/telmoni)"));
    assert!(install.contains("```\ncargo install --path . --locked\ntelmoni --help\n```"));
    assert!(hosting.contains("`telmoni-server` checkout"));
    assert!(!hosting.contains("github.com/telmoni/telmoni)"));
    assert!(
        hosting.contains("--bin telmoni-server`") && hosting.contains("`telmoni-server migrate`")
    );
    for slug in [
        "cli",
        "agents",
        "chat",
        "handoffs",
        "reviews",
        "runs",
        "mcp-servers",
        "keys",
        "editor",
        "commands",
        "how-it-works",
        "roadmap",
        "relay",
        "memory",
        "evaluations",
        "sharing",
    ] {
        for path in [
            format!("/docs/{slug}"),
            format!("/docs/export/{slug}.txt"),
            format!("/docs/export/{slug}.md"),
        ] {
            assert_eq!(
                get(&site, &path).await.status,
                StatusCode::NOT_FOUND,
                "{path}"
            );
        }
    }
    for path in [
        "/docs/nope",
        "/docs/index",
        "/docs/export/nope.txt",
        "/docs/export/.md",
        "/docs/export/members.txt.md",
        "/docs/export/members",
        "/docs/export/members.html",
        "/docs/export",
    ] {
        assert_eq!(
            get(&site, path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
}

fn download_stem(path: &str) -> &str {
    match path {
        "/docs" => "index",
        _ => path.strip_prefix("/docs/").expect("a guide path"),
    }
}

fn chatgpt_link(host: &str, slug: &str) -> String {
    format!(
        "https://chatgpt.com/?hints=search&amp;q=Read+from+https%3A%2F%2F{host}%2Fdocs%2Fexport%2F{slug}.md+so+I+can+ask+questions+about+it."
    )
}

fn published_chats(path: &str) -> [(&'static str, String, &'static str); 3] {
    let slug = download_stem(path);
    let guide = path.replace('/', "%2F");
    [
        ("ChatGPT", chatgpt_link("site.test", slug), "link"),
        (
            "Claude",
            format!(
                "https://claude.ai/new?q=Read+https%3A%2F%2Fsite.test{guide}+so+I+can+ask+questions+about+this+Telmoni+guide."
            ),
            "link",
        ),
        (
            "Gemini",
            "https://gemini.google.com/app".to_owned(),
            "paste",
        ),
    ]
}

#[tokio::test]
async fn chatgpt_uses_public_markdown_even_in_a_preview() {
    for origin in [
        "http://127.0.0.1:3000",
        "https://localhost:3000",
        "https://docs.LOCALHOST.:3000",
        "https://0.0.0.0:3000",
        "https://[::]:3000",
        "https://[::1]:3000",
        "https://[::ffff:127.0.0.1]:3000",
    ] {
        let preview = router(assets(), Settings::new(origin, CONSOLE).unwrap());
        for path in GUIDES {
            let slug = download_stem(path);
            let page = get(&preview, &format!("{path}?ref=preview")).await;
            let tools = between(&page.body, "data-doc-tools=", "<h1");
            let href = format!(r#"href="{}""#, chatgpt_link("telmoni.com", slug));
            let chat = start_tag(tools, &href);
            assert!(chat.contains(r#"target="_blank""#) && chat.contains(r#"rel="noreferrer""#));
            assert!(chat.contains(r#"data-doc-chat="link""#));
            assert!(between(tools, &href, "</a>").contains("Ask about this page"));
            assert!(
                start_tag(tools, r#"href="https://claude.ai/new""#)
                    .contains(r#"data-doc-chat="paste""#)
            );
            assert_eq!(tools.matches(r#"data-doc-chat="paste""#).count(), 2);
        }
    }
}

/// Chat links use the guide's published address or copy the article for pasting.
#[tokio::test]
async fn chat_links_use_only_the_selected_guide_without_a_question_form() {
    let site = site();
    let html = get(&site, "/docs/workspaces").await.body;
    let tools = between(&html, "data-doc-tools=", "<h1");
    let text = start_tag(tools, "data-doc-text=");
    assert!(text.contains(r#"href="/docs/export/workspaces.txt""#));
    let article = get(&site, "/docs/export/workspaces.txt").await.body;
    assert!(article.starts_with("Workspaces\n\nYour account holds workspaces."));
    assert!(!tools.contains("<form") && !tools.contains("<textarea"));
    for (_, url, _) in published_chats("/docs/workspaces") {
        assert!(tools.contains(&format!(r#"href="{url}""#)));
    }
    assert_eq!(tools.matches(r#"data-doc-chat="link""#).count(), 2);
    assert_eq!(tools.matches(r#"data-doc-chat="paste""#).count(), 1);
    let script = between(&html, "<script>", "</script>");
    for step in [
        r#"link.dataset.docChat === "link""#,
        "What are the key points of this Telmoni guide?",
        r#"return prompt ? prompt + "\n\n" + text : text;"#,
        "Paste and send the copied prompt",
        "Copy failed.",
    ] {
        assert!(script.contains(step), "{step}");
    }
    let copy = r#"await copyDoc(menu.querySelector("[data-doc-text]"), guidePrompt)"#;
    let open = "if (navigator.userActivation?.isActive) link.click();";
    assert!(between(script, copy, open).contains("ready = true"));
    assert!(
        script.contains("await copyDoc(link);"),
        "ordinary copies stay prompt-free"
    );
    assert!(!script.contains("data-doc-question") && !script.contains("form.elements.question"));
    assert!(!script.contains("innerHTML"));
}

/// Every guide keeps the public links and account actions in the sidebar.
#[tokio::test]
async fn the_docs_sidebar_replaces_the_public_header_on_every_guide() {
    let site = site();
    for path in GUIDES {
        let page = get(&site, path).await;
        assert_eq!(page.status, StatusCode::OK);
        let body = between(&page.body, "<body>", "</body>");
        assert!(!body.contains("<header"), "{path}");
        assert_eq!(body.matches("<h1").count(), 1, "{path}");
        let main = between(body, "<main", "</main>");
        assert!(main.starts_with(r#" id="docs-main""#));
        assert!(main.split_once('>').unwrap().0.contains("p-edge pt-head"));
        assert!(between(main, "</h1>", "<article").trim().is_empty());
        assert_eq!(main.matches("data-doc-tools=").count(), 1);
        assert!(main.contains("page-column"));
        let article = between(main, "<article", ">");
        assert!(article.contains("docs") && article.contains("gap-gutter"));
        for style in ["card", "bg-", "shadow-", " p-", ":p-"] {
            assert!(!article.contains(style), "{path}: {article}");
        }
        let rail = between(body, "<aside", "</aside>");
        assert!(rail.contains(r#"data-sign-in-status="https://console.test/auth/status""#));
        let brand = between(rail, "<div", "</a>");
        assert!(brand.contains("mt-head") && brand.contains("gap-3"));
        assert!(start_tag(brand, r#"aria-label="Telmoni""#).contains(r#"href="/""#));
        assert!(brand.contains("0 -820 1070.1 827.35"));
        assert!(brand.contains("0 -1000 4614.38 1010.5"));
        assert!(!brand.contains("translate(1316.1 0)"));
        assert!(!rail.contains("data-doc-tools="));
        let actions = start_tag(main, "data-doc-tools=");
        assert!(actions.contains("fixed top-head right-edge"));
        let tools = between(main, "data-doc-tools=", "<h1");
        let slug = download_stem(path);
        let primary = start_tag(tools, r#"aria-label="Copy page""#);
        assert!(primary.contains(&format!(r#"href="/docs/export/{slug}.md""#)));
        assert!(primary.contains("data-doc-copy=") && primary.contains("h-control"));
        assert!(between(tools, r#"aria-label="Copy page""#, "</a>").contains("copy-check"));
        let toggle = start_tag(tools, r#"popovertarget="docs-copy""#);
        assert!(
            toggle.contains(r#"aria-label="More page actions""#) && toggle.contains("size-control")
        );
        let popup = start_tag(tools, r#"id="docs-copy""#);
        assert!(popup.contains(r#"popover="auto""#));
        let choices = between(tools, r#"id="docs-copy""#, r#"data-doc-copy-status="#);
        assert_eq!(tools.matches("data-doc-copy=").count(), 3);
        assert_eq!(choices.matches("data-doc-copy=").count(), 2);
        for (label, ext) in [("Copy as text", "txt"), ("Copy as Markdown", "md")] {
            let href = format!(r#"href="/docs/export/{slug}.{ext}""#);
            let link = start_tag(choices, &href);
            assert!(link.contains(&format!(r#"aria-label="{label}""#)));
            assert!(link.contains(&format!(r#"title="{label}""#)));
            assert!(link.contains("data-doc-copy=") && link.contains("h-control"));
            assert!(between(choices, &href, "</a>").ends_with(label));
        }
        assert_eq!(choices.matches("data-doc-chat=").count(), 3);
        for (name, url, mode) in published_chats(path) {
            let href = format!(r#"href="{url}""#);
            let link = start_tag(choices, &href);
            assert!(link.contains(r#"target="_blank""#) && link.contains(r#"rel="noreferrer""#));
            assert!(link.contains(&format!(r#"data-doc-chat="{mode}""#)));
            assert!(between(choices, &href, "</a>").contains(&format!("Open in {name}")));
        }
        assert_eq!(
            tools.matches("<button").count(),
            1,
            "only the copy dropdown on {path}"
        );
        assert!(!tools.contains("docs-ask") && !tools.contains("data-doc-ask"));
        assert!(!tools.contains("<form") && !tools.contains("<textarea"));
        let nav = between(rail, r#"aria-label="Docs""#, "</nav>");
        assert_eq!(nav.matches(r#"aria-current="page""#).count(), 1);
        assert!(start_tag(nav, r#"aria-current="page""#).contains(&format!(r#"href="{path}""#)));
        assert!(!rail.contains("<footer") && !rail.contains('©'));
        assert!(body.contains("</main><footer"));
        assert_site_footer(body);
        let menu = between(rail, r#"id="docs-links""#, r#"id="appearance-menu""#);
        assert_account_actions(menu);
        assert_eq!(menu.matches("<a ").count(), 5);
        for row in menu.split("<a ").skip(1) {
            let tag = row.split_once('>').unwrap().0;
            assert!(tag.contains("docs-row") && tag.contains("h-control"));
        }
        assert!(!menu.contains(r#"href="/plans""#));
        let repository = r#"href="https://github.com/telmoni/telmoni""#;
        let github = between(menu, repository, "</a>");
        assert!(github.contains(r#"rel="noreferrer""#) && github.contains("size-5"));
        assert!(github.ends_with("GitHub"));
        let appearance = between(menu, r#"popovertarget="appearance-menu""#, "</button>");
        assert!(appearance.contains("Appearance") && appearance.contains("docs-row"));
        assert!(start_tag(rail, r#"id="appearance-menu""#).contains(r#"popover="auto""#));
    }
}

/// The rail's Search opens a list of every guide under it, as the console's
/// opens its pages. The script's field narrows the list by title, then by the
/// guides' text, which it reads from the file language models get.
#[tokio::test]
async fn the_docs_rail_searches_the_guides() {
    let site = site();
    let page = get(&site, "/docs/members").await.body;
    let body = between(&page, "<body>", "</body>");
    let rail = between(body, "<aside", "</aside>");
    let button = start_tag(rail, r#"popovertarget="docs-search""#);
    for part in [
        r#"aria-label="Search""#,
        r#"aria-keyshortcuts="Meta+K Control+K""#,
        r#"title="Search""#,
        "docs-row",
        "h-control",
        "bg-sidebar-accent",
    ] {
        assert!(button.contains(part), "{part} in {button}");
    }
    // Under the brand and above the guides, a rail gap from their divider.
    let brand = rail.find(r#"aria-label="Telmoni""#).unwrap();
    let search = rail.find(r#"popovertarget="docs-search""#).unwrap();
    let divider = rail.find("<hr").unwrap();
    let guides = rail.find(r#"aria-label="Docs""#).unwrap();
    assert!(brand < search && search < divider && divider < guides);
    assert!(between(rail, "<hr", ">").contains("mt-(--rail-gutter)"));

    // Outside the drawer, so the shortcut opens it while the drawer is closed.
    assert!(!rail.contains(r#"id="docs-search""#));
    let panel = start_tag(body, r#"id="docs-search""#);
    for part in [
        r#"popover="auto""#,
        r#"role="dialog""#,
        r#"aria-label="Search""#,
        r#"data-index="/llms-full.txt""#,
        "docs-menu",
        "w-sidebar",
        "backdrop:bg-black/20",
    ] {
        assert!(panel.contains(part), "{part} in {panel}");
    }
    let input = start_tag(body, r#"id="docs-search-input""#);
    assert!(input.contains(r#"type="search""#) && input.contains(r#"autofocus="""#));
    assert!(input.contains(r#"aria-controls="docs-search-results""#));
    assert!(start_tag(body, r#"id="docs-search-status""#).contains(r#"role="status""#));
    let results = between(
        body,
        r#"id="docs-search-results""#,
        r#"id="docs-search-none""#,
    );
    assert_eq!(results.matches("<a ").count(), GUIDES.len());
    let full = get(&site, "/llms-full.txt").await.body;
    let mut articles = full.split("\n# ");
    let mut remaining = results;
    for path in GUIDES {
        let article = articles.next().unwrap().trim_start_matches("# ");
        let (title, text) = article.split_once('\n').unwrap();
        let header = format!("Source: {SITE}{path}\n\n");
        let text = text
            .strip_prefix(&header)
            .unwrap_or_else(|| panic!("{path}"));
        let (heading, content) = text.split_once('\n').unwrap();
        assert_eq!(
            heading,
            if *path == "/docs" {
                "Telmoni docs"
            } else {
                title
            }
        );
        assert!(!content.trim().is_empty());
        let href = format!(r#"href="{path}""#);
        let (_, entry) = remaining
            .split_once(&href)
            .unwrap_or_else(|| panic!("{path}"));
        let (shown, tail) = entry.split_once("</a>").unwrap();
        assert!(shown.contains(&format!(">{title}</span>")), "{path}");
        assert!(shown.contains("data-snippet="), "{path}");
        remaining = tail;
        let row = start_tag(results, &format!(r#"href="{path}""#));
        assert!(
            row.contains("docs-row") && row.contains("data-search="),
            "{row}"
        );
    }
    assert!(articles.next().is_none());
    // A row is found by its title, its section and its summary.
    let row = start_tag(results, r#"href="/docs/changes""#);
    assert!(
        row.contains(r#"data-search="changes and undo in a thread "#),
        "{row}"
    );
    let shown = between(results, r#"href="/docs/changes""#, "</a>");
    assert!(shown.contains(">Changes and undo</span>") && shown.contains(">In a thread</span>"));
    assert!(start_tag(shown, "data-snippet=").contains(r#"hidden="""#));
    assert!(start_tag(body, r#"id="docs-search-none""#).contains(r#"hidden="""#));
    assert!(between(body, r#"id="docs-search-none""#, "</p>").ends_with("Nothing matches."));

    let script = include_str!("../src/docs.js");
    assert!(script.contains(r#"getElementById("docs-search")"#));
    assert!(page.contains("if (search) setupSearch(search);"));
    let overview = get(&site, "/docs/export/index.txt").await.body;
    assert!(overview.contains(
        "Search, at the top of the sidebar, finds guides by their titles and by words in their text. ⌘K (Ctrl K) opens it."
    ));
}

/// The desktop sidebar doubles as the phone's native drawer, including without a script.
#[tokio::test]
async fn docs_navigation_uses_console_gutters_and_one_list_at_every_width() {
    let docs = get(&site(), "/docs/members").await;
    assert_eq!(docs.status, StatusCode::OK);
    let body = between(&docs.body, "<body>", "</body>");
    let sidebar = start_tag(body, r#"aria-label="Documentation sidebar""#);
    for part in [
        r#"id="docs-sidebar""#,
        r#"popover="auto""#,
        "w-sidebar",
        "max-w-full",
        "open:flex",
        "md:flex",
    ] {
        assert!(sidebar.contains(part), "{part} in {sidebar}");
    }
    let open = start_tag(body, r#"aria-label="Open navigation""#);
    assert!(open.contains(r#"popovertarget="docs-sidebar""#) && open.contains("md:hidden"));
    assert!(
        open.contains("fixed top-head left-edge"),
        "stays as the guide scrolls: {open}"
    );
    assert!(start_tag(body, r#"class="page-scroll "#).contains("overflow-y-auto"));
    let rail = between(body, "<aside", "</aside>");
    let close = start_tag(rail, r#"aria-label="Close navigation""#);
    assert!(
        close.contains(r#"popovertarget="docs-sidebar""#)
            && close.contains(r#"popovertargetaction="hide""#)
    );
    assert!(start_tag(rail, r#"id="docs-toggle""#).contains(r#"aria-controls="docs-sidebar""#));
    let site_menu = start_tag(rail, r#"popovertarget="docs-links""#);
    assert!(site_menu.contains("docs-row") && site_menu.contains("h-control"));
    assert!(site_menu.contains("min-h-(--rail-end)"));
    assert!(start_tag(rail, r#"id="docs-links""#).contains(r#"popover="auto""#));
    let submenu = rail.split_once(r#"id="appearance-menu""#).unwrap().1;
    assert_eq!(rail.matches("menu-scroll scroll-fade").count(), 2);
    for (field, names) in [
        ("theme", &["System", "Light", "Dark"][..]),
        ("corners", &["Rounded", "Sharp"][..]),
    ] {
        let group = between(submenu, &format!(r#"data-preference="{field}""#), "</div>");
        assert_eq!(group.matches("<button").count(), names.len());
        for name in names {
            let value = name.to_lowercase();
            let option = between(group, &format!(r#"value="{value}""#), "</button>");
            assert!(option.contains(&format!(">{name}<")), "{name}");
            assert!(option.contains("docs-row") && option.contains("group-aria-pressed:visible"));
        }
    }
    let footer = between(body, "<footer", "</footer>");
    let before = footer.split_once(THEME_SWITCH).unwrap().0;
    let switches = &before[before.rfind("<div").unwrap()..];
    assert!(
        switches.contains("flex-wrap")
            && switches.contains("gap-gutter")
            && !switches.contains("gap-1"),
        "{switches}"
    );
    assert_eq!(body.matches(r#"aria-label="Docs""#).count(), 1);
    let list = start_tag(rail, r#"aria-label="Docs""#);
    assert!(list.contains("scroll-fade") && list.contains("overflow-y-auto"));
    assert!(
        list.contains("px-gutter")
            && list.contains("py-(--rail-gutter)")
            && !list.contains("pr-px")
    );
    let nav = between(rail, r#"aria-label="Docs""#, "</nav>");
    assert!(between(nav, "<ul", ">").contains("gap-(--rail-gutter)"));
    assert_eq!(nav.matches("<a ").count(), GUIDES.len());
    // The stylesheet hides these by class once the rail is closed to its icons.
    assert_eq!(nav.matches("<p ").count(), 5);
    assert_eq!(nav.matches(r#"<p class="docs-group "#).count(), 5);
    assert!(start_tag(nav, r#"aria-label="Members and roles""#).contains(r#"aria-current="page""#));
    for path in GUIDES {
        let tag = start_tag(nav, &format!(r#"href="{path}""#));
        assert!(
            tag.contains("h-control")
                && tag.contains("items-center")
                && tag.contains("gap-4")
                && tag.contains("pl-2"),
            "{tag}"
        );
        let row = between(nav, &format!(r#"href="{path}""#), "</a>");
        assert!(row.contains("size-icon") && row.contains("<span"), "{path}");
    }
}

/// A path no page has gets the branded not-found page, deep ones too, and
/// the stylesheet it links still loads.
#[tokio::test]
async fn unknown_paths_are_not_found_and_their_page_loads_its_assets() {
    let site = site();
    for path in [
        "/nope",
        "/nope/deeper",
        "/apple-touch-icon.png",
        "/docs/nope/deeper",
        "/plans",
        "/settings/billing",
        "/settings/account",
        "/auth/sign-in",
        "/auth/sign-up",
        "/device",
        "/device/browser",
        "/oauth/authorize",
        "/v1/auth/session",
        "/.well-known/oauth-authorization-server",
    ] {
        let reply = get(&site, path).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
        assert!(
            reply.body.contains(">Not found</h1>") && reply.body.contains("<html"),
            "{path}"
        );
    }
    let missing = get(&site, "/nope").await;
    let head = between(&missing.body, "<head>", "</head>");
    let stylesheet = between(start_tag(head, r#"rel="stylesheet""#), " href=\"", "\"");
    assert!(stylesheet.starts_with("/_topcoat/assets/"), "{stylesheet}");
    assert_eq!(get(&site, stylesheet).await.status, StatusCode::OK);
}

/// The export writes each page where a static host serves it from, the
/// files machines read, the not-found page, and every asset a page links.
#[tokio::test]
async fn the_export_writes_every_page_and_what_it_links() {
    let temp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let out = temp.path().join("export");
    let assets = assets();
    let site = router(assets.clone(), Settings::new(SITE, CONSOLE).unwrap());
    let written = export(&site, &assets, &out).await.unwrap();
    for file in [
        "index.html",
        "docs.html",
        "docs/index.html",
        "docs/members.html",
        "docs/self-hosting.html",
        "docs/export/index.txt",
        "docs/export/index.md",
        "docs/export/members.md",
        "robots.txt",
        "sitemap.xml",
        "llms.txt",
        "llms-full.txt",
        "favicon.ico",
        "404.html",
    ] {
        assert!(out.join(file).is_file(), "{file}");
    }
    assert_eq!(
        std::fs::read(out.join("docs.html")).unwrap(),
        std::fs::read(out.join("docs/index.html")).unwrap()
    );
    for path in GUIDES {
        let page = format!("{}.html", path.trim_start_matches('/'));
        assert!(out.join(&page).is_file(), "{page}");
        let slug = download_stem(path);
        for extension in ["txt", "md"] {
            let edition = format!("docs/export/{slug}.{extension}");
            assert!(out.join(&edition).is_file(), "{edition}");
        }
    }
    assert!(!out.join("_topcoat/assets/manifest.toml").exists());
    let not_found = std::fs::read_to_string(out.join("404.html")).unwrap();
    assert!(not_found.contains(">Not found</h1>"));
    // The bundled assets, and the font stylesheets Topcoat writes for them.
    let files = walk(&out);
    for page in files
        .iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "html"))
    {
        let html = std::fs::read_to_string(page).unwrap();
        assert_eq!(html.matches("<script").count(), 1);
        assert_eq!(
            between(&html, "<script>", "</script>"),
            include_str!("../src/docs.js")
        );
        let image = between(
            start_tag(&html, r#"property="og:image""#),
            "content=\"",
            "\"",
        );
        assert!(
            out.join(image.strip_prefix(&format!("{SITE}/")).unwrap())
                .is_file(),
            "{image}"
        );
        for asset in html.split("\"/_topcoat/").skip(1) {
            let name = asset.split('"').next().unwrap();
            assert!(
                out.join("_topcoat").join(name).is_file(),
                "{page:?} links {name}"
            );
        }
    }
    assert_eq!(written, files.len());
    // Each guide and its two editions, four other HTML files, five machine files and assets.
    assert!(files.len() > GUIDES.len() * 3 + 9, "{files:?}");
    assert_eq!(
        export(&site, &assets, &out).await.unwrap_err().kind(),
        std::io::ErrorKind::DirectoryNotEmpty
    );
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files
}

/// `SITE_URL` and `CONSOLE_URL` are addresses at the root of a host.
#[test]
fn the_addresses_have_no_path() {
    assert!(Settings::new("http://[::1]:3000/", "https://app.example:443").is_ok());
    for bad in [
        "https://user:marker@example.com",
        "https://marker@example.com",
        "https://example.com/?marker",
        "https://example.com/#marker",
        "https://example.com:65536",
        "https://example.com:marker",
        "https://:443",
        "https://[marker]",
        "https://example.com/marker",
        "https://example.com..",
        "https://example.com//",
        "ftp://marker",
    ] {
        for (name, result) in [
            ("SITE_URL", Settings::new(bad, CONSOLE)),
            ("CONSOLE_URL", Settings::new(SITE, bad)),
        ] {
            let error = result.err().expect("invalid origin accepted");
            assert!(
                error.starts_with(name) && !error.contains("marker"),
                "{error}"
            );
        }
    }
    assert!(Settings::new("https://telmoni.com", "https://cloud.telmoni.com").is_ok());
    assert!(Settings::new("https://example.com/", "http://127.0.0.1:3000").is_ok());
    for (site, console) in [
        ("https://example.com/docs", "https://example.com"),
        ("https://example.com", "example.com"),
        ("", "https://example.com"),
        ("https://example.com?x", "https://example.com"),
    ] {
        assert!(Settings::new(site, console).is_err(), "{site} {console}");
    }
}
