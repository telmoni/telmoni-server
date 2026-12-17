//! The route tree. Each module is a URL segment (`module_router!`); a module
//! named `_…` is a group, which shares a layout and adds no segment. Its
//! groups:
//!
//! ```text
//! /, the files machines read          app.rs
//! /.well-known/oauth-…                app/_well_known.rs
//! /auth, /cli, /docs, /mcp, /plans,
//!   /preferences, /webhooks           app/<segment>.rs
//! (signed in, console layout)         app/_console.rs
//!   /device, /new, /invite/{token},
//!   /oauth, /settings                 app/_console/<segment>
//!   /workspaces/{workspace}/…         app/_console/workspaces/workspace (+ _sections)
//! any other path: not found           app.rs (`not_found!()`)
//! ```
//!
//! A workspace is named by its id. Every route above wins over the
//! catch-all, which serves only what none of them does.

pub mod _console;
pub mod _well_known;
pub mod auth;
pub mod cli;
pub mod docs;
pub mod mcp;
pub mod plans;
pub mod preferences;
pub mod webhooks;

use topcoat::{
    Result,
    asset::{Asset, asset, asset_config},
    context::Cx,
    cookie::CookieLayer,
    metadata::{Image, Metadata, OpenGraph, Twitter, TwitterCard},
    router::{
        RouterBuilder, RouterBuilderDiscoverExt, Slot, StatusCode,
        content::{Json, sitemap::Sitemap},
        error::{InternalServerError, NotFoundError, SeeOther, redirect, see_other},
        layout, module_router, not_found, page, query_params, route,
    },
    runtime::RuntimeLayer,
    tailwind,
    view::{Unescaped, View, class, component, error_boundary, view},
};

use crate::{
    components::{
        BADGE, BUTTON, CARD, Corners, GEIST_MONO, INTER, LetterKeys, LocalTime, PaperPage,
        SECONDARY_BUTTON, SPLASH_FRAME, Theme, message_page, paper_shell, visitor_is_signed_in,
    },
    guard::{auth, page_error},
    links,
    notice::take_flash,
};

// The brand pack's icons (`brand/app/`), and the card a shared link shows.
const ICON_SVG: Asset = asset!("assets/brand/icon.svg");
const FAVICON: Asset = asset!("assets/brand/favicon.ico");
const APPLE_ICON: Asset = asset!("assets/brand/apple-icon.png");
const ICON_192: Asset = asset!("assets/brand/icon-192.png");
const ICON_512: Asset = asset!("assets/brand/icon-512.png");
const ICON_192_MASKABLE: Asset = asset!("assets/brand/icon-192-maskable.png");
const ICON_512_MASKABLE: Asset = asset!("assets/brand/icon-512-maskable.png");
const OPENGRAPH: Asset = asset!("assets/brand/opengraph-image.png");

const DESCRIPTION: &str = "Switch between your installed coding agents in one terminal chat. Use the web console to invite teammates and manage access to your workspace.";

/// Page-wide behaviour: keys, search, menus, local time (`console.js`).
const CONSOLE_JS: &str = include_str!("console.js");

fn site_metadata() -> Metadata {
    Metadata::new()
        .title("Telmoni")
        .description(DESCRIPTION)
        .open_graph(
            // No title or description of its own: a page's are its preview's.
            OpenGraph::new()
                .site_name("Telmoni")
                .image(Image::new(OPENGRAPH).size(1200, 630).alt("Telmoni")),
        )
        .twitter(Twitter::new().card(TwitterCard::SummaryLargeImage))
}

pub fn router() -> RouterBuilder {
    module_router!()
        .discover()
        .layer(CookieLayer::new())
        // Runtime rerenders also need the cookie layer.
        .layer(RuntimeLayer::new())
        .layer(_console::invite::privacy())
}

// Every path nothing else serves, deep ones too, is a page here, so its 404
// is the root layout's branded one, not the router's plain text.
not_found!();

