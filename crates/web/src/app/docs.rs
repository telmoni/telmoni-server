//! `/docs`: how Telmoni works, a page a topic. Each page says what the app
//! does today; a change that alters one updates it in the same change.
//! `PAGES` is the table of contents, the sitemap's and `llms.txt`'s too.

pub mod article;
mod corpus;

pub(crate) use corpus::{Corpus, documents};

use serde::{Deserialize, Serialize};
use topcoat::{
    Result,
    context::Cx,
    metadata::Metadata,
    router::{
        Slot, content::Form, error::bad_request, layout, page, query_params,
        response::IntoResponse, route,
    },
    view::{View, ViewExt, class, component, view},
};

use crate::{
    components::{BUTTON, Corners, INPUT, INTER, PaperPage, SECONDARY_BUTTON, Theme, paper_shell},
    links,
    notice::take_flash,
};

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Text,
    Markdown,
}

#[query_params(error = bad_request)]
#[derive(Serialize)]
pub struct Edition {
    pub page: String,
    pub format: Format,
}

#[route(GET "./export")]
pub async fn export(cx: &Cx) -> Result<String> {
    let edition = query_params::<Edition>(cx)?;
    corpus::page_text(cx, &edition.page, edition.format).await
}

#[derive(Clone, Copy, Deserialize)]
enum Provider {
    ChatGPT,
    Claude,
    Gemini,
}

impl Provider {
    fn destination(self) -> (&'static str, &'static str) {
        match self {
            Self::ChatGPT => ("ChatGPT", "https://chatgpt.com/"),
            Self::Claude => ("Claude", "https://claude.ai/new"),
            Self::Gemini => ("Gemini", "https://gemini.google.com/app"),
        }
    }
}

#[derive(Deserialize)]
pub struct Question {
    page: String,
    question: String,
    chat: Provider,
}

/// Browsers without clipboard access can select the complete prompt before opening the chat.
#[route(POST "./question")]
pub async fn question(cx: &Cx, Form(form): Form<Question>) -> Result<impl IntoResponse> {
    let question = form.question.trim();
    if question.is_empty() {
        return Err(bad_request("Enter a question.").into());
    }
    let text = corpus::page_text(cx, &form.page, Format::Text).await?;
    let (name, url) = form.chat.destination();
    crate::guard::private_headers(cx);
    let page = view! {
        <!DOCTYPE html>
        <html
            lang="en"
            class=(class!(
                "font-sans",
                Theme::saved(cx).class(),
                Corners::saved(cx).class(),
            ))
        >
            <head>
                <meta charset="utf-8">
                <meta name="viewport" content="width=device-width, initial-scale=1">
                <link rel="stylesheet" href=(topcoat::tailwind::stylesheet!())>
                topcoat::font::link(font: INTER)
                <title>"Documentation question · Telmoni"</title>
            </head>
            <body class="bg-background text-foreground">
                <main
                    class="mx-auto grid max-w-prose gap-gutter px-6 py-10 font-sans text-sm"
                >
                    <h1 class="text-2xl">
                        "Ask "
                        (name)
                        " about this page"
                    </h1>
                    <p>
                        "Copy your question and the page text, then paste them in the chat."
                    </p>
                    <label for="doc-prompt">"Question and page text"</label>
                    <textarea
                        id="doc-prompt"
                        readonly=""
                        rows="12"
                        class="w-full rounded-md border border-input bg-card p-gutter"
                    >
                        (question)
                        "\n\n"
                        (text)
                    </textarea>
                    <p>
                        <a class=(BUTTON) href=(url) rel="noreferrer">
                            "Open "
                            (name)
                        </a>
                    </p>
                    <a class="underline" href=(links::doc(cx, &form.page))>
                        "Back to the documentation page"
                    </a>
                </main>
            </body>
        </html>
    };
    page.single().await
}

pub struct DocPage {
    /// Its URL's last segment (`links::doc`); empty for the index.
    pub slug: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
}

