//! The guides: the terminal app's first, then the optional server's.
//! Navigation, the sitemap and the text editions all use `pages`: the part
//! of `PAGES` this site lists.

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
        ARROW_RIGHT_LEFT, BOOK, BOT, BUILDING, CHECK, CHEVRON_DOWN, CLAUDE, CLOUD, COPY, DOCS_IDLE,
        DOCS_MENU, DOCS_ROW, EXTERNAL_LINK, EYE, FILE_CODE, FILE_DIFF, FILE_TEXT, FOLDER_CLOCK,
        GEMINI, HARD_DRIVE, HISTORY, LINK, LOG_IN, MESSAGE_SQUARE, MONITOR, OPENAI, PACKAGE_PLUS,
        PLUG, SERVER, SHIELD_CHECK, SQUARE_TERMINAL, STICKY_NOTE, TERMINAL, USER, USERS,
        docs_shell,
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
    fn of_file(cx: &Cx, file: &str) -> Option<(&'static DocPage, Self)> {
        let (stem, extension) = file.rsplit_once('.')?;
        let format = Self::ALL
            .into_iter()
            .find(|format| format.extension() == extension)?;
        let page = pages(cx).find(|page| Self::stem(page.slug) == stem)?;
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
    let Some((page, format)) = file(cx).ok().and_then(|file| Format::of_file(cx, file)) else {
        return Err(not_found().into());
    };
    corpus::page_text(cx, page, format).await
}

/// The same sections appear in the sidebar and on the overview. The
/// terminal app's come first: the server is optional, so its guides are last,
/// after those for having it run for you.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Start,
    Thread,
    Reference,
    Cloud,
    Server,
}

impl Group {
    const ALL: [Self; 5] = [
        Self::Start,
        Self::Thread,
        Self::Reference,
        Self::Cloud,
        Self::Server,
    ];