#[layout(with(site_metadata()))]
async fn root(cx: &Cx, slot: Slot<'_>) -> Result<impl View> {
    Ok(view! {
        <!DOCTYPE html>
        <html
            lang="en"
            class=(class!(
                "font-sans",
                Theme::saved(cx).class(),
                Corners::saved(cx).class(),
            ))
            data-letter-keys=(LetterKeys::saved(cx).as_str())
            data-local-time=(LocalTime::saved(cx).as_str())
        >
            <head>
                topcoat::metadata::tags()
                <link rel="icon" href=(FAVICON) sizes="32x32">
                <link rel="icon" href=(ICON_SVG) type="image/svg+xml">
                <link rel="apple-touch-icon" href=(APPLE_ICON)>
                <link rel="manifest" href=(links::manifest(cx))>
                <link rel="stylesheet" href=(tailwind::stylesheet!())>
                topcoat::font::link(font: INTER)
                topcoat::font::link(font: GEIST_MONO)
                topcoat::runtime::script()
                // `topcoat dev`'s reload script: a debug build's alone.
                if cfg!(debug_assertions) {
                    topcoat::dev::script()
                }
                <script>(Unescaped::new_unchecked(CONSOLE_JS))</script>
            </head>
            <body>
                error_boundary(
                    fallback: |error| {
                        let not_found = error.downcast_ref::<NotFoundError>().is_some();
                        if !not_found
                            && error.downcast_ref::<InternalServerError>().is_none() {
                            return Err(error);
                        }
                        if !not_found {
                            // Topcoat keeps the cause inside: it is logged where
                            // it arose, and the request's own line says 500.
                            tracing::debug!(
                                event = "http.page_failed",
                                "a page failed: showing the error page",
                            );
                        }
                        // Taken before the view is built, as a page takes its own.
                        let flashed = take_flash(cx);
                        Ok(
                            view! {
                                if not_found {
                                    (StatusCode::NOT_FOUND)
                                    not_found_page(flashed: flashed)
                                } else {
                                    (StatusCode::INTERNAL_SERVER_ERROR)
                                    error_page(flashed: flashed)
                                }
                            },
                        )
                    },
                    (slot)
                )
            </body>
        </html>
    })
}

/// Something failed on our side. The detail is in the log, never here.
#[component]
async fn error_page(cx: &Cx, flashed: Option<String>) -> Result<impl View> {
    Ok(view! {
        message_page(
            title: "Something went wrong",
            text: "That didn't work, and it's our fault, not yours. Try again in a moment; if it keeps happening, tell us what you were doing.",
            flashed: flashed,
            <p><a href=(links::home(cx)) class=(BUTTON)>"Go home"</a></p>
        )
    })
}

/// Browsers ask for `/favicon.ico` whatever the page says.
#[route(GET "./favicon.ico")]
async fn favicon(cx: &Cx) -> Result<SeeOther> {
    Ok(see_other(asset_config(cx).resolve(cx, FAVICON)))
}

#[derive(serde::Serialize)]
struct ManifestIcon {
    src: String,
    sizes: &'static str,
    r#type: &'static str,
    purpose: &'static str,
}

#[derive(serde::Serialize)]
struct Manifest {
    name: &'static str,
    short_name: &'static str,
    description: &'static str,
    start_url: String,
    display: &'static str,
    background_color: &'static str,
    theme_color: &'static str,
    icons: Vec<ManifestIcon>,
}

/// For installing it as an app: its name, colours and icons.
#[route(GET "./manifest.webmanifest")]
pub(crate) async fn manifest(cx: &Cx) -> Result<Json<Manifest>> {
    let icon = |asset: Asset, sizes, purpose| ManifestIcon {
        src: asset_config(cx).resolve(cx, asset),
        sizes,
        r#type: "image/png",
        purpose,
    };
    Ok(Json(Manifest {
        name: "Telmoni",
        short_name: "Telmoni",
        description: DESCRIPTION,
        start_url: links::home(cx),
        display: "standalone",
        background_color: "#FAFAFA",
        theme_color: "#0A0A0A",
        icons: vec![
            icon(ICON_192, "192x192", "any"),
            icon(ICON_512, "512x512", "any"),
            icon(ICON_192_MASKABLE, "192x192", "maskable"),
            icon(ICON_512_MASKABLE, "512x512", "maskable"),
        ],
    }))
}

/// The public pages are for search engines; the console and sign-in are not.
#[route(GET "./robots.txt")]
async fn robots(cx: &Cx) -> Result<String> {
    use std::fmt::Write;
    let disallow = links::not_for_crawlers(cx)
        .iter()
        .fold(String::new(), |mut lines, path| {
            let _ = writeln!(lines, "Disallow: {path}");
            lines
        });
    Ok(format!(
        "User-agent: *\nAllow: /\n{disallow}\nSitemap: {}\n",
        links::sitemap_absolute(cx),
    ))
}

/// The public pages a visitor can reach before sign-in.
#[route(GET "./sitemap.xml")]
pub(crate) async fn sitemap(cx: &Cx) -> Result<Sitemap> {
    Ok(Sitemap::new()
        .url(links::home(cx))
        .url(links::plans(cx))
        .urls(
            crate::app::docs::PAGES
                .iter()
                .map(|page| links::doc(cx, page.slug)),
        ))
}

