//! End-to-end: a real browser signs in through the identity provider and uses
//! the app. The provider is the local Dex here, or any other on its own
//! origin whose form has `#login`, `#password` and `#submit-login` (Dex's
//! ids), with `ada@example.com` and `grace@example.com` signing in with
//! `password`.
//!
//! Run with `cargo xtask e2e`, which starts Postgres, Dex and Mailpit,
//! empties the database, builds the app, bundles its assets and serves it,
//! then runs this. Each scenario makes what it needs (founding through `/new`,
//! on a paid plan where the deployment asks), so any one runs alone; they run in
//! table order on the xtask's empty database, and the first
//! failure skips the rest. Each opens its pages in fresh browser contexts
//! (their own cookies), closed when it ends; a failure saves each to
//! `target/e2e/<scenario>.png` (then `-2`, …).

mod cdp;

use std::{future::Future, pin::Pin, process::ExitCode, sync::LazyLock, time::Duration};

use anyhow::{Result, bail, ensure};
use cdp::{Browser, CTRL, Page};
use serde_json::json;

/// The app.
static BASE: LazyLock<String> = LazyLock::new(|| origin("E2E_BASE_URL", "http://127.0.0.1:3000"));
/// Where sent mail is caught: Mailpit, or anything answering its search API.
static MAIL: LazyLock<String> = LazyLock::new(|| origin("E2E_MAIL_URL", "http://127.0.0.1:8025"));

/// The setting `name`, else `default`, without a trailing slash, so a path
/// joins it cleanly.
fn origin(name: &str, default: &str) -> String {
    std::env::var(name)
        .unwrap_or_else(|_| default.to_owned())
        .trim_end_matches('/')
        .to_owned()
}

/// The caught mail that `query`, already URL-encoded, finds, newest first.
fn mail_search(query: &str) -> String {
    format!("{}/api/v1/search?query={query}", MAIL.as_str())
}

const ADA: &str = "ada@example.com";
const GRACE: &str = "grace@example.com";

/// Script: whether a status line says the form saved.
const SAVED: &str =
    "[...document.querySelectorAll('[role=status]')].some(e => e.textContent.includes('Saved'))";

/// Script: whether the Appearance submenu touches the account menu, on
/// either side, with their bottoms level.
const SUBMENU_FLUSH: &str = "(() => { const menu = document.getElementById('account-menu').getBoundingClientRect(); const sub = document.getElementById('appearance-menu').getBoundingClientRect(); return (Math.abs(sub.right - menu.left) < 1 || Math.abs(sub.left - menu.right) < 1) && Math.abs(sub.bottom - menu.bottom) < 1; })()";
/// Script: whether the page has sharp corners and the dark theme.
const SHARP_AND_DARK: &str = "document.documentElement.classList.contains('theme-sharp') && document.documentElement.classList.contains('dark')";

fn at(path: &str) -> String {
    format!("{}{path}", BASE.as_str())
}

/// Script: whether the page is on the app's origin.
fn on_app() -> String {
    format!(
        "location.origin === new URL({}).origin",
        json!(BASE.as_str())
    )
}

/// Script: whether the workspace switcher lists `count` workspaces
/// the person owns.
fn owned(count: usize) -> String {
    format!("document.querySelectorAll('#workspace-menu [data-role=owner]').length === {count}")
}

/// Whether the browser is at the identity provider, off the app.
async fn at_provider(page: &Page<'_>) -> Result<bool> {
    Ok(!page.is(&on_app()).await?)
}

/// Wait for the identity provider's sign-in form, on its own origin.
async fn wait_for_provider(page: &Page<'_>) -> Result<()> {
    page.wait_for(
        &format!("!({}) && !!document.querySelector('#login')", on_app()),
        "the identity provider's login form",
    )
    .await
}

/// Sign in at the identity provider. The page must be on its way there.
async fn sign_in(page: &Page<'_>, email: &str) -> Result<()> {
    wait_for_provider(page).await?;
    page.eval(&format!(
        "document.querySelector('#login').value = {}; document.querySelector('#password').value = 'password'; document.querySelector('#submit-login').click()",
        json!(email)
    ))
    .await?;
    page.wait_for(&on_app(), "the app after sign-in").await
}

/// Open a protected page signed out and follow its provider round trip.
async fn visit_as(page: &Page<'_>, email: &str, path: &str) -> Result<()> {
    page.goto(&at(path)).await?;
    sign_in(page, email).await
}

/// Open `path` as the person at `email`. A fixture's reused context belongs
/// to them already; a fresh one must still go through the provider.
async fn visit(page: &Page<'_>, email: &str, path: &str) -> Result<()> {
    if page.is("location.href === 'about:blank'").await? {
        visit_as(page, email, path).await?;
    } else {
        page.goto(&at(path)).await?;
        if at_provider(page).await? {
            sign_in(page, email).await?;
        }
    }
    wait_path(page, path).await
}

/// Submit the form that holds the `name` input, with `name` in it.
async fn submit_name(page: &Page<'_>, name: &str) -> Result<()> {
    page.fill("input[name=name]", name).await?;
    page.click("form:has(input[name=name]) button[type=submit]")
        .await
}

/// Wait for the form just sent to say it saved.
async fn wait_saved(page: &Page<'_>) -> Result<()> {
    page.wait_for(SAVED, "the change saved").await
}

/// Where the privacy page's deletion takes a mailed code, send one, read it
/// from the caught mail and come back: only then does the page list what the
/// deletion takes. `None` where it takes no code.
async fn deletion_code(page: &Page<'_>) -> Result<Option<String>> {
    if !page.exists("form:has(input[value=send_code])").await? {
        return Ok(None);
    }
    let to = page
        .string("document.querySelector('form:has(input[value=send_code]) bdi').innerText")
        .await?;
    page.click_button("Email me a code").await?;
    page.wait_for(
        "document.body.innerText.includes('We emailed you a code')",
        "the deletion code mailed",
    )
    .await?;
    page.goto(&mail_search(&format!(
        "subject%3A%22code%20to%20delete%22%20to%3A{}",
        to.replace('@', "%40")
    )))
    .await?;
    let code = page
        .string("JSON.parse(document.body.innerText).messages[0]?.Subject.slice(0, 6) ?? ''")
        .await?;
    ensure!(
        code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()),
        "the caught mail should hold the deletion code"
    );
    page.goto(&at("/settings/privacy")).await?;
    Ok(Some(code))
}

/// Type the deletion's `code`, where it takes one: a refused deletion's page
/// never shows it again.
async fn type_code(page: &Page<'_>, code: Option<&str>) -> Result<()> {
    if let Some(code) = code {
        page.fill("input[name=code]", code).await?;
    }
    Ok(())
}

/// On the privacy page, with [`deletion_code`]'s code, delete the signed-in
/// account, and see the session end.
async fn delete_account(page: &Page<'_>, code: Option<&str>) -> Result<()> {
    type_code(page, code).await?;
    if page.exists("input[name=confirm]").await? {
        page.fill("input[name=confirm]", "delete").await?;
    }
    for (name, phrase) in phrase_boxes(page).await? {
        page.fill(&format!("input[name=\"{name}\"]"), &phrase)
            .await?;
    }
    page.click_button("Delete account").await?;
    wait_path(page, "/").await?;
    ensure!(
        page.exists("a[href=\"/auth/login\"]").await?,
        "account deletion ends the session"
    );
    Ok(())
}

/// The account deletion's boxes, one an owned workspace: each one's field
/// and the phrase it asks for.
async fn phrase_boxes(page: &Page<'_>) -> Result<Vec<(String, String)>> {
    let boxes = page
        .eval("[...document.querySelectorAll('input[data-phrase]')].map(e => [e.name, e.dataset.phrase])")
        .await?;
    Ok(serde_json::from_value(boxes)?)
}

/// Open the Invite member panel from the members page's button, as a person
/// would; the page must be the members page.
async fn open_invite(page: &Page<'_>) -> Result<()> {
    page.click("main a[href$='?create=invite']").await?;
    page.wait_for_element(
        "[data-slot=side-panel] input[name=email]",
        "the Invite member panel",
    )
    .await
}

/// On the members page, invite with no address, and return the link to share.
async fn invite_link(page: &Page<'_>) -> Result<String> {
    open_invite(page).await?;
    page.click_button("Invite").await?;
    page.wait_for_element("[data-invite-link]", "the invitation link")
        .await?;
    page.string("document.querySelector('[data-invite-link]').value")
        .await
}