    fn heading(self) -> &'static str {
        match self {
            Self::Start => "Get started",
            Self::Thread => "In a thread",
            Self::Reference => "Reference",
            Self::Cloud => "Telmoni Cloud",
            Self::Server => "Telmoni Server",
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

    /// What search matches before it has the guides' text: the title, the
    /// section and the summary.
    fn search_words(&self) -> String {
        let section = self.group.heading();
        format!("{} {section} {}", self.title, self.summary).to_lowercase()
    }
}

const OVERVIEW: DocPage = DocPage {
    slug: "",
    render: overview,
    icon: BOOK,
    group: Group::Start,
    title: "Overview",
    summary: "Run your coding agents in one terminal thread: start one, hand work over, review and undo. The server is optional.",
};

const PAGES: &[DocPage] = &[
    OVERVIEW,
    DocPage {
        slug: "quickstart",
        render: article::quickstart,
        icon: TERMINAL,
        group: Group::Start,
        title: "Your first thread",
        summary: "Build Telmoni, add an ACP agent and start a thread in your terminal.",
    },
    DocPage {
        slug: "add-agents",
        render: article::add_agents,
        icon: PACKAGE_PLUS,
        group: Group::Start,
        title: "Add agents",
        summary: "Install agents from the ACP Registry, add ones you already have and check their sign-in, models and modes.",
    },
    // In a thread: as one task meets them, from its first message to its
    // review and to reopening the thread.
    DocPage {
        slug: "permissions",
        render: article::permissions,
        icon: SHIELD_CHECK,
        group: Group::Thread,
        title: "Messages and permissions",
        summary: "What a turn shows, answering permission questions, destructive commands, stopping a turn and work left running.",
    },
    DocPage {
        slug: "screen",
        render: article::screen,
        icon: MESSAGE_SQUARE,
        group: Group::Thread,
        title: "Interactive screen",
        summary: "Start chat with --screen, compare replies, inspect tool calls and hand-offs, and copy a message or diff.",
    },
    DocPage {
        slug: "hand-offs",
        render: article::hand_offs,
        icon: ARROW_RIGHT_LEFT,
        group: Group::Thread,
        title: "Agent hand-offs",
        summary: "Name who works next, preview what that agent receives and check whether a message arrived.",
    },
    DocPage {
        slug: "notes",
        render: article::notes,
        icon: STICKY_NOTE,
        group: Group::Thread,
        title: "Notes and context",
        summary: "Keep decisions, track tasks and open questions, pin a message and exclude one from a hand-off.",
    },
    DocPage {
        slug: "changes",
        render: article::changes,
        icon: FILE_DIFF,
        group: Group::Thread,
        title: "Changes and undo",
        summary: "Inspect a diff, undo or redo a turn and see what snapshots cover.",
    },
    DocPage {
        slug: "reviewers",
        render: article::reviewers,
        icon: EYE,
        group: Group::Thread,
        title: "Reviewers",
        summary: "Hold an agent to the mode its provider enforces as read-only while it reviews.",
    },
    DocPage {
        slug: "threads",
        render: article::threads,
        icon: FOLDER_CLOCK,
        group: Group::Thread,
        title: "Saved threads",
        summary: "Reopen a saved thread, search every thread and delete one.",
    },
    DocPage {
        slug: "reference",
        render: article::reference,
        icon: SQUARE_TERMINAL,
        group: Group::Reference,
        title: "Commands and scripts",
        summary: "Every telmoni command and thread command, exit codes, piped input and environment variables.",
    },
    DocPage {
        slug: "local-data",
        render: article::local_data,
        icon: HARD_DRIVE,
        group: Group::Reference,
        title: "Local data and privacy",
        summary: "Where threads, snapshots and settings are kept, what an agent receives and what leaves your computer.",
    },
    DocPage {
        slug: "cloud",
        render: article::cloud,
        icon: CLOUD,
        group: Group::Cloud,
        title: "Start on Telmoni Cloud",
        summary: "Use the server without running one: create an account, connect your terminal and invite people.",
    },
    DocPage {
        slug: "server",
        render: article::server,
        icon: MONITOR,
        group: Group::Server,
        title: "Connect to a server",
        summary: "Connect to the optional server, select a workspace and see what stays local.",
    },
    DocPage {
        slug: "sign-in",
        render: article::sign_in,
        icon: LOG_IN,
        group: Group::Server,
        title: "Signing in",
        summary: "Sign-in through your identity provider, sign-up, and signing out.",
    },
    DocPage {
        slug: "workspaces",
        render: article::workspaces,
        icon: BUILDING,
        group: Group::Server,
        title: "Workspaces",
        summary: "Your default workspace, creating another, its name, the one a sign-in opens in, API keys, devices, limits, and deleting one.",
    },
    DocPage {
        slug: "members",
        render: article::members,
        icon: USERS,
        group: Group::Server,
        title: "Members and roles",
        summary: "Owner, admin and member; invitations by link or email; changing roles and leaving.",
    },
    DocPage {
        slug: "audit-log",
        render: article::audit_log,
        icon: HISTORY,
        group: Group::Server,
        title: "Audit log",
        summary: "What is recorded, who can read it, and exporting it.",
    },
    DocPage {
        slug: "account",
        render: article::account,
        icon: USER,
        group: Group::Server,
        title: "Your account",
        summary: "Your name, sessions, preferences, keyboard shortcuts, and deleting your account.",
    },
    DocPage {
        slug: "assistant",
        render: article::assistant,
        icon: BOT,
        group: Group::Server,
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

/// Only the standalone site lists the hosted service.
pub(crate) fn pages(cx: &Cx) -> impl Iterator<Item = &'static DocPage> {
    let hosted = links::hosted(cx);
    PAGES
        .iter()
        .filter(move |page| hosted || page.group != Group::Cloud)
}

#[component]
async fn navigation(cx: &Cx) -> Result<impl View> {
    // A group's heading sits above its first page, as the console rail's do.
    let mut group = None;
    let rows: Vec<_> = pages(cx)
        .map(|page| {
            let heading = (group != Some(page.group)).then(|| page.group.heading());
            group = Some(page.group);
            (heading, page)
        })
        .collect();
    Ok(view! {
        <hr class="mx-gutter mt-(--rail-gutter) shrink-0 border-sidebar-border">
        <nav
            aria-label="Docs"
            class="scroll-fade min-h-[calc(var(--control-size)+2*var(--rail-gutter))] flex-1 overflow-y-auto px-gutter py-(--rail-gutter)"
        >
            <ul class="flex flex-col gap-(--rail-gutter) text-sm">
                #[key(page.slug)]
                for (heading, page) in rows {
                    let current = links::is_doc(cx, page.slug);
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

/// What search lists: each guide here, beside its section. The script narrows
/// these by their words, then by the guides' text, and quotes where it found
/// them.
#[component]
async fn search_results(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        #[key(page.slug)]
        for page in pages(cx) {
            <a
                href=(links::doc(cx, page.slug))
                data-search=(page.search_words())
                class=(class!(
                    DOCS_ROW,
                    DOCS_IDLE,
                    "h-auto! min-h-control flex-wrap gap-y-0 py-1",
                ))
            >
                <span class="min-w-0 flex-1 whitespace-normal wrap-anywhere">
                    (page.title)
                </span>
                <span class="shrink-0 text-xs text-muted-foreground">
                    (page.group.heading())
                </span>
                // The passage the script found, on the row's own second line.
                <span
                    data-snippet=""
                    hidden=""
                    class="line-clamp-2 min-w-0 basis-full text-xs whitespace-normal wrap-anywhere text-muted-foreground"
                ></span>
            </a>
        }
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
            results: view! { search_results() },
            if let Some(page) = pages(cx).find(|page| links::is_doc(cx, page.slug)) {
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
            "Telmoni gives your coding agents one thread in the terminal. Ask one to plan a change, another to implement it and a third to review the diff. You choose who works next. Telmoni runs on your computer: you can start with one agent, and you need no Telmoni account or server."
        </p>
        <h2>"Start in your terminal"</h2>
        <ol>
            <li>
                <a href=(links::doc(cx, "quickstart"))>"Start your first thread"</a>
                " with an agent you already use or install one from the ACP Registry."
            </li>
            <li>
                <a href=(links::doc(cx, "add-agents"))>"Add more agents"</a>
                " from the registry or from your computer, so there is someone to hand work to."
            </li>
            <li>
                <a href=(links::doc(cx, "hand-offs"))>"Preview a hand-off"</a>
                " and send the next task without repeating the conversation."
            </li>
            <li>
                <a href=(links::doc(cx, "changes"))>"Check what changed"</a>
                " and undo a turn you did not want."
            </li>
        </ol>
        <h2>"Work in a thread"</h2>
        <ul>
            <li>
                <a href=(links::doc(cx, "permissions"))>
                    "Answer permission questions"
                </a>
                ", stop a turn and deal with work an agent leaves running."
            </li>
            <li>
                "Use the "
                <a href=(links::doc(cx, "screen"))>"interactive screen"</a>
                " to compare replies and inspect commands and file changes."
            </li>
            <li>
                <a href=(links::doc(cx, "notes"))>"Keep notes"</a>
                " so a decision reaches the next agent, pin a message or keep one from an agent."
            </li>
            <li>
                <a href=(links::doc(cx, "reviewers"))>"Ask for a review"</a>
                " in the mode the agent's provider enforces as read-only."
            </li>
            <li>
                <a href=(links::doc(cx, "threads"))>"Reopen, search or delete"</a>
                " a saved thread."
            </li>
            <li>
                <a href=(links::doc(cx, "reference"))>"Look up a command"</a>
                ", an exit code or how to pipe messages in from a script."
            </li>
            <li>
                <a href=(links::doc(cx, "local-data"))>
                    "See what stays on your computer"
                </a>
                " and what an agent receives."
            </li>
        </ul>
        <h2>"The server is optional"</h2>
        <p>
            "Everything above works without one. The optional "
            <a href=(links::doc(cx, "server"))>"Telmoni server"</a>
            " manages workspaces, people and access in a browser console. Signing in leaves your terminal threads on your computer. Thread sync and sharing are planned."
            if links::hosted(cx) {
                " "
                <a href=(links::doc(cx, "cloud"))>"Telmoni Cloud"</a>
                " runs the server for you."
            }
            " To run a server yourself, see "
            <a href=(links::doc(cx, "self-hosting"))>"Self-hosting"</a>
            "."
        </p>
        <h2>"Using these guides"</h2>
        <p>
            "Without JavaScript, Search lists the guides. With JavaScript, Search, at the top of the sidebar, finds guides by their titles and by words in their text. ⌘K (Ctrl K) opens it. Copy page copies Markdown. Use its menu for plain text or to open a chat. ChatGPT receives a prompt with the published Markdown link. Claude uses a link when the guides have a public HTTPS address. For Gemini, or for Claude on a local or self-hosted guide, paste the copied question and guide. In the console, ask the "
            <a href=(links::doc(cx, "assistant"))>"Assistant"</a>
            " about the guides bundled with that server."
        </p>
        <h2>"Every page"</h2>
        #[key(group.heading())]
        for group in Group::ALL
            .into_iter()
            .filter(|group| pages(cx).any(|page| page.group == *group)) {
            <h3>(group.heading())</h3>
            <ul>
                #[key(page.slug)]
                for page in pages(cx).filter(
                    |page| !page.slug.is_empty() && page.group == group,
                ) {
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