pub const PAGES: &[DocPage] = &[
    DocPage {
        slug: "",
        title: "Overview",
        summary: "What Telmoni is, and the first few minutes in it.",
    },
    DocPage {
        slug: "sign-in",
        title: "Signing in",
        summary: "Sign-in through your identity provider, sign-up, and signing out.",
    },
    DocPage {
        slug: "cli",
        title: "CLI",
        summary: "Chatting in the terminal or in an ACP editor, installing agents, terminal commands, signing the telmoni command in with a code approved in the browser, its session and the machine it registers, and its workspaces.",
    },
    DocPage {
        slug: "mcp",
        title: "MCP clients",
        summary: "Connecting an MCP client to a workspace, what its token reaches, revoking it, and the endpoint's sign-in for client developers.",
    },
    DocPage {
        slug: "workspaces",
        title: "Workspaces",
        summary: "Your default workspace, creating another, its name, the one a sign-in opens in, limits, and deleting one.",
    },
    DocPage {
        slug: "members",
        title: "Members and roles",
        summary: "Owner, admin and member; invitations by link or email; changing roles and leaving.",
    },
    DocPage {
        slug: "audit-log",
        title: "Audit log",
        summary: "What is recorded, who can read it, and exporting it.",
    },
    DocPage {
        slug: "account",
        title: "Your account",
        summary: "Your name, sessions, preferences, keyboard shortcuts, and deleting your account.",
    },
    DocPage {
        slug: "self-hosting",
        title: "Self-hosting",
        summary: "Running Telmoni yourself: its settings, services and logs.",
    },
    DocPage {
        slug: "assistant",
        title: "Assistant",
        summary: "Documentation answers, sources, private conversations and background responses.",
    },
];

/// Every docs page's address, as `links::doc` writes it.
pub(crate) fn page_urls(cx: &Cx) -> Vec<String> {
    PAGES.iter().map(|page| links::doc(cx, page.slug)).collect()
}

#[component]
pub(crate) async fn navigation(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <nav aria-label="Docs">
            <ul class="flex flex-col gap-1 text-sm">
                #[key(page.slug)]
                for page in PAGES {
                    let current = links::is_doc(cx, page.slug);
                    <li>
                        <a
                            (links::nav(cx, links::doc(cx, page.slug)))
                            aria-current=(current.then_some("page"))
                            class=(class!(
                                "block rounded-full px-2 py-1 transition-colors",
                                "bg-secondary text-foreground" if current else "text-muted-foreground hover:text-foreground",
                            ))
                        >
                            (page.title)
                        </a>
                    </li>
                }
            </ul>
        </nav>
    })
}

#[layout]
async fn docs(cx: &Cx, slot: Slot<'_>) -> Result<impl View> {
    // Taken here, before the view is built: its cookie is spent with it.
    let flashed = take_flash(cx);
    Ok(view! {
        paper_shell(
            page: PaperPage::Docs,
            flashed: flashed,
            <div class="flex flex-1 flex-col px-6 py-8 sm:px-8 lg:py-6">
                if let Some(page) = PAGES
                    .iter()
                    .find(|page| links::is_doc(cx, page.slug)) {
                    <div
                        data-doc-tools=""
                        class="mb-5 flex max-w-prose flex-wrap items-start gap-2 text-sm"
                    >
                        #[key(label)]
                        for (label, format) in [
                            ("Copy as text", Format::Text),
                            ("Copy as Markdown", Format::Markdown),
                        ] {
                            <a
                                class=(SECONDARY_BUTTON)
                                data-doc-copy=""
                                data-doc-text=((format == Format::Text).then_some(""))
                                href=(links::doc_export(cx, page.slug, format))
                            >
                                (label)
                            </a>
                        }
                        <details class="min-w-0">
                            <summary class=(class!(SECONDARY_BUTTON, "cursor-pointer"))>
                                "Ask about this page"
                            </summary>
                            <form
                                method="post"
                                action=(links::doc_question(cx))
                                data-doc-question=""
                                class="mt-3 grid gap-2"
                            >
                                <input type="hidden" name="page" value=(page.slug)>
                                <label for="doc-question">"Your question"</label>
                                <textarea
                                    id="doc-question"
                                    name="question"
                                    required=""
                                    rows="2"
                                    class=(class!(INPUT, "h-auto py-2"))
                                ></textarea>
                                <p class="text-xs text-muted-foreground">
                                    "Choose a chat, then paste your question and this page."
                                </p>
                                <div class="flex flex-wrap gap-2">
                                    #[key(chat.destination().0)]
                                    for chat in [
                                        Provider::ChatGPT,
                                        Provider::Claude,
                                        Provider::Gemini,
                                    ] {
                                        let (name, url) = chat.destination();
                                        <button
                                            type="submit"
                                            name="chat"
                                            value=(name)
                                            data-chat-url=(url)
                                            class=(SECONDARY_BUTTON)
                                        >
                                            (name)
                                        </button>
                                    }
                                </div>
                            </form>
                        </details>
                        <span
                            role="status"
                            data-doc-copy-status=""
                            class="self-center text-xs text-muted-foreground"
                        ></span>
                    </div>
                }
                <article
                    class="docs flex max-w-prose min-w-0 flex-1 flex-col gap-gutter text-sm leading-6 lg:[&>h1]:leading-7"
                >
                    (slot)
                </article>
            </div>
        )
    })
}