/// Press the submit button of the confirmation just opened.
async fn confirm(page: &Page<'_>) -> Result<()> {
    page.wait_for_element(
        "[popover]:popover-open button[type=submit]",
        "the confirmation",
    )
    .await?;
    page.click("[popover]:popover-open button[type=submit]")
        .await
}

/// Press the button labelled `label`, then the one in the confirmation it
/// opens.
async fn confirm_with(page: &Page<'_>, label: &str) -> Result<()> {
    page.click_button(label).await?;
    confirm(page).await
}

async fn wait_path(page: &Page<'_>, path: &str) -> Result<()> {
    page.wait_for(
        &format!("location.pathname === {}", json!(path)),
        "the expected page",
    )
    .await
}

/// Whether `path` is a workspace's: `/workspaces/` and its id as the app
/// prints one, a lowercase hyphenated UUID, since no other spelling opens it.
fn is_workspace_path(path: &str) -> bool {
    path.strip_prefix("/workspaces/").is_some_and(|id| {
        id.len() == 36
            && id.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
            })
    })
}

/// On Settings → Workspaces, the path of the one workspace named any of
/// `names`: none if no row is, and an error if more are, since names may
/// repeat.
async fn workspace_named(page: &Page<'_>, names: &[&str]) -> Result<Option<String>> {
    let paths = page
        .eval(&format!(
            "[...document.querySelectorAll('li[data-workspace] a > bdi')].filter(name => {}.includes(name.textContent.trim())).map(name => name.parentElement.getAttribute('href'))",
            json!(names)
        ))
        .await?;
    match serde_json::from_value::<Vec<String>>(paths)?.as_slice() {
        [] => Ok(None),
        [path] => Ok(Some(path.clone())),
        _ => bail!("more than one workspace is named any of {names:?}"),
    }
}

/// Whether the page is the dashboard of the workspace made with the
/// signed-in person's account, which says so to its owner alone.
async fn on_own_default(page: &Page<'_>) -> Result<bool> {
    Ok(is_workspace_path(&page.path().await?)
        && page.text().await?.contains("Made with your account"))
}

/// Open `/` as whoever is signed in, and return where it leads: the
/// workspace made with their account, since no scenario picks another home.
async fn home(page: &Page<'_>) -> Result<String> {
    page.goto(&at("/")).await?;
    ensure!(
        on_own_default(page).await?,
        "/ should open the workspace made with the account"
    );
    page.path().await
}

/// The role the workspace switcher shows beside the workspace at `path`.
async fn role_in_switcher(page: &Page<'_>, path: &str) -> Result<String> {
    let link = format!("#workspace-menu a[href=\"{path}\"]");
    let role = page
        .string(&format!(
            "document.querySelector({})?.parentElement.querySelector('[data-role]')?.dataset.role ?? ''",
            json!(link)
        ))
        .await?;
    if role.is_empty() {
        bail!("the workspace switcher shows no role for the requested workspace");
    }
    Ok(role)
}

/// Script: the row of a members list for the person at `email`.
fn member_row(email: &str) -> String {
    format!(
        "document.querySelector({})",
        json!(format!("li[data-email=\"{email}\"]"))
    )
}

/// Script: the key of the plan the billing page marks current.
const CURRENT_PLAN: &str =
    "document.querySelector('[data-plan][data-current]')?.dataset.plan ?? ''";

/// On the account's Billing page, ask for the plan with `key` and answer
/// the payment page with its `button` (`#pay`, `#confirm` or `#back`), back
/// to Billing.
async fn ask_for_plan(page: &Page<'_>, key: &str, button: &str) -> Result<()> {
    page.click(&format!("[data-plan=\"{key}\"] form button[type=submit]"))
        .await?;
    page.wait_for(
        &format!(
            "!({}) && !!document.querySelector({})",
            on_app(),
            json!(button)
        ),
        "the payment page",
    )
    .await?;
    page.click(button).await?;
    wait_path(page, "/settings/billing").await
}

/// The same, coming back on that plan.
async fn move_to_plan(page: &Page<'_>, key: &str, button: &str) -> Result<()> {
    ask_for_plan(page, key, button).await?;
    ensure!(
        page.string(CURRENT_PLAN).await? == key,
        "the plan moved to should be current now"
    );
    Ok(())
}

/// Move the account to the first other plan its Billing page offers, paying
/// on the payment page; `false` where the deployment takes no payments.
async fn pay_for_a_plan(page: &Page<'_>) -> Result<bool> {
    page.goto(&at("/settings/billing")).await?;
    if !page.found()? {
        return Ok(false);
    }
    // A plan card with a form is one the account is not on. Past the first
    // plan listed it has paid already, and paying again cures no refusal.
    let wanted = page
        .string(
            "document.querySelector('[data-plan]')?.hasAttribute('data-current') \
             ? document.querySelector('[data-plan]:has(form)')?.dataset.plan ?? '' : ''",
        )
        .await?;
    if wanted.is_empty() {
        return Ok(false);
    }
    move_to_plan(page, &wanted, "#pay").await?;
    Ok(true)
}

/// On `/new`, found `name` and return the new workspace's path, its id's.
/// Where the account's plan allows no other, the account moves to a paid
/// one first.
async fn new_workspace(page: &Page<'_>, name: &str) -> Result<String> {
    for paid in [false, true] {
        page.eval("window.e2eFoundingForm = document").await?;
        submit_name(page, name).await?;
        page.wait_for(
            "window.e2eFoundingForm !== document && (location.pathname !== '/new' || !!document.querySelector('[data-slot=side-panel] [role=alert]'))",
            "the new workspace, or its refusal",
        )
        .await?;
        if page.path().await? != "/new" {
            break;
        }
        if paid || !pay_for_a_plan(page).await? {
            bail!("the workspace form refused the founding");
        }
        page.goto(&at("/new")).await?;
    }
    let path = page.path().await?;
    ensure!(
        page.found()? && is_workspace_path(&path) && page.exists("#workspace-menu").await?,
        "founding did not open a workspace at its id"
    );
    Ok(path)
}

/// Ada, signed in on Acme, which most scenarios share, and its path. Either
/// name finds it, since `roles_and_settings` renames it; it is founded first
/// if missing.
async fn acme(page: &Page<'_>) -> Result<String> {
    visit(page, ADA, "/settings/workspaces").await?;
    let Some(path) = workspace_named(page, &["Acme Inc.", "Acme Corp"]).await? else {
        return scenario_workspace(page, "Acme Inc.").await;
    };
    page.goto(&at(&path)).await?;
    ensure!(page.found()?, "Acme, as listed, should open");
    Ok(path)
}

/// Grace, signed in on `grace`, a member of Acme, at `acme`: if she is not
/// one yet, Ada invites her from `ada`, which `acme()` signed in.
async fn grace_in_acme(ada: &Page<'_>, grace: &Page<'_>, acme: &str) -> Result<()> {
    visit(grace, GRACE, acme).await?;
    if grace.found()? {
        return Ok(());
    }
    ada.goto(&at(&format!("{acme}/members"))).await?;
    let link = invite_link(ada).await?;
    grace.goto(&link).await?;
    grace.click_button("Accept and join").await?;
    wait_path(grace, acme).await
}

// ── scenarios ───────────────────────────────────────────────────────────────

/// Sign Ada up, and return the path of the workspace it opens: the one made
/// with her account.
async fn sign_up(page: &Page<'_>) -> Result<String> {
    page.goto(&at("/auth/signup")).await?;
    ensure!(
        at_provider(page).await?,
        "sign-up should go to the identity provider"
    );
    sign_in(page, ADA).await?;
    ensure!(
        on_own_default(page).await?,
        "sign-up should open the workspace made with the account"
    );
    ensure!(
        !page
            .string("document.cookie")
            .await?
            .contains("telmoni_session"),
        "the session cookie must be HttpOnly"
    );
    ensure!(
        page.exists("button[aria-label=\"Account: Ada Lovelace\"]")
            .await?,
        "the account menu should name the signed-in person"
    );
    page.path().await
}

/// Whether the page shown is the 404 page.
async fn not_found(page: &Page<'_>) -> Result<bool> {
    Ok(!page.found()? && page.text().await?.contains("Not found"))
}

/// A workspace named `name`, founded through `/new` by whoever is signed in
/// on `page`, and its path.
async fn scenario_workspace(page: &Page<'_>, name: &str) -> Result<String> {
    page.goto(&at("/new")).await?;
    new_workspace(page, name).await
}