/// For language models: what Telmoni is, and where its docs are.
#[route(GET "./llms.txt")]
async fn llms(cx: &Cx) -> Result<String> {
    use std::fmt::Write;
    let mut text = format!("# Telmoni\n\n> {DESCRIPTION}\n\n## Docs\n\n");
    for page in crate::app::docs::PAGES {
        let _ = writeln!(
            text,
            "- [{}]({}): {}",
            page.title,
            links::absolute(cx, &links::doc(cx, page.slug)),
            page.summary
        );
    }
    Ok(text)
}

/// Keep machine-readable documentation identical to the pages people read.
#[route(GET "./llms-full.txt")]
async fn llms_full(cx: &Cx) -> Result<String> {
    use std::fmt::Write;
    let mut corpus = String::new();
    for doc in docs::documents(cx).await?.iter() {
        let _ = write!(
            corpus,
            "# {}\nSource: {}\n\n{}\n\n",
            doc.title, doc.url, doc.text
        );
    }
    Ok(corpus)
}

/// A page that is not there, or one the visitor may not know exists.
#[component]
async fn not_found_page(cx: &Cx, flashed: Option<String>) -> Result<impl View> {
    Ok(view! {
        message_page(
            title: "Not found",
            text: "There is nothing at this address, or you can't see it.",
            flashed: flashed,
            <p><a (links::nav(cx, links::home(cx))) class=(BUTTON)>"Go home"</a></p>
        )
    })
}

#[query_params(error = bad_request)]
struct HomeQuery {
    splash: Option<bool>,
}

/// Signed-in visits enter the console unless the public splash is requested.
#[page]
pub async fn home(cx: &Cx) -> Result<impl View> {
    if query_params::<HomeQuery>(cx)?.splash != Some(true)
        && let Some(person) = *crate::guard::console_person(cx).await?
    {
        let home = auth(cx)
            .landing_workspace(person)
            .await
            .map_err(page_error)?;
        let to = match home {
            Some(workspace) => links::workspace(cx, workspace),
            None => links::settings_notifications(cx),
        };
        return Err(redirect(to).into());
    }
    let (action, destination) = if visitor_is_signed_in(cx).await {
        ("Open console", links::home(cx))
    } else {
        ("Create an account", links::signup(cx))
    };
    let flashed = take_flash(cx);
    Ok(view! {
        paper_shell(
            page: PaperPage::Splash,
            flashed: flashed,
            <main class=(SPLASH_FRAME)>
                <div
                    class="grid items-center gap-10 py-12 sm:py-16 lg:grid-cols-[0.9fr_1.1fr] lg:gap-14 lg:py-24"
                >
                    <div class="min-w-0">
                        <h1
                            class="text-[clamp(3rem,6.1vw,5.75rem)] leading-[0.96] font-medium tracking-[-0.065em]"
                        >
                            "Every coding agent, "
                            <span class="block">"one terminal."</span>
                        </h1>
                        <div
                            class="mt-6 grid max-w-[42ch] gap-3 text-lg leading-relaxed"
                        >
                            <p class="text-muted-foreground">
                                "In separate terminals, you ask one coding agent for a summary and paste it into the next. If one agent calls the reviewer for you, it can be hard to tell what the reviewer was asked or which files it knew about."
                            </p>
                            <p>
                                "Telmoni gives you one terminal chat over the agents you already use. Hand work from one to the next, run them side by side, measure which does best on your code, and keep what your team learns."
                            </p>
                        </div>
                        <div class="mt-8 flex flex-wrap items-center gap-gutter">
                            <a
                                href=(links::doc(cx, "cli"))
                                class=(class!(SECONDARY_BUTTON, "min-h-11 px-5"))
                            >
                                "Set up the CLI"
                            </a>
                            <a
                                href=(destination)
                                class=(class!(SECONDARY_BUTTON, "min-h-11 px-5"))
                            >
                                (action)
                            </a>
                        </div>
                    </div>
                    chat_example()
                </div>
                offering()
                <section
                    aria-labelledby="where-work-lives"
                    class="grid gap-8 border-t border-border py-10 sm:grid-cols-2 lg:grid-cols-3 lg:gap-x-14 lg:py-16"
                >
                    <h2
                        id="where-work-lives"
                        class="text-3xl font-medium tracking-tight sm:col-span-full"
                    >
                        "Where the work lives"
                    </h2>
                    <div>
                        <h3 class="text-lg font-medium">"On your machine"</h3>
                        <p
                            class="mt-2 max-w-[40ch] leading-relaxed text-muted-foreground"
                        >
                            "Each agent uses its own sign-in and models. Your chats, and every checkout an agent works in, stay on your machine."
                        </p>
                    </div>
                    <div>
                        <h3 class="text-lg font-medium">"What you choose to share"</h3>
                        <p
                            class="mt-2 max-w-[40ch] leading-relaxed text-muted-foreground"
                        >
                            "Nothing syncs until you turn it on for a folder. Then only its memories and evaluation records go to the workspace you link, never your code or your chats."
                        </p>
                    </div>
                    <div>
                        <h3 class="text-lg font-medium">"In your team workspace"</h3>
                        <p
                            class="mt-2 max-w-[40ch] leading-relaxed text-muted-foreground"
                        >
                            "Invite teammates and choose who can manage access."
                        </p>
                        <a
                            href=(links::doc(cx, "workspaces"))
                            class="mt-2 inline-flex min-h-11 items-center text-sm font-medium underline underline-offset-4"
                        >
                            "Explore workspaces"
                        </a>
                    </div>
                </section>
            </main>
        )
    })
}