#[page(with(Metadata::new().title("Docs · Telmoni").description(PAGES[0].summary)))]
pub async fn index(cx: &Cx) -> Result<impl View> {
    overview(cx).await
}

async fn overview(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <h1 class="text-2xl">"Telmoni docs"</h1>
        <p>
            "Your account holds workspaces. A workspace is where things are kept and who they are shared with: invite people to it, and everyone in it sees its members."
        </p>
        <h2>"The first few minutes"</h2>
        <ol>
            <li>
                "Sign in with this installation's identity provider. Your first successful sign-in creates your Telmoni account ("
                <a href=(links::doc(cx, "sign-in"))>"Signing in"</a>
                ")."
            </li>
            <li>
                "Open your workspace. When workspace sign-ups are open, your first visit creates your default workspace, which you can rename. If creation is closed, you can join by invitation ("
                <a href=(links::doc(cx, "workspaces"))>"Workspaces"</a>
                ")."
            </li>
            <li>
                "To bring someone in, an owner or admin invites them on the workspace's Members page. Once they accept, they see what their role opens ("
                <a href=(links::doc(cx, "members"))>"Members and roles"</a>
                ")."
            </li>
        </ol>
        <h2>"Getting around"</h2>
        <p>
            "Home page in the account menu opens the public splash page and keeps you signed in. Choose Open console to return. New visitors can browse Plans, choose Create an account, or follow Set up the CLI to start a terminal chat."
        </p>
        <p>
            "Browse the guides in the docs sidebar, or open Menu on a phone. To return to the console, open the Docs menu beside the Telmoni mark and choose Console."
        </p>
        <p>
            "Use Copy as text or Copy as Markdown to take an article with you. Ask about this page prepares your question and the article for an external chat. Choose a provider, then paste and send the text yourself. For help inside the console, see the "
            <a href=(links::doc(cx, "assistant"))>"Assistant"</a>
            " guide."
        </p>
        <p>
            "The header's switcher moves between your workspaces; the sidebar holds the pages of the one you are in: its dashboard, then its agents' pages under Agents (Memory, Evaluations, Machines and Clients, the last not built yet), then the pages that run it under Manage. Press "
            <kbd>"⌘K"</kbd>
            " (or "
            <kbd>"Ctrl K"</kbd>
            ") to search. Open Keyboard shortcuts in the account menu, or press "
            <kbd>"?"</kbd>
            " when single-letter shortcuts are enabled ("
            <a href=(links::doc(cx, "account"))>"Your account"</a>
            ")."
        </p>
        <h2>"Every page"</h2>
        <ul>
            #[key(page.slug)]
            for page in &PAGES[1..] {
                <li>
                    <a href=(links::doc(cx, page.slug))>(page.title)</a>
                    ": "
                    (page.summary)
                </li>
            }
        </ul>
    })
}