/// Use the same local device approval and uploads as a machine. The temporary
/// CLI session ends before either member inspects the result.
async fn share_from_machine(page: &Page<'_>, workspace: &str) -> Result<()> {
    page.goto(&at("/device")).await?;
    let started = page
        .eval("fetch('/cli/v1/device', {method:'POST', credentials:'omit'}).then(r => r.json())")
        .await?;
    let Some(code) = started["user_code"].as_str() else {
        bail!("local device sign-in did not start");
    };
    page.fill("input[name=code]", code).await?;
    page.click_button("Continue").await?;
    page.wait_for_element("[data-user-code]", "the requested code")
        .await?;
    ensure!(
        page.string("document.querySelector('[data-user-code]').textContent.trim()")
            .await?
            == code,
        "the sign-in request matches the local machine"
    );
    page.click_button("Sign in the CLI").await?;
    page.wait_for(
        "document.body.innerText.includes('Approved:')",
        "the sign-in approval",
    )
    .await?;
    let uploaded = page
        .is(&format!(
            r#"(async () => {{
        const root = '/cli/v1';
        const post = (path, body, headers = {{}}) => fetch(root + path, {{
            method: 'POST', credentials: 'omit', redirect: 'error',
            headers: {{'Content-Type': 'application/json', ...headers}},
            body: JSON.stringify(body)
        }});
        const reply = await post('/token', {{device_code: {device}}});
        if (!reply.ok) return false;
        const session = await reply.json();
        const headers = {{Authorization: 'Bearer ' + session.access_token}};
        const workspace = {workspace};
        try {{
            const memory = await post(workspace + '/memories', {{
                id: crypto.randomUUID(), change: crypto.randomUUID(), base: 0,
                audience: 'personal', memory: {{
                    fact: 'Private formatting preference', kind: 'preference',
                    scope: {{in:'project', repository:'example/app'}},
                    state:'active', source:{{by:'developer'}}
                }}
            }}, headers);
            const record = await post(workspace + '/evaluations', {{
                id: crypto.randomUUID(), label: 'Shared build check', kind: 'build',
                repository: 'example/app', new_release: false, blind: true,
                runs: [{{client:'editor', ended:'finished', kept:true}}]
            }}, headers);
            return memory.ok && record.ok;
        }} finally {{
            await post('/logout', undefined, headers);
        }}
    }})()"#,
            device = started["device_code"],
            workspace = json!(workspace)
        ))
        .await?;
    ensure!(uploaded, "the machine shared a memory and an evaluation");
    Ok(())
}

/// A direct visit as a second member sees the shared record and no private
/// memory. An invalid edit leaves the author's saved version alone.
async fn memory_and_evaluations(browser: &Browser, ada: &Page<'_>) -> Result<()> {
    let workspace = acme(ada).await?;
    let grace = browser.new_page().await?;
    grace_in_acme(ada, &grace, &workspace).await?;
    let memory = at(&format!("{workspace}/memory"));
    let evaluations = at(&format!("{workspace}/evaluations"));
    for page in [ada, &grace] {
        page.goto(&memory).await?;
        ensure!(page.text().await?.contains("No memories yet."));
        page.goto(&evaluations).await?;
        ensure!(page.text().await?.contains("No evaluations yet."));
    }
    share_from_machine(ada, &workspace).await?;
    for page in [ada, &grace] {
        page.goto(&evaluations).await?;
        ensure!(page.text().await?.contains("Shared build check"));
        page.goto(&memory).await?;
    }
    ensure!(grace.text().await?.contains("No memories yet."));
    ensure!(
        !grace
            .is("document.body.innerHTML.includes('Private formatting preference')")
            .await?
    );
    ensure!(ada.text().await?.contains("Private formatting preference"));
    ada.click("[data-memory] summary").await?;
    ada.fill("[data-memory] input[name=fact]", "   ").await?;
    ada.click_button_in("document.querySelector('[data-memory]')", "Save")
        .await?;
    ada.wait_for_element("[data-memory] [role=alert]", "the refused edit")
        .await?;
    ada.goto(&memory).await?;
    ensure!(ada.text().await?.contains("Private formatting preference"));
    Ok(())
}

/// Run only where the plan an account starts on covers the workspace made
/// with it and no other (`E2E_EXTRA=paid_workspaces`), on payment pages as
/// `billing` describes: another is refused, with nothing made, until the
/// account moves to a paid plan, and a payment page left unpaid moves
/// nothing; then it is founded at once, and the account is not deleted while
/// it is still paid for.
/// Needs: Ada not signed up yet (it runs first).
async fn paid_workspaces(_: &Browser, page: &Page<'_>) -> Result<()> {
    let own = sign_up(page).await?;
    page.goto(&at("/settings/billing")).await?;
    let first_plan = page.string(CURRENT_PLAN).await?;
    ensure!(!first_plan.is_empty(), "the account has a current plan");
    // On the plan it starts on, another workspace is refused in place.
    page.goto(&at("/new")).await?;
    submit_name(page, "Additional").await?;
    page.wait_for_element("[data-slot=side-panel] [role=alert]", "the plan's refusal")
        .await?;
    ensure!(
        page.path().await? == "/new" && page.is(&owned(1)).await?,
        "nothing exists beyond what the plan covers"
    );
    // A payment page left unpaid changes nothing.
    page.goto(&at("/settings/billing")).await?;
    let other = page
        .string("document.querySelector('[data-plan]:has(form)')?.dataset.plan ?? ''")
        .await?;
    ask_for_plan(page, &other, "#back").await?;
    ensure!(
        page.string(CURRENT_PLAN).await? == first_plan && page.is(&owned(1)).await?,
        "leaving the payment page keeps the plan, and founds nothing"
    );
    // Paid for, the account founds it at once.
    ensure!(
        pay_for_a_plan(page).await?,
        "the account moves to a paid plan"
    );
    page.goto(&at("/new")).await?;
    submit_name(page, "Additional").await?;
    page.wait_for(
        "location.pathname.startsWith('/workspaces/')",
        "the workspace paid for",
    )
    .await?;
    let additional = page.path().await?;
    ensure!(
        is_workspace_path(&additional) && additional != own,
        "the workspace paid for opens, at its own id"
    );
    // It takes a write at once.
    page.goto(&at(&format!("{additional}/members"))).await?;
    invite_link(page).await?;
    page.goto(&at(&format!("{own}/settings"))).await?;
    ensure!(
        !page.text().await?.contains("Delete workspace"),
        "the workspace made with the account is not deleted on its own"
    );
    page.goto(&at("/settings/privacy")).await?;
    let code = deletion_code(page).await?;
    ensure!(
        page.text().await?.contains("You own these workspaces"),
        "the account deletion names the workspaces that go with it"
    );
    // Every box is required: all filled, the first with the word alone.
    for (i, (field, phrase)) in phrase_boxes(page).await?.into_iter().enumerate() {
        let typed = if i == 0 { "delete" } else { phrase.as_str() };
        page.fill(&format!("input[name=\"{field}\"]"), typed)
            .await?;
    }
    type_code(page, code.as_deref()).await?;
    page.click_button("Delete account").await?;
    page.wait_for(
        "document.body.innerText.includes('with your account.')",
        "the account confirmation refusal",
    )
    .await?;
    ensure!(
        page.is(&owned(2)).await?,
        "a refused account deletion leaves both workspaces"
    );
    // Every phrase right, the plan still paid for refuses it.
    for (field, phrase) in phrase_boxes(page).await? {
        page.fill(&format!("input[name=\"{field}\"]"), &phrase)
            .await?;
    }
    type_code(page, code.as_deref()).await?;
    page.click_button("Delete account").await?;
    page.wait_for(
        "[...document.querySelectorAll('[role=alert]')].some(e => e.innerText.trim() && !e.innerText.includes('with your account.'))",
        "the deployment's refusal",
    )
    .await?;
    ensure!(
        page.path().await? == "/settings/privacy" && page.is(&owned(2)).await?,
        "an account still paid for is not deleted"
    );
    Ok(())
}