/// Whether a promise on the splash works today or is planned.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Available,
    Coming,
}

/// What Telmoni offers, as the roadmap plans it: each line says whether it
/// works yet, so the splash never passes a plan off as a feature.
struct Pillar {
    id: &'static str,
    title: &'static str,
    lead: &'static str,
    lines: [(&'static str, Status); 4],
}

const OFFERING: [Pillar; 4] = [
    Pillar {
        id: "one-terminal",
        title: "Every agent, one chat",
        lead: "Keep the agents you pay for, and stop pasting summaries between them.",
        lines: [
            (
                "Chat with an installed coding agent in your terminal, on its own sign-in.",
                Status::Available,
            ),
            (
                "Hand the chat to another agent mid-task, after reading exactly what it will be sent.",
                Status::Coming,
            ),
            (
                "Reopen a chat in the same folder, told what changed since.",
                Status::Coming,
            ),
            (
                "Use the same chat from your editor, as one agent over the ones you have.",
                Status::Coming,
            ),
        ],
    },
    Pillar {
        id: "side-by-side",
        title: "Agents side by side",
        lead: "Put more than one agent on the work, and stay the one who decides.",
        lines: [
            (
                "Ask two agents the same question and read both answers together.",
                Status::Coming,
            ),
            (
                "Have another agent check a change, with any disagreement brought to you.",
                Status::Coming,
            ),
            (
                "Run tasks in parallel, each in its own clone, with one queue for what they ask you.",
                Status::Coming,
            ),
            (
                "Answer a waiting agent, or start a task, from another device.",
                Status::Coming,
            ),
        ],
    },
    Pillar {
        id: "evaluation",
        title: "Evaluation on your own code",
        lead: "Find out which agent and model do best on your tasks, not a benchmark's.",
        lines: [
            (
                "Run several models on one task from the same starting point.",
                Status::Coming,
            ),
            (
                "Compare their test results, size of change, time and usage, then keep the one you choose.",
                Status::Coming,
            ),
            (
                "Add a judge that scores results blind, each pair read twice in swapped order.",
                Status::Coming,
            ),
            (
                "Share the records with your workspace to see what works across the team.",
                Status::Coming,
            ),
        ],
    },
    Pillar {
        id: "memory",
        title: "Memory and setup, once",
        lead: "Tell one agent something once, and every agent knows it.",
        lines: [
            (
                "Save a project rule with /remember, and every agent starts with it.",
                Status::Coming,
            ),
            (
                "Sync memory across your machines and share it with your team, reviewed by its owners.",
                Status::Coming,
            ),
            (
                "Set up your MCP servers once for every agent.",
                Status::Coming,
            ),
            (
                "Invite teammates to a workspace, and choose who can manage access.",
                Status::Available,
            ),
        ],
    },
];

#[component]
async fn offering(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <section
            aria-labelledby="what-telmoni-does"
            class="grid gap-8 border-t border-border py-10 lg:py-16"
        >
            <div class="grid gap-3">
                <h2 id="what-telmoni-does" class="text-3xl font-medium tracking-tight">
                    "What Telmoni does"
                </h2>
                <p class="max-w-[60ch] leading-relaxed text-muted-foreground">
                    "Telmoni is early. Each line says whether it works today or is on the way."
                </p>
            </div>
            <div class="grid gap-x-14 gap-y-10 sm:grid-cols-2">
                #[key(id)]
                for Pillar { id, title, lead, lines } in OFFERING {
                    <div data-pillar=(id)>
                        <h3 class="text-lg font-medium">(title)</h3>
                        <p
                            class="mt-2 max-w-[48ch] leading-relaxed text-muted-foreground"
                        >
                            (lead)
                        </p>
                        <ul class="mt-4 grid gap-3">
                            for (line, status) in lines {
                                <li
                                    class="flex items-start justify-between gap-4 leading-relaxed"
                                >
                                    <span class="min-w-0">(line)</span>
                                    if status == Status::Available {
                                        <span
                                            data-status="available"
                                            class=(class!(BADGE, "mt-0.5"))
                                        >
                                            "Available"
                                        </span>
                                    } else {
                                        <span
                                            data-status="coming"
                                            class="mt-0.5 inline-flex shrink-0 items-center rounded-full px-2 py-0.5 text-xs font-medium text-muted-foreground ring-1 ring-border"
                                        >
                                            "Coming"
                                        </span>
                                    }
                                </li>
                            }
                        </ul>
                    </div>
                }
            </div>
        </section>
    })
}

