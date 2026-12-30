//! The terminal and server guides.
//! Navigation, the sitemap and the text editions all use `PAGES`.

pub mod article;
mod corpus;

pub(crate) use corpus::full_text;

use topcoat::{
    Result,
    context::Cx,
    icon::{IconData, icon},
    metadata::Metadata,
    router::{Slot, error::not_found, layout, page, path_param, route},
    view::{BoxView, View, ViewExt, attributes, class, component, view},
};

use crate::{
    components::{
        ARROW_RIGHT_LEFT, BOOK, BOT, BUILDING, CHECK, CHEVRON_DOWN, CLAUDE, COPY, DOCS_IDLE,
        DOCS_MENU, DOCS_ROW, EXTERNAL_LINK, FILE_CODE, FILE_DIFF, FILE_TEXT, GEMINI, HISTORY, LINK,
        LOG_IN, MONITOR, OPENAI, PLUG, SERVER, TERMINAL, USER, USERS, docs_shell,
    },
    links,
};

/// A page's edition for taking away: plain text, or Markdown.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Markdown,
}

impl Format {
    const ALL: [Self; 2] = [Self::Text, Self::Markdown];

    fn extension(self) -> &'static str {
        match self {
            Self::Text => "txt",
            Self::Markdown => "md",
        }
    }

    /// The overview has no slug, so its downloads use `index`.
    fn stem(slug: &str) -> &str {
        if slug.is_empty() { "index" } else { slug }
    }

    pub fn file(self, slug: &str) -> String {
        format!("{}.{}", Self::stem(slug), self.extension())
    }

    /// The page and format a file name holds, as [`file`](Self::file) wrote it.
    fn of_file(file: &str) -> Option<(&'static DocPage, Self)> {
        let (stem, extension) = file.rsplit_once('.')?;
        let format = Self::ALL
            .into_iter()
            .find(|format| format.extension() == extension)?;
        let page = PAGES.iter().find(|page| Self::stem(page.slug) == stem)?;
        Some((page, format))
    }
}

// The edition's file name, such as `members.txt`: a path segment cannot end in a
// suffix of its own.
path_param!(pub file: String);

/// A page as text or Markdown, the article alone, with its links made
/// absolute.
#[route(GET "./export/{file}")]
pub async fn export(cx: &Cx) -> Result<String> {
    let Some((page, format)) = file(cx).ok().and_then(|file| Format::of_file(file)) else {
        return Err(not_found().into());
    };
    corpus::page_text(cx, page, format).await
}

/// The same sections appear in the sidebar and on the overview.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Terminal,
    Workspace,
    Server,
}

impl Group {
    fn heading(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::Workspace => "Workspaces",
            Self::Server => "Connecting and hosting",
        }
    }
}

pub struct DocPage {
    /// Its URL's last segment (`links::doc`); empty for the index.
    pub slug: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    group: Group,
    icon: IconData,
    /// The article shared by the page, downloads and assistant corpus.
    render: fn(&Cx) -> BoxView<'_>,
}

impl DocPage {
    fn heading(&self) -> &'static str {
        if self.slug.is_empty() {
            "Telmoni docs"
        } else {
            self.title
        }
    }
}

const OVERVIEW: DocPage = DocPage {
    slug: "",
    render: overview,
    icon: BOOK,
    group: Group::Terminal,
    title: "Overview",
    summary: "Start a local thread, hand work between coding agents and learn when to use a server.",
};