/// Ada signs up and founds Acme.
/// Needs: no Acme yet (it is the first to found it).
async fn sign_in_and_create(_: &Browser, page: &Page<'_>) -> Result<()> {
    let own = sign_up(page).await?;

    let acme = scenario_workspace(page, "Acme Inc.").await?;
    ensure!(
        page.text().await?.contains("Acme Inc."),
        "the workspace's page, its name in the switcher"
    );
    ensure!(
        role_in_switcher(page, &acme).await? == "owner",
        "its owner, as the switcher says"
    );

    page.goto(&at(&format!("{acme}/members"))).await?;
    open_invite(page).await?;
    ensure!(
        page.is("location.search === '?create=invite'").await?,
        "the panel opens in place, its address saying so"
    );
    page.eval("document.querySelector('[data-slot=side-panel] input[name=email]').focus()")
        .await?;
    page.press("Escape").await?;
    page.wait_for(
        "!document.querySelector('[data-slot=side-panel]') && location.search === ''",
        "Escape to close the panel",
    )
    .await?;

    page.goto(&at("/")).await?;
    ensure!(
        page.path().await? == own,
        "signed in, / returns to the workspace made with the account"
    );
    Ok(())
}

async fn validation(_: &Browser, page: &Page<'_>) -> Result<()> {
    visit_as(page, ADA, "/new").await?;
    page.eval("document.querySelector('input[name=name]').removeAttribute('required')")
        .await?;
    submit_name(page, "   ").await?;
    page.wait_for_element("[role=alert]", "an error message")
        .await?;
    ensure!(
        page.text().await?.contains("Give it a name."),
        "the message says what is wrong"
    );
    ensure!(page.path().await? == "/new", "a refused form stays put");
    Ok(())
}

async fn sign_out(_: &Browser, page: &Page<'_>) -> Result<()> {
    let acme = acme(page).await?;
    page.click("button[popovertarget=account-menu]").await?;
    page.click_button("Sign out").await?;
    wait_path(page, "/").await?;
    page.goto(&at(&acme)).await?;
    ensure!(
        at_provider(page).await?,
        "after sign-out the workspace needs a sign-in again"
    );
    Ok(())
}

/// Needs: Grace not in Acme yet (it runs before `invite_and_join`).
async fn stranger(browser: &Browser, page: &Page<'_>) -> Result<()> {
    let ada = browser.new_page().await?;
    let acme = acme(&ada).await?;
    visit_as(page, GRACE, &acme).await?;
    let text = page.text().await?;
    ensure!(
        !page.found()? && page.path().await? == acme && text.contains("Not found"),
        "a stranger sees Not found"
    );
    // Whichever name Acme has by now.
    ensure!(!text.contains("Acme"), "and nothing of the workspace");
    page.goto(&at(&format!("{acme}/members"))).await?;
    ensure!(not_found(page).await?, "nor of its members");
    page.goto(&at("/")).await?;
    ensure!(
        on_own_default(page).await?,
        "a stranger opens the workspace made with their own account"
    );
    Ok(())
}

/// Needs: Grace not in Acme yet, and it still named Acme Inc. (it runs
/// before `roles_and_settings` renames it).
async fn invite_and_join(browser: &Browser, ada: &Page<'_>) -> Result<()> {
    let acme = acme(ada).await?;
    let members = format!("{acme}/members");
    ada.goto(&at(&members)).await?;
    let text = ada.text().await?;
    ensure!(
        text.contains("Ada Lovelace (you)"),
        "the owner is listed, marked as you"
    );
    ensure!(
        !text.contains("Invite people") && !ada.exists("[data-slot=side-panel]").await?,
        "invitations are made in a panel, closed until asked, not in a card"
    );
    let link = invite_link(ada).await?;
    ensure!(
        link.starts_with(&at("/invite/")),
        "the invitation should supply a full link to copy"
    );
    ada.goto(&at(&members)).await?;
    ensure!(
        ada.text().await?.contains("Open invitation, as member"),
        "the open invitation is listed"
    );

    // Grace, in her own browser context, opens the link.
    let grace = browser.new_page().await?;
    grace.goto(&link).await?;
    sign_in(&grace, GRACE).await?;
    ensure!(
        grace.path().await?.starts_with("/invite/"),
        "sign-in returns to the invitation"
    );
    ensure!(
        grace
            .text()
            .await?
            .contains("invited to join Acme Inc. as member"),
        "the invitation says what it offers"
    );
    grace.click_button("Accept and join").await?;
    wait_path(&grace, &acme).await?;
    ensure!(
        role_in_switcher(&grace, &acme).await? == "member",
        "Grace joined as a member"
    );
    // Ada's own rail has the link, so its absence from Grace's means something.
    let audit_log = format!("#console-sidebar a[href='{acme}/audit-log']");
    ensure!(
        grace
            .exists(&format!("#console-sidebar a[href='{members}']"))
            .await?
            && ada.exists(&audit_log).await?
            && !grace.exists(&audit_log).await?,
        "a member's rail has the members, and no audit log"
    );
    let own = home(&grace).await?;
    ensure!(
        grace
            .exists(&format!("#workspace-menu a[href=\"{own}\"]"))
            .await?
            && grace
                .exists(&format!("#workspace-menu a[href=\"{acme}\"]"))
                .await?,
        "the switcher includes both owned and joined workspaces"
    );

    // The link is spent.
    grace.goto(&link).await?;
    ensure!(
        grace.text().await?.contains("already belong"),
        "a used link says so"
    );
    ada.goto(&at(&members)).await?;
    let text = ada.text().await?;
    ensure!(
        text.contains("Grace Hopper") && !text.contains("Open invitation"),
        "Grace is listed and the invitation is gone"
    );
    Ok(())
}

/// Needs: Grace starts as a member with no unread notifications.
async fn roles_and_settings(browser: &Browser, ada: &Page<'_>) -> Result<()> {
    let acme = acme(ada).await?;
    let grace = browser.new_page().await?;
    grace_in_acme(ada, &grace, &acme).await?;
    ada.goto(&at(&format!("{acme}/members"))).await?;
    let row = member_row(GRACE);
    ensure!(
        ada.is(&format!("{row} !== null")).await?,
        "the members list should contain the invited person"
    );
    ada.eval(&format!(
        "{row}.querySelector('select[name=role]').value = 'admin'"
    ))
    .await?;
    ada.click_button_in(&row, "Save").await?;
    // The page comes back from the server, saying so, with the role saved.
    ada.wait_for(
        "[...document.querySelectorAll('[data-toast]')].some(e => e.textContent.includes('Role changed.') && getComputedStyle(e).visibility !== 'hidden' && Number(getComputedStyle(e).opacity) > 0.5)",
        "the role-change confirmation",
    )
    .await?;
    ensure!(
        ada.is(&format!(
            "{row}.querySelector('select[name=role]').value === 'admin'"
        ))
        .await?,
        "the new role shows"
    );
    // The bell refreshes every fifteen seconds, without navigating or reloading.
    grace
        .wait_until(
            "document.querySelector('[data-inbox-count]')?.textContent.trim() === '1'",
            "the bell to count the role change",
            Duration::from_secs(25),
        )
        .await?;
    grace.click("a[title=Notifications]").await?;
    grace
        .wait_for(
            "document.body.textContent.includes('Your role in')",
            "the role notification",
        )
        .await?;
    grace.click_button("Dismiss").await?;
    grace.wait_for("!document.querySelector('[data-inbox-count]') && !document.body.textContent.includes('Your role in')", "the dismissed notification").await?;
    grace.goto(&at(&format!("{acme}/settings"))).await?;
    ensure!(
        grace.text().await?.contains("Name"),
        "an admin reaches the settings"
    );
    submit_name(&grace, "Acme Corp").await?;
    wait_saved(&grace).await?;
    grace.goto(&at(&acme)).await?;
    ensure!(
        grace.text().await?.contains("Acme Corp"),
        "the same ID opens the renamed workspace"
    );

    ada.goto(&at(&format!("{acme}/audit-log"))).await?;
    // A deployment whose plan leaves the log out says so, and offers the
    // owner the way to one that has it.
    if ada.exists("[data-slot=not-included]").await? {
        ensure!(
            ada.exists("[data-slot=not-included] a[href=\"/settings/billing\"]")
                .await?,
            "an audit log off the plan points the owner to billing"
        );
    } else {
        ensure!(
            ada.text().await?.contains("Changed the role of"),
            "the audit log records the role change"
        );
    }
    Ok(())
}