#[component]
async fn chat_example(cx: &Cx) -> Result<impl View> {
    let steps = [
        ("chat-fix", "Fix", "fix-example"),
        ("chat-handoff", "Handoff", "handoff-example"),
        ("chat-resume", "Resume", "resume-example"),
    ];
    Ok(view! {
        <figure class="chat-stage min-w-0 rounded-2xl">
            <figcaption
                class="mb-4 flex flex-wrap items-center justify-between gap-2 font-mono text-xs"
            >
                <span>"Example terminal session · coming"</span>
                <span>"~/notebook"</span>
            </figcaption>
            <fieldset class=(class!(CARD, "chat-example min-w-0 p-4 sm:p-6"))>
                <legend class="sr-only">"Choose a step in the example session"</legend>
                <div class="chat-steps flex flex-wrap gap-1">
                    #[key(id)]
                    for (id, label, panel) in steps {
                        <label
                            class="inline-flex min-h-11 cursor-pointer items-center rounded-full px-4 text-sm"
                        >
                            <input
                                class="sr-only"
                                type="radio"
                                name="chat-step"
                                id=(id)
                                aria-controls=(panel)
                                checked=(id == "chat-handoff")
                            >
                            (label)
                        </label>
                    }
                </div>
                <div class="mt-5 grid border-t border-border pt-5">
                    <div class="chat-step" id="fix-example">
                        <code>"$ telmoni chat --agent builder"</code>
                        <p>"Fix the Save button firing twice on a double click."</p>
                        <pre
                            class="whitespace-pre-wrap rounded-md bg-secondary p-3 text-sm"
                        >
                            <code>"if (saving) return;\nsaving = true;"</code>
                        </pre>
                        <p class="text-muted-foreground">
                            "A second click is ignored while a save is pending."
                        </p>
                    </div>
                    <div class="chat-step" id="handoff-example">
                        <code>"/reviewer Check the fix for edge cases."</code>
                        <div class="chat-brief">
                            <p class="font-medium">"Handoff preview"</p>
                            <dl
                                class="mt-2 grid grid-cols-[max-content_minmax(0,1fr)] gap-x-3 gap-y-1 text-sm"
                            >
                                <dt class="text-muted-foreground">"Task"</dt>
                                <dd>
                                    "Fix the Save button firing twice on a double click."
                                </dd>
                                <dt class="text-muted-foreground">"Last reply"</dt>
                                <dd>
                                    "A second click is ignored while a save is pending."
                                </dd>
                                <dt class="text-muted-foreground">"Changed file"</dt>
                                <dd><code>"src/save.ts"</code></dd>
                            </dl>
                        </div>
                        <p class="font-mono text-sm">"Send to reviewer? yes"</p>
                        <p>
                            <strong>"Reviewer"</strong>
                            "  A failed save leaves the button disabled. Reset the flag in "
                            <code>"finally"</code>
                            " so the user can retry."
                        </p>
                    </div>
                    <div class="chat-step" id="resume-example">
                        <code>"$ telmoni resume"</code>
                        <p class="text-muted-foreground">
                            "Back in the notebook folder, list its saved chats and reopen this one by ID."
                        </p>
                        <code>"$ telmoni resume 1796630400-42"</code>
                        <p>"Add a test for retrying after a failed save."</p>
                    </div>
                </div>
            </fieldset>
        </figure>
    })
}