pub const PAGES: &[DocPage] = &[
    OVERVIEW,
    DocPage {
        slug: "quickstart",
        render: article::quickstart,
        icon: TERMINAL,
        group: Group::Terminal,
        title: "Your first thread",
        summary: "Build Telmoni, add an ACP agent and start a chat in your terminal.",
    },
    DocPage {
        slug: "hand-offs",
        render: article::hand_offs,
        icon: ARROW_RIGHT_LEFT,
        group: Group::Terminal,
        title: "Agent hand-offs",
        summary: "Preview context, switch agents and check whether a message arrived.",
    },
    DocPage {
        slug: "changes",
        render: article::changes,
        icon: FILE_DIFF,
        group: Group::Terminal,
        title: "Changes and undo",
        summary: "Inspect a diff, undo or redo a turn and reopen a saved thread.",
    },
    DocPage {
        slug: "server",
        render: article::server,
        icon: MONITOR,
        group: Group::Workspace,
        title: "CLI and server",
        summary: "Connect to a server, select a workspace and see what stays local.",
    },
    DocPage {
        slug: "sign-in",
        render: article::sign_in,
        icon: LOG_IN,
        group: Group::Workspace,
        title: "Signing in",
        summary: "Sign-in through your identity provider, sign-up, and signing out.",
    },
    DocPage {
        slug: "workspaces",
        render: article::workspaces,
        icon: BUILDING,
        group: Group::Workspace,
        title: "Workspaces",
        summary: "Your default workspace, creating another, its name, the one a sign-in opens in, API keys, devices, limits, and deleting one.",
    },
    DocPage {
        slug: "members",
        render: article::members,
        icon: USERS,
        group: Group::Workspace,
        title: "Members and roles",
        summary: "Owner, admin and member; invitations by link or email; changing roles and leaving.",
    },
    DocPage {
        slug: "audit-log",
        render: article::audit_log,
        icon: HISTORY,
        group: Group::Workspace,
        title: "Audit log",
        summary: "What is recorded, who can read it, and exporting it.",
    },
    DocPage {
        slug: "account",
        render: article::account,
        icon: USER,
        group: Group::Workspace,
        title: "Your account",
        summary: "Your name, sessions, preferences, keyboard shortcuts, and deleting your account.",
    },
    DocPage {
        slug: "assistant",
        render: article::assistant,
        icon: BOT,
        group: Group::Workspace,
        title: "Assistant",
        summary: "Answers from the guides, their sources, private conversations and background responses.",
    },
    DocPage {
        slug: "connect",
        render: article::connect,
        icon: LINK,
        group: Group::Server,
        title: "API",
        summary: "Sign in from a device, list workspaces and use workspace API keys with /v1.",
    },
    DocPage {
        slug: "mcp",
        render: article::mcp,
        icon: PLUG,
        group: Group::Server,
        title: "MCP clients",
        summary: "Connect a client to a workspace, see what it reaches, and revoke access.",
    },
    DocPage {
        slug: "self-hosting",
        render: article::self_hosting,
        icon: SERVER,
        group: Group::Server,
        title: "Self-hosting",
        summary: "Running Telmoni's server yourself: its settings, services and logs.",
    },
];

#[component]
async fn navigation(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <hr class="mx-gutter mt-head shrink-0 border-sidebar-border">
        <nav
            aria-label="Docs"
            class="scroll-fade min-h-[calc(var(--control-size)+2*var(--rail-gutter))] flex-1 overflow-y-auto px-gutter py-(--rail-gutter)"
        >
            <ul class="flex flex-col gap-(--rail-gutter) text-sm">
                #[key(page.slug)]
                for (n, page) in PAGES.iter().enumerate() {
                    let current = links::is_doc(cx, page.slug);
                    // A group's heading sits above its first page, as the console rail's do.
                    let heading = (n == 0 || PAGES[n - 1].group != page.group).then(
                        || page.group.heading(),
                    );
                    <li>
                        if let Some(heading) = heading {
                            <p
                                class="docs-group mb-(--rail-gutter) px-2 text-xs leading-4 font-medium text-muted-foreground"
                            >
                                (heading)
                            </p>
                        }
                        <a
                            href=(links::doc(cx, page.slug))
                            aria-current=(current.then_some("page"))
                            title=(page.title)
                            aria-label=(page.title)
                            class=(class!(
                                DOCS_ROW,
                                "bg-nav-selected font-medium text-foreground" if current else DOCS_IDLE,
                            ))
                        >
                            icon(
                                data: page.icon.clone(),
                                attrs: attributes! { class="size-icon shrink-0" }
                            )
                            <span class="truncate">(page.title)</span>
                        </a>
                    </li>
                }
            </ul>
        </nav>
    })
}