/// A long right-to-left name must leave both the ID and the confirmation usable on a phone.
async fn check_long_workspace_name(page: &Page<'_>, path: &str, open: &str) -> Result<()> {
    let name = "אב".repeat(40);
    submit_name(page, &name).await?;
    wait_saved(page).await?;
    page.viewport(390, 844).await?;
    page.goto(&at("/settings/workspaces")).await?;
    let row = format!("li[data-workspace]:has(a[href='{path}'])");
    let listed = page.eval(&format!(
        "(() => {{
            const row = document.querySelector({});
            const id = row.querySelector('code');
            return [row.querySelector('a > bdi').textContent, id.textContent.trim(), id.scrollWidth <= id.clientWidth];
        }})()",
        json!(row)
    )).await?;
    ensure!(
        listed == json!([name, path.trim_start_matches("/workspaces/"), true]),
        "the full workspace ID is readable beside a long name on a narrow screen"
    );
    page.goto(&at(&format!("{path}/settings"))).await?;
    ensure!(
        page.string(
            "document.querySelector('button[popovertarget=workspace-menu] bdi')?.textContent ?? ''"
        )
        .await?
            == name,
        "the switcher isolates the workspace name"
    );
    page.eval(&format!("document.querySelector({}).focus()", json!(open)))
        .await?;
    page.press("Enter").await?;
    page.wait_for_element(
        "#delete-workspace-dialog:modal",
        "the keyboard-opened confirmation",
    )
    .await?;
    ensure!(
        page.is("(() => {
            const dialog = document.getElementById('delete-workspace-dialog');
            return document.activeElement?.id === 'delete-workspace-confirm' && dialog.scrollWidth <= dialog.clientWidth;
        })()").await?,
        "the confirmation takes focus and fits the long name"
    );
    ensure!(
        page.string("document.querySelector('#delete-workspace-confirm').dataset.phrase")
            .await?
            == format!("delete {name}"),
        "the phrase preserves the name"
    );
    page.press("Escape").await?;
    page.wait_for(
        &format!("!document.querySelector('#delete-workspace-dialog').open && document.activeElement.matches({})", json!(open)),
        "Escape to return focus to Delete workspace",
    ).await?;
    page.viewport(1280, 800).await?;
    submit_name(page, "Scratch Lab").await?;
    wait_saved(page).await
}

/// A workspace says whose it is, and its owner deletes it by typing delete
/// and its name; the one made with the account has no such button, and is
/// renamed like any other.
async fn workspace_settings(_: &Browser, ada: &Page<'_>) -> Result<()> {
    const DIALOG: &str = "#delete-workspace-dialog";
    const OPEN: &str = "button[commandfor='delete-workspace-dialog'][command='show-modal']";
    acme(ada).await?;
    let own = home(ada).await?;
    let scratch = scenario_workspace(ada, "Scratch Lab").await?;
    let text = ada.text().await?;
    ensure!(
        text.contains("Owner") && text.contains("Ada Lovelace"),
        "the workspace says whose it is"
    );
    let settings = format!("{scratch}/settings");
    ada.click(&format!("a[href='{settings}']")).await?;
    wait_path(ada, &settings).await?;

    ada.click(OPEN).await?;
    ada.wait_for_element(&format!("{DIALOG}:modal"), "the delete confirmation")
        .await?;
    ada.click(&format!("{DIALOG} button[command='close']"))
        .await?;
    ada.wait_for(
        &format!("!document.querySelector('{DIALOG}').open"),
        "cancelled deletion",
    )
    .await?;
    wait_path(ada, &settings).await?;
    check_long_workspace_name(ada, &scratch, OPEN).await?;
    ada.click(OPEN).await?;
    let phrase = ada
        .string("document.querySelector('#delete-workspace-confirm')?.dataset.phrase ?? ''")
        .await?;
    ensure!(
        phrase == "delete Scratch Lab",
        "the confirmation asks for delete and the workspace's name"
    );
    ada.type_into("#delete-workspace-confirm", "wrong").await?;
    ada.click(&format!("{DIALOG} button[type=submit]")).await?;
    ada.wait_for_element("[role=alert]", "the refusal").await?;
    ada.wait_for_element(
        &format!("{DIALOG}:modal"),
        "the refused confirmation stays open",
    )
    .await?;
    // Running text sets the phrase apart, between U+2068 and U+2069.
    ensure!(
        ada.string(&format!(
            "document.querySelector('{DIALOG} [role=alert]')?.textContent ?? ''"
        ))
        .await?
        .contains(&format!("Type \u{2068}{phrase}\u{2069} to confirm.")),
        "a wrong confirmation is refused, with the phrase to type"
    );
    ada.fill("#delete-workspace-confirm", &phrase).await?;
    ada.click(&format!("{DIALOG} button[type=submit]")).await?;
    wait_path(ada, &own).await?;
    ada.goto(&at(&scratch)).await?;
    ensure!(not_found(ada).await?, "the workspace is gone");
    let own_settings = format!("{own}/settings");
    ada.goto(&at(&own_settings)).await?;
    ensure!(
        !ada.exists(OPEN).await? && ada.text().await?.contains("deleted with your account"),
        "the workspace made with the account is deleted only with it"
    );
    submit_name(ada, "Ada's").await?;
    wait_saved(ada).await?;
    ensure!(
        ada.path().await? == own_settings && ada.text().await?.contains("Ada's"),
        "its new name shows, at the same URL"
    );
    Ok(())
}

/// Needs: Grace has an account of her own, with its workspace.
async fn leave_and_delete(browser: &Browser, ada: &Page<'_>) -> Result<()> {
    // Grace leaves Acme, from her own row.
    let acme = acme(ada).await?;
    let grace = browser.new_page().await?;
    grace_in_acme(ada, &grace, &acme).await?;
    let members = format!("{acme}/members");
    grace.goto(&at(&members)).await?;
    grace.click_button_in(&member_row(GRACE), "Leave").await?;
    confirm(&grace).await?;
    grace
        .wait_for(
            &format!("location.pathname !== {}", json!(members)),
            "home after leaving",
        )
        .await?;
    grace.goto(&at(&acme)).await?;
    ensure!(
        not_found(&grace).await?,
        "after leaving, the workspace is gone from view"
    );

    // Grace's own workspace, with an invitation open in it. Deleting her
    // account deletes both and signs her out.
    let own = format!("{}/members", home(&grace).await?);
    grace.goto(&at(&own)).await?;
    invite_link(&grace).await?;
    grace.goto(&at("/settings/privacy")).await?;
    let code = deletion_code(&grace).await?;
    ensure!(
        grace.text().await?.contains("You own these workspaces"),
        "the account deletion names what goes with it"
    );
    delete_account(&grace, code.as_deref()).await?;
    // Signing in again makes a new account: the old workspace and its invitation are gone.
    visit_as(&grace, GRACE, &own).await?;
    ensure!(
        not_found(&grace).await?,
        "the old workspace went with the account"
    );
    grace
        .goto(&at(&format!("{}/members", home(&grace).await?)))
        .await?;
    ensure!(
        !grace.text().await?.contains("Pending invitations"),
        "the new account's workspace has no invitations"
    );
    Ok(())
}

/// Run only against a deployment that caps the workspaces an account owns
/// (`E2E_EXTRA=plan_limit`), shown by the usage page's meter: they are made
/// up to the cap, and one more is refused, with nothing made.
/// Needs: Grace owns fewer than the cap.
async fn plan_limit(_: &Browser, page: &Page<'_>) -> Result<()> {
    const METER: &str = "document.querySelector('[role=meter][aria-label=\"Workspaces you own\"]')";
    visit_as(page, GRACE, "/settings/workspaces").await?;
    let usage = format!("{}/usage", home(page).await?);
    page.goto(&at(&usage)).await?;
    ensure!(
        page.is(&format!("{METER} !== null")).await?,
        "the usage page shows the cap on workspaces"
    );
    let used: usize = page
        .string(&format!("{METER}.getAttribute('aria-valuenow')"))
        .await?
        .parse()?;
    let cap: usize = page
        .string(&format!("{METER}.getAttribute('aria-valuemax')"))
        .await?
        .parse()?;
    for n in used + 1..=cap {
        scenario_workspace(page, &format!("Capped {n}")).await?;
    }
    page.goto(&at("/new")).await?;
    submit_name(page, "One too many").await?;
    page.wait_for_element(
        "[data-slot=side-panel] [role=alert]",
        "the cap's refusal, in the panel",
    )
    .await?;
    ensure!(page.path().await? == "/new", "and nothing was made");
    page.goto(&at(&usage)).await?;
    ensure!(
        page.string(&format!("{METER}.getAttribute('aria-valuenow')"))
            .await?
            == cap.to_string(),
        "the account stays at its cap"
    );
    Ok(())
}

