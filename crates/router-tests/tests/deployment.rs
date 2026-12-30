//! A deployment's own pages in the shared console: their routes, what one
//! reads from the app's context, its row in the settings rail, who a refusal
//! sends there, and a public page under the home page's header.
use std::sync::Arc;

use sqlx::PgPool;
use telmoni_auth::{
    Auth, Entitlements,
    test_support::{NoAuditLog, auth},
};
use telmoni_router_tests::{
    App, BASE, Extras, RestrictedWorkspaces, assets, between, start_tag, ws,
};
use telmoni_server::{
    Pages, SettingsLink,
    ui::{message_page, page_header, require_me},
};
use telmoni_types::Role;
use topcoat::{
    Result,
    context::{Cx, context},
    icon::IconData,
    router::{StatusCode, href, page},
    view::{View, svg::ViewBox, view},
};

const SQUARE: IconData = IconData::unescaped_unchecked(
    ViewBox::new(0.0, 0.0, 24.0, 24.0),
    r#"<path d="M4 4h16v16H4z"/>"#,
);

struct Greeting(&'static str);

#[page("/(_console)/settings/extra")]
async fn extra(cx: &Cx) -> Result<impl View> {
    require_me(cx).await?;
    Ok(view! {
        page_header(title: "Extra")
        <p>(context::<Greeting>(cx).0)</p>
    })
}

fn extra_link(cx: &Cx) -> String {
    href!(extra).resolve(cx)
}

#[page("/about")]
async fn about(cx: &Cx) -> Result<impl View> {
    Ok(view! { message_page(header: true, title: "About", text: "Open to anyone.") })
}

fn about_link(cx: &Cx) -> String {
    href!(about).resolve(cx)
}

fn with_the_link(pages: Pages) -> Pages {
    pages.with_settings_link(SettingsLink {
        title: "Extra",
        icon: SQUARE,
        key: "x",
        href: extra_link,
    })
}

fn app(auth: Auth, pool: PgPool, pages: Pages) -> App {
    App::with(
        assets(env!("CARGO_TARGET_TMPDIR")),
        auth,
        pool,
        Extras {
            pages,
            ..Extras::default()
        },
    )
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn a_deployment_adds_a_page_its_service_and_its_settings_row(pool: PgPool) {
    let pages =
        with_the_link(Pages::default()).with_service(Greeting("Supplied by the deployment"));
    let app = app(auth(&pool), pool, pages);
    let (_, _, session) = app.lab_of_ada().await;
    let page = app.get("/settings/extra", Some(&session)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Supplied by the deployment"));
    let account = app.get("/settings/account", Some(&session)).await;
    assert!(account.body.contains(r#"href="/settings/extra""#));
    let row = between(&account.body, r#"href="/settings/extra""#, "</a>");
    assert!(row.contains("Extra"), "{row}");
    let signed_out = app.get("/settings/extra", None).await;
    assert!(signed_out.location().unwrap().starts_with("/auth/sign-in"));
}

/// The home page's header links to such a page and stays over it, whoever is
/// reading, so moving between the two changes only what is below.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_public_page_of_a_deployments_keeps_the_home_pages_header(pool: PgPool) {
    let pages = Pages::default()
        .with_local_website()
        .with_navigation_link("About", about_link)
        .with_footer_link("Terms", |_| "/terms".to_owned());
    let app = app(auth(&pool), pool, pages);
    let (_, _, session) = app.lab_of_ada().await;
    // Icons write their attributes in no fixed order.
    let without_icons = |header: &str| -> String {
        header
            .split("<svg")
            .map(|part| part.split_once("</svg>").map_or(part, |(_, rest)| rest))
            .collect()
    };
    for (cookie, console_hidden) in [(None, true), (Some(session.as_str()), false)] {
        let home = app.get("/", cookie).await;
        let page = app.get("/about", cookie).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(page.body.contains(">About</h1>"));
        let header = between(&page.body, "<header", "</header>");
        // The site writes the console's links in full.
        let above_home = between(&home.body, "<header", "</header>").replace(BASE, "");
        assert_eq!(without_icons(header), without_icons(&above_home));
        assert_eq!(
            header.matches(r#"href="/about""#).count(),
            2,
            "wide and menu"
        );
        assert!(!header.contains("/terms"));
        let console = start_tag(header, ">Console</a>");
        assert_eq!(console.contains("hidden"), console_hidden, "{console}");
        assert!(start_tag(&page.body, "theme-paper").contains("site-shell"));
    }
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn without_a_deployments_link_settings_end_with_the_consoles_own(pool: PgPool) {
    let app = app(auth(&pool), pool, Pages::default());
    let (_, _, session) = app.lab_of_ada().await;
    let account = app.get("/settings/account", Some(&session)).await;
    assert_eq!(account.status, StatusCode::OK);
    assert!(!account.body.contains("/settings/extra"));
}

/// What a deployment refuses a workspace is said to whoever it stops, and
/// sends its owner alone to the deployment's page, where it has one.
#[sqlx::test(migrations = "../auth/migrations")]
async fn a_refusal_sends_only_the_owner_to_the_deployments_page(pool: PgPool) {
    const LINK: &str = r#"href="/settings/extra""#;
    let refusals: [(Arc<dyn Entitlements>, &str, &str, &str); 2] = [
        (
            Arc::new(RestrictedWorkspaces),
            "",
            r#"role="status""#,
            "read-only until activated",
        ),
        (
            Arc::new(NoAuditLog),
            "/audit-log",
            r#"data-slot="not-included""#,
            "Not included here.",
        ),
    ];
    let open = App::new(
        assets(env!("CARGO_TARGET_TMPDIR")),
        auth(&pool),
        pool.clone(),
    );
    let world = open.peopled("Lab").await;
    let admin = open.person("admin").await;
    open.join(world.workspace_id, admin, Role::Admin).await;
    let admin = open.session(admin).await;
    for (entitlements, path, place, why) in refusals {
        let path = ws(world.workspace_id, path);
        for (pages, owner_sent) in [
            (with_the_link(Pages::default()), true),
            (Pages::default(), false),
        ] {
            let auth = Auth::new(pool.clone(), None, entitlements.clone());
            let app = app(auth, pool.clone(), pages);
            for (cookie, sent) in [(&world.owner_cookie, owner_sent), (&admin, false)] {
                let page = app.get(&path, Some(cookie)).await;
                assert_eq!(page.status, StatusCode::OK);
                let said = between(&page.body, place, "</div>");
                assert!(said.contains(why), "{said}");
                assert_eq!(said.contains(LINK), sent, "{said}");
                assert_eq!(said.contains("Open Extra"), sent, "{said}");
            }
        }
    }
}