/// Both parts work without a script. The copy links open the guide's files.
#[component]
async fn copy_page(cx: &Cx, page: &DocPage) -> Result<impl View> {
    let (chatgpt, claude) = links::guide_chats(cx, page.slug);
    let claude_link = claude.is_some();
    let chats = [
        ("ChatGPT", chatgpt, OPENAI, true),
        (
            "Claude",
            claude.unwrap_or_else(|| links::CLAUDE.to_owned()),
            CLAUDE,
            claude_link,
        ),
        ("Gemini", links::GEMINI.to_owned(), GEMINI, false),
    ];
    Ok(view! {
        <div
            class="doc-split flex shrink-0 overflow-hidden rounded-sm bg-card shadow-surface"
        >
            <a
                href=(links::doc_export(cx, page.slug, Format::Markdown))
                data-doc-copy=""
                aria-label="Copy page"
                title="Copy page as Markdown"
                class="flex h-control items-center justify-center gap-2 text-sm hover:bg-sidebar-accent"
            >
                icon(data: COPY, attrs: attributes! { class="size-icon" })
                icon(data: CHECK, attrs: attributes! { class="copy-check size-icon" })
                <span>"Copy page"</span>
            </a>
            <button
                type="button"
                aria-label="More page actions"
                title="More page actions"
                popovertarget="docs-copy"
                class="flex size-control items-center justify-center border-l border-border hover:bg-sidebar-accent"
            >
                icon(data: CHEVRON_DOWN, attrs: attributes! { class="size-icon" })
            </button>
        </div>
        <div
            id="docs-copy"
            aria-label="Copy or open this page"
            popover="auto"
            class=(class!(DOCS_MENU, "overflow-hidden"))
        >
            <div class="menu-scroll scroll-fade">
                #[key(label)]
                for (label, format, glyph) in [
                    ("Copy as Markdown", Format::Markdown, FILE_CODE),
                    ("Copy as text", Format::Text, FILE_TEXT),
                ] {
                    <a
                        href=(links::doc_export(cx, page.slug, format))
                        aria-label=(label)
                        title=(label)
                        data-doc-copy=""
                        data-doc-text=((format == Format::Text).then_some(""))
                        class=(class!(DOCS_ROW, DOCS_IDLE))
                    >
                        icon(data: glyph, attrs: attributes! { class="size-icon" })
                        (label)
                    </a>
                }
                #[key(name)]
                for (name, url, glyph, prefilled) in chats {
                    <a
                        href=(url)
                        target="_blank"
                        rel="noreferrer"
                        data-doc-chat=(if prefilled { "link" } else { "paste" })
                        class=(class!(DOCS_ROW, DOCS_IDLE, "h-auto! min-h-control py-1"))
                    >
                        icon(
                            data: glyph,
                            attrs: attributes! { class="size-icon shrink-0" }
                        )
                        <span class="min-w-0">
                            <span class="flex items-center gap-1.5">
                                "Open in "
                                (name)
                                icon(
                                    data: EXTERNAL_LINK,
                                    attrs: attributes! { class="size-3" }
                                )
                            </span>
                            <span
                                class="block text-xs text-muted-foreground"
                                data-chat-hint=""
                                aria-live="polite"
                            >
                                (if prefilled {
                                    "Ask about this page"
                                } else {
                                    "Copy the guide first"
                                })
                            </span>
                        </span>
                    </a>
                }
            </div>
        </div>
        <span role="status" data-doc-copy-status="" class="sr-only"></span>
    })
}