/// Run only against a deployment that takes payments (`E2E_EXTRA=billing`),
/// whose payment pages are on their own origin with `#pay` (pay), `#confirm`
/// (confirm a change) and `#back` (leave without paying): a new account pays
/// for the first other plan, then moves to the last other one, and each comes
/// back current; then it asks for the plan it started on, which ends the
/// payments on a payment page with `#confirm`, and the account is deleted.
/// Needs: Grace's account is new, so its starting plan is unpaid and offers
/// both payment steps.
async fn billing(_: &Browser, page: &Page<'_>) -> Result<()> {
    visit_as(page, GRACE, "/settings/billing").await?;
    let starting = page.string(CURRENT_PLAN).await?;
    ensure!(!starting.is_empty(), "one plan is current");
    // A plan card with a form is one the account is not on.
    for (step, pick, button) in [(1, "at(0)", "#pay"), (2, "at(-1)", "#confirm")] {
        let wanted = page
            .string(&format!(
                "[...document.querySelectorAll('[data-plan]:has(form)')].{pick}?.dataset.plan ?? ''"
            ))
            .await?;
        ensure!(!wanted.is_empty(), "move {step}: a plan to move to");
        move_to_plan(page, &wanted, button).await?;
    }
    ensure!(
        page.text().await?.contains("Manage billing"),
        "a paying account has billing to manage"
    );
    // Its payments ended as a person ends them, back to the unpaid plan
    // when the period is out; then the account is deleted, and its
    // workspace with it.
    ask_for_plan(page, &starting, "#confirm").await?;
    page.goto(&at("/settings/privacy")).await?;
    let code = deletion_code(page).await?;
    delete_account(page, code.as_deref()).await?;
    Ok(())
}

/// The theme and corner switches change the page in place, with no reload,
/// and the choice holds on the next page and at the identity provider.
async fn preferences(_: &Browser, page: &Page<'_>) -> Result<()> {
    page.goto(&at("/")).await?;
    // A marker that a reload would wipe.
    page.eval("window.stillHere = true").await?;
    page.click("button[title='Sharp corners']").await?;
    page.click("button[title='Dark theme']").await?;
    page.wait_for(SHARP_AND_DARK, "sharp corners and the dark theme")
        .await?;
    ensure!(
        page.is("window.stillHere === true").await?,
        "switching reloaded the page"
    );
    ensure!(
        page.is(
            "document.querySelector(\"button[title='Sharp corners']\").getAttribute('aria-pressed') === 'true'"
        )
        .await?,
        "the pressed segment shows it"
    );
    page.wait_for(
        "document.cookie.includes('telmoni_corners=sharp') && document.cookie.includes('telmoni_theme=dark')",
        "the choices saved",
    )
    .await?;

    page.goto(&at("/")).await?;
    ensure!(
        page.is(SHARP_AND_DARK).await?,
        "the server renders the saved choices"
    );

    // A provider on the app's host (the local Dex, on another port) gets the
    // same cookies and matches; one elsewhere has its own look.
    page.goto(&at("/new")).await?;
    wait_for_provider(page).await?;
    let same_host = page
        .is(&format!(
            "location.hostname === new URL({}).hostname",
            json!(BASE.as_str())
        ))
        .await?;
    if same_host {
        ensure!(
            page.is(SHARP_AND_DARK).await?,
            "the provider's page follows the switches"
        );
    }
    Ok(())
}

/// The keys: Ctrl K searches, `g` and a letter opens a rail row, `?` lists
/// them.
async fn keys_and_search(_: &Browser, page: &Page<'_>) -> Result<()> {
    let acme = acme(page).await?;
    page.press_with("k", CTRL).await?;
    page.wait_for_element("#search:popover-open", "search to open")
        .await?;
    page.type_into("#search-input", "members").await?;
    page.eval("document.querySelector('#search-input').dispatchEvent(new Event('input', { bubbles: true }))")
        .await?;
    page.press("Enter").await?;
    wait_path(page, &format!("{acme}/members")).await?;

    page.eval("document.activeElement?.blur()").await?;
    page.press("g").await?;
    page.press("o").await?;
    wait_path(page, &acme).await?;

    page.press("?").await?;
    page.wait_for_element("#shortcuts:popover-open", "the shortcuts list")
        .await
}

/// Run wherever a mail transport is set up (`E2E_EXTRA=invite_by_mail`): an
/// invitation to an address says it was sent, by the address as stored, and
/// can be revoked. Needs: no earlier invitation in the revoke list.
async fn invite_by_mail(_: &Browser, ada: &Page<'_>) -> Result<()> {
    let members = format!("{}/members", acme(ada).await?);
    ada.goto(&at(&members)).await?;
    open_invite(ada).await?;
    ada.type_into("input[name=email]", "Lin@Example.com")
        .await?;
    ada.click_button("Invite").await?;
    ada.wait_for(
        "document.body.innerText.includes('Sent to lin@example.com')",
        "the invitation mailed",
    )
    .await?;
    ada.goto(&at(&members)).await?;
    confirm_with(ada, "Revoke").await?;
    ada.wait_for(
        "!document.body.innerText.includes('lin@example.com')",
        "the invitation revoked",
    )
    .await
}

/// Run where mail is caught (`E2E_EXTRA=mail_invite`, at `E2E_MAIL_URL`):
/// an invitation mailed to an address, and accepted from that person's
/// notifications rather than its link. Needs: the recipient has no earlier
/// invitation waiting.
async fn mail_invite(browser: &Browser, ada: &Page<'_>) -> Result<()> {
    const LATEST: &str = "JSON.parse(document.body.innerText).messages[0]?.ID ?? ''";
    let search = mail_search("subject%3A%22Join%20Mail%20Lab%22%20to%3Agrace%40example.com");
    let inbox = browser.new_page().await?;
    inbox.goto(&search).await?;
    let previous = inbox.string(LATEST).await?;
    visit_as(ada, ADA, "/new").await?;
    let lab = new_workspace(ada, "Mail Lab").await?;
    ada.goto(&at(&format!("{lab}/members"))).await?;
    open_invite(ada).await?;
    ada.type_into("input[name=email]", GRACE).await?;
    ada.click_button("Invite").await?;
    ada.wait_for(
        "document.body.innerText.includes('Sent to grace@example.com')",
        "the invitation mailed",
    )
    .await?;

    inbox.goto(&search).await?;
    let delivered = inbox.string(LATEST).await?;
    ensure!(
        !delivered.is_empty() && delivered != previous && inbox.text().await?.contains(GRACE),
        "the caught mail should include a new invitation for the recipient"
    );

    let grace = browser.new_page().await?;
    visit_as(&grace, GRACE, "/settings/notifications").await?;
    ensure!(
        grace.text().await?.contains("Mail Lab"),
        "the invitation waits in her account"
    );
    grace
        .click("form:has(input[value=accept_invite]) button[type=submit]")
        .await?;
    wait_path(&grace, &lab).await
}

/// Links within the console open in place: the document stays, so the
/// browser shows no reload, and the address and history follow.
async fn in_place(_: &Browser, page: &Page<'_>) -> Result<()> {
    let acme = acme(page).await?;
    let members = format!("{acme}/members");
    page.eval("window.stillHere = true").await?;
    page.click(&format!("#console-sidebar a[href='{members}']"))
        .await?;
    wait_path(page, &members).await?;
    page.wait_for(
        &format!(
            "document.querySelector('#console-sidebar a[aria-current=page]')?.getAttribute('href') === {}",
            json!(members)
        ),
        "the rail to mark Members",
    )
    .await?;
    page.click(&format!("#console-sidebar a[href='{acme}']"))
        .await?;
    wait_path(page, &acme).await?;
    ensure!(
        page.is("window.stillHere === true").await?,
        "following a link reloaded the page"
    );
    page.eval("history.back()").await?;
    wait_path(page, &members).await?;
    // History changes the address before the restored page is on screen.
    page.wait_for_element(
        &format!("#console-sidebar a[aria-current=page][href='{members}']"),
        "the restored Members page",
    )
    .await?;

    // Restore the defaults for later scenarios, from the account menu's
    // Appearance submenu, which pointing at its row opens.
    for (corners, theme, classes) in [
        ("sharp", "dark", SHARP_AND_DARK),
        (
            "rounded",
            "light",
            "!document.documentElement.classList.contains('theme-sharp') && !document.documentElement.classList.contains('dark')",
        ),
    ] {
        // Move the pointer back to the trigger so each visit enters the Appearance row.
        page.press_on("button[popovertarget=account-menu]").await?;
        page.hover("button[popovertarget=appearance-menu]").await?;
        page.wait_for_element("#appearance-menu:popover-open", "the appearance submenu")
            .await?;
        ensure!(
            page.is(SUBMENU_FLUSH).await?,
            "the appearance submenu should sit against the account menu, their bottoms level"
        );
        for (field, value) in [("corners", corners), ("theme", theme)] {
            page.click(&format!(
                "#appearance-menu button[name={field}][value={value}]"
            ))
            .await?;
        }
        page.wait_for(classes, &format!("{corners} corners and the {theme} theme"))
            .await?;
        ensure!(
            page.is("window.stillHere === true").await?,
            "switching from the account menu reloaded the page"
        );
        for (field, value) in [("corners", corners), ("theme", theme)] {
            ensure!(
                page.exists(&format!(
                    "#appearance-menu button[name={field}][value={value}][aria-pressed=true]"
                ))
                .await?,
                "{value} {field} should be ticked in the account menu"
            );
        }
        page.eval("document.getElementById('account-menu').hidePopover()")
            .await?;
    }
    Ok(())
}

/// Script: a promise kept once the fonts are in and the motion playing now
/// (a panel sliding in, a toast arriving) has played, a second at most: a
/// loop never ends, and one still in its delay (the session warning) waits
/// for days.
const AT_REST: &str = "Promise.all([document.fonts.ready, ...document.getAnimations().filter(a => a.playState === 'running' && a.effect?.getComputedTiming().progress !== null).map(a => Promise.race([a.finished.catch(() => null), new Promise(done => setTimeout(done, 1000))]))]).then(() => true)";

/// Screenshots of the tour's console pages and menus, for reviewing
/// the layout (`E2E_ONLY=tour`, into `target/e2e/tour/`). Makes its own
/// workspace wherever the deployment still permits a founding.
async fn tour(_: &Browser, page: &Page<'_>) -> Result<()> {
    let shot = async |name: &str| -> Result<()> {
        page.eval(AT_REST).await?;
        page.screenshot(&format!("target/e2e/tour/{name}.png"))
            .await
    };
    page.viewport(1280, 800).await?;
    visit_as(page, ADA, "/new").await?;
    shot("01-new").await?;
    let workspace = new_workspace(page, "Tour Lab").await?;
    shot("02-dashboard").await?;
    page.goto(&at(&workspace)).await?;
    page.click("button[popovertarget=workspace-menu]").await?;
    shot("06-workspace-menu").await?;
    page.click("#workspace-menu a[href$='?create=workspace']")
        .await?;
    page.wait_for_element(
        "[data-slot=side-panel] #workspace-name",
        "the New workspace panel",
    )
    .await?;
    ensure!(
        !page.exists("#workspace-menu:popover-open").await?,
        "the menu closes as its link is followed"
    );
    shot("06b-new-workspace-panel").await?;
    page.goto(&at(&format!("{workspace}/members"))).await?;
    shot("08-members").await?;
    page.goto(&at(&format!("{workspace}/members?create=invite")))
        .await?;
    shot("08b-invite-panel").await?;
    page.press_on("#invite-role").await?;
    shot("08c-invite-role-list").await?;
    page.goto(&at(&format!("{workspace}/settings"))).await?;
    shot("09-settings").await?;
    page.goto(&at(&format!("{workspace}/audit-log"))).await?;
    shot("09b-audit-log").await?;
    page.goto(&at(&format!("{workspace}/usage"))).await?;
    shot("09c-usage").await?;
    for (path, name) in [
        ("/settings/account", "09f-account"),
        ("/settings/notifications", "09g-notifications"),
        ("/settings/preferences", "09h-preferences"),
        ("/settings/privacy", "09i-privacy"),
        ("/docs/members", "09j-docs"),
    ] {
        page.goto(&at(path)).await?;
        shot(name).await?;
    }
    page.goto(&at(&workspace)).await?;
    page.press_with("k", CTRL).await?;
    page.wait_for_element("#search:popover-open", "search")
        .await?;
    shot("09k-search").await?;
    page.press("Escape").await?;
    page.eval("document.activeElement?.blur()").await?;
    page.press("?").await?;
    page.wait_for_element("#shortcuts:popover-open", "the shortcuts list")
        .await?;
    shot("09l-shortcuts").await?;
    page.press("Escape").await?;
    page.goto(&at(&format!("{workspace}/settings"))).await?;
    page.click("button[popovertarget=account-menu]").await?;
    shot("10-account-menu").await?;
    page.hover("button[popovertarget=appearance-menu]").await?;
    page.wait_for_element("#appearance-menu:popover-open", "the appearance submenu")
        .await?;
    shot("10b-appearance-menu").await?;
    page.goto(&at(&workspace)).await?;
    page.click("button[aria-controls=console-sidebar][name=nav]")
        .await?;
    page.wait_for(
        "document.querySelector('[data-collapsed]').dataset.collapsed === 'true'",
        "the rail closed",
    )
    .await?;
    shot("11-collapsed").await?;
    page.click("button[aria-controls=console-sidebar][name=nav]")
        .await?;
    page.goto(&at("/settings/preferences")).await?;
    page.click("button[title='Dark theme']").await?;
    page.goto(&at(&workspace)).await?;
    shot("12-dark").await?;
    // The same list, dark, and then with sharp corners too.
    page.goto(&at(&format!("{workspace}/members?create=invite")))
        .await?;
    page.press_on("#invite-role").await?;
    shot("12b-dark-role-list").await?;
    page.goto(&at("/settings/preferences")).await?;
    page.click("button[title='Sharp corners']").await?;
    page.goto(&at(&format!("{workspace}/members?create=invite")))
        .await?;
    page.press_on("#invite-role").await?;
    shot("12c-dark-sharp-role-list").await?;
    page.goto(&at("/settings/preferences")).await?;
    page.click("button[title='Rounded corners']").await?;
    page.click("button[title='Light theme']").await?;
    page.viewport(390, 844).await?;
    page.goto(&at(&workspace)).await?;
    shot("13-phone").await?;
    page.click("button[aria-label='Open navigation']").await?;
    shot("14-phone-drawer").await?;

    // Its workspace stays, for looking at after the run.
    page.viewport(1280, 800).await?;
    Ok(())
}

/// Run only where the assistant has a model (`E2E_EXTRA=assistant`) that
/// answers `Response <n>`, counting from 1, a chunk at a time and slowly
/// enough to stop, with literal HTML in it and its first source cited `[1]`.
async fn assistant(_: &Browser, page: &Page<'_>) -> Result<()> {
    let members = format!("{}/members", acme(page).await?);
    page.click("[data-assistant-toggle]").await?;
    page.wait_for_element(
        "#assistant:not([hidden]) textarea[name=question]",
        "the assistant's window",
    )
    .await?;
    page.type_into("textarea[name=question]", "Explain workspace sharing.")
        .await?;
    page.click("[data-assistant-send]").await?;
    page.wait_for("!!document.querySelector('[data-assistant-log][data-running=true] [data-assistant-answer]')?.textContent", "a streamed answer").await?;
    // The window stays open on its conversation as the page changes in place.
    page.click(&format!("nav[aria-label=Main] a[href='{members}']"))
        .await?;
    wait_path(page, &members).await?;
    page.wait_for_element(
        "#assistant:not([hidden]) [data-assistant-state=complete]",
        "the background answer after navigation",
    )
    .await?;
    ensure!(
        page.text().await?.contains("Response 1"),
        "reconnecting must not start another model request"
    );
    ensure!(
        page.is("window.injected === undefined").await?,
        "model HTML must remain text"
    );
    ensure!(
        page.text()
            .await?
            .contains("<script>window.injected=true</script>"),
        "model HTML is shown as its text, not stripped"
    );
    ensure!(
        page.is("!document.querySelector('#assistant [data-assistant-answer] script')")
            .await?,
        "no script element is made from model HTML"
    );
    ensure!(
        page.exists("ol[aria-label=Sources] a[href^=\"/docs\"]")
            .await?,
        "the answer links to its documentation sources"
    );
    page.screenshot("target/e2e/assistant.png").await?;
    page.type_into(
        "textarea[name=question]",
        "Start a longer response so I can stop it.",
    )
    .await?;
    page.click("[data-assistant-send]").await?;
    page.wait_for_element("[data-assistant-state=answering]", "the second response")
        .await?;
    // The model numbers what it is asked: a request repeated on reconnecting
    // would make this the third.
    page.wait_for(
        "[...document.querySelectorAll('#assistant [data-assistant-answer]')].some(a => a.textContent.includes('Response 2'))",
        "the second model request's answer",
    )
    .await?;
    page.click("[aria-label='Stop response']").await?;
    page.wait_for_element("[data-assistant-state=stopped]", "a stopped response")
        .await?;
    page.click("#assistant-window [aria-label='Conversation history']")
        .await?;
    page.wait_for_element(
        "#assistant ul[aria-label=Conversations] li",
        "the conversation history",
    )
    .await?;
    page.click("#assistant li button[aria-label='Delete conversation']")
        .await?;
    confirm(page).await?;
    page.wait_for(
        "document.getElementById('assistant').innerText.includes('No conversations yet.')",
        "deleted conversation history",
    )
    .await?;
    Ok(())
}