#[layout]
async fn docs(cx: &Cx, slot: Slot<'_>) -> Result<impl View> {
    Ok(view! {
        docs_shell(
            navigation: view! { navigation() },
            if let Some(page) = PAGES.iter().find(|page| links::is_doc(cx, page.slug)) {
                <div
                    data-doc-tools=""
                    role="group"
                    aria-label="Page actions"
                    class="fixed top-head right-edge z-40"
                >
                    copy_page(page: page)
                </div>
                <h1
                    class="min-h-control shrink-0 content-center text-2xl font-medium tracking-[-0.03em] text-balance wrap-anywhere"
                >
                    (page.heading())
                </h1>
            }
            <article
                class="docs flex min-w-0 shrink-0 flex-col gap-gutter text-sm leading-6"
            >
                (slot)
            </article>
        )
    })
}

#[page(with(Metadata::new().title("Docs · Telmoni").description(OVERVIEW.summary)))]
pub async fn index(cx: &Cx) -> Result<impl View> {
    Ok((OVERVIEW.render)(cx))
}

fn overview(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "Telmoni gives your coding agents one thread in the terminal. Ask one to plan a change, another to implement it and a third to review the diff. You choose who works next. You can start with one agent and no Telmoni account."
        </p>
        <h2>"Start on your computer"</h2>
        <ol>
            <li>
                <a href=(links::doc(cx, "quickstart"))>"Start your first thread"</a>
                " with an agent you already use or install one from the ACP Registry."
            </li>
            <li>
                <a href=(links::doc(cx, "hand-offs"))>"Preview a hand-off"</a>
                " and send the next task without repeating the conversation."
            </li>
            <li>
                <a href=(links::doc(cx, "changes"))>"Check what changed"</a>
                ", undo a turn or come back to the thread later."
            </li>
        </ol>
        <h2>"Use a workspace on a server"</h2>
        <p>
            "The optional "
            <a href=(links::doc(cx, "server"))>"Telmoni server"</a>
            " manages workspaces, people and access. Signing in leaves your terminal threads on your computer. Thread sync and sharing are planned."
        </p>
        <ol>
            <li>
                <a href=(links::doc(cx, "sign-in"))>"Sign in"</a>
                ". Your workspace's dashboard opens. To run a local instance with demo accounts, see "
                <a href=(links::doc(cx, "self-hosting"))>"Self-hosting"</a>
                "."
            </li>
            <li>
                "Invite someone under Manage → Members and choose their "
                <a href=(links::doc(cx, "members"))>"role"</a>
                "."
            </li>
            <li>
                "Issue a key under Manage → API keys and send the first request it shows. See the "
                <a href=(links::doc(cx, "connect"))>"API"</a>
                "."
            </li>
            <li>
                "If your server includes audit access, owners and admins can see the invitation and key issuance under Manage → Audit log."
            </li>
        </ol>
        <p>
            "You can read downloaded guides offline. With the website enabled, a local server also serves its bundled guides without internet access. Reading and updating workspace data requires a connection to the server. Sign-in and the assistant need their configured providers."
        </p>
        <h2>"Using these guides"</h2>
        <p>
            "Copy page copies Markdown. Use its menu for plain text or to open a chat. ChatGPT receives a prompt with the published Markdown link. Claude uses a link when the guides have a public HTTPS address. For Gemini, or for Claude on a local or self-hosted guide, paste the copied question and guide. In the console, ask the "
            <a href=(links::doc(cx, "assistant"))>"Assistant"</a>
            " about the guides bundled with that server."
        </p>
        <h2>"Every page"</h2>
        #[key(group.heading())]
        for group in [Group::Terminal, Group::Workspace, Group::Server] {
            <h3>(group.heading())</h3>
            <ul>
                #[key(page.slug)]
                for page in PAGES
                    .iter()
                    .filter(|page| !page.slug.is_empty() && page.group == group) {
                    <li>
                        <a href=(links::doc(cx, page.slug))>(page.title)</a>
                        ": "
                        (page.summary)
                    </li>
                }
            </ul>
        }
    }
    .boxed()
}