// ── runner ──────────────────────────────────────────────────────────────────

type Scenario =
    for<'a> fn(&'a Browser, &'a Page<'a>) -> Pin<Box<dyn Future<Output = Result<()>> + 'a>>;

/// When a scenario runs, unless `E2E_ONLY` names its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Runs {
    ByDefault,
    /// Only when `E2E_EXTRA` names it: it needs a particular deployment.
    WhenAsked,
}

macro_rules! scenarios {
    ($($name:ident: $runs:ident),* $(,)?) => {
        [$((stringify!($name), Runs::$runs, (|browser, page| Box::pin($name(browser, page))) as Scenario)),*]
    };
}

#[tokio::main]
async fn main() -> ExitCode {
    // In order: those that need a fresh start (`Needs:`) before those that
    // change what they read.
    let scenarios = scenarios![
        paid_workspaces: WhenAsked,
        sign_in_and_create: ByDefault,
        assistant: WhenAsked,
        validation: ByDefault,
        sign_out: ByDefault,
        preferences: ByDefault,
        stranger: ByDefault,
        invite_and_join: ByDefault,
        memory_and_evaluations: WhenAsked,
        invite_by_mail: WhenAsked,
        keys_and_search: ByDefault,
        roles_and_settings: ByDefault,
        workspace_settings: ByDefault,
        in_place: ByDefault,
        leave_and_delete: ByDefault,
        billing: WhenAsked,
        plan_limit: WhenAsked,
        mail_invite: WhenAsked,
        tour: WhenAsked,
    ];
    let runs: Vec<(&str, Runs)> = scenarios
        .iter()
        .map(|(name, runs, _)| (*name, *runs))
        .collect();
    let chosen = match selection(
        &runs,
        std::env::var("E2E_ONLY").ok().as_deref(),
        std::env::var("E2E_EXTRA").ok().as_deref(),
    ) {
        Ok(chosen) => chosen,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };

    let browser = match Browser::launch().await {
        Ok(browser) => browser,
        Err(e) => {
            eprintln!("could not start the browser: {e:#}");
            return ExitCode::FAILURE;
        }
    };

    let mut passed = 0;
    let mut failed = None;
    for (name, _, scenario) in scenarios
        .into_iter()
        .filter(|(name, ..)| chosen.contains(name))
    {
        // A failure can leave what the scenarios share half changed, so the
        // rest would fail along with it.
        if failed.is_some() {
            println!("skip {name}");
            continue;
        }
        let result = match browser.new_page().await {
            Ok(page) => scenario(&browser, &page).await,
            Err(e) => Err(e.context("could not open a page")),
        };
        let mut problems = browser.page_problems();
        let screenshots = if result.is_err() || !problems.is_empty() {
            browser.screenshots(name).await
        } else {
            Vec::new()
        };
        problems.extend(browser.close_pages().await);
        match result {
            Ok(()) if problems.is_empty() => {
                println!("pass {name}");
                passed += 1;
                continue;
            }
            Ok(()) => println!("FAIL {name}: its pages reported problems"),
            Err(e) => println!("FAIL {name}: {e:#}"),
        }
        for line in screenshots.iter().chain(&problems) {
            println!("     {line}");
        }
        failed = Some(name);
    }

    let ran = chosen.len();
    match failed {
        None => {
            println!("all {ran} scenarios passed");
            ExitCode::SUCCESS
        }
        Some(name) => {
            println!(
                "{passed} of {ran} scenarios passed; {name} failed, and {} after it did not run",
                ran - passed - 1
            );
            ExitCode::FAILURE
        }
    }
}

/// Which scenarios run, by name. `E2E_ONLY=a,b`: just those, and at least
/// one. Otherwise those that run by default, plus those `E2E_EXTRA=a,b`
/// names. A name no scenario has is refused in either, so a typo can't
/// quietly test nothing.
fn selection<'a>(
    scenarios: &[(&'a str, Runs)],
    only: Option<&str>,
    extra: Option<&str>,
) -> Result<Vec<&'a str>, String> {
    let names: Vec<&str> = scenarios.iter().map(|(name, _)| *name).collect();
    let list = |var: &str, value: &str| -> Result<Vec<String>, String> {
        let asked: Vec<String> = value
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect();
        if asked.iter().any(|n| !names.contains(&n.as_str())) {
            return Err(format!(
                "{var} contains an unknown scenario (available: {})",
                names.join(", ")
            ));
        }
        Ok(asked)
    };
    let extra = extra
        .map(|v| list("E2E_EXTRA", v))
        .transpose()?
        .unwrap_or_default();
    match only {
        Some(value) => {
            let asked = list("E2E_ONLY", value)?;
            if asked.is_empty() {
                return Err("E2E_ONLY is set but names no scenario".to_owned());
            }
            Ok(names
                .iter()
                .copied()
                .filter(|n| asked.iter().any(|a| a == n))
                .collect())
        }
        None => Ok(scenarios
            .iter()
            .filter(|(name, runs)| *runs == Runs::ByDefault || extra.iter().any(|a| a == name))
            .map(|(name, _)| *name)
            .collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Runs, is_workspace_path, selection};

    const SCENARIOS: [(&str, Runs); 4] = [
        ("validation", Runs::ByDefault),
        ("billing", Runs::WhenAsked),
        ("tour", Runs::WhenAsked),
        ("sign_out", Runs::ByDefault),
    ];

    /// A choice names real scenarios, never nothing; without one, the
    /// defaults run, with those `E2E_EXTRA` adds.
    #[test]
    fn a_choice_names_real_scenarios() {
        assert!(selection(&SCENARIOS, Some(""), None).is_err());
        assert!(selection(&SCENARIOS, Some(" , "), None).is_err());
        assert!(selection(&SCENARIOS, Some("validaton"), None).is_err());
        assert!(selection(&SCENARIOS, None, Some("biling")).is_err());
        assert!(selection(&SCENARIOS, Some("validation"), Some("biling")).is_err());
        assert_eq!(
            selection(&SCENARIOS, Some("validation"), None).unwrap(),
            ["validation"]
        );
        assert_eq!(
            selection(&SCENARIOS, None, None).unwrap(),
            ["validation", "sign_out"]
        );
        assert_eq!(
            selection(&SCENARIOS, None, Some("billing")).unwrap(),
            ["validation", "billing", "sign_out"]
        );
    }

    /// A workspace's path holds its id as the app prints it, and nothing more.
    #[test]
    fn a_workspace_path_is_its_printed_id() {
        let id = "0193b2a4-5c6d-7e8f-9a0b-1c2d3e4f5a6b";
        assert!(is_workspace_path(&format!("/workspaces/{id}")));
        for path in [
            "/workspaces/0193B2A4-5C6D-7E8F-9A0B-1C2D3E4F5A6B".to_owned(),
            "/workspaces/0193b2a45c6d7e8f9a0b1c2d3e4f5a6b".to_owned(),
            "/workspaces/0193b2a-45c6d-7e8f-9a0b-1c2d3e4f5a6b".to_owned(),
            "/workspaces/0193b2a4-5c6d-7e8f-9a0b-1c2d3e4f5a6g".to_owned(),
            format!("/workspaces/{id}/members"),
            format!("/workspaces/{id}0"),
            format!("/workspace/{id}"),
            format!("/{id}"),
            "/workspaces/".to_owned(),
            "/acme".to_owned(),
        ] {
            assert!(!is_workspace_path(&path), "{path}");
        }
    }
}
