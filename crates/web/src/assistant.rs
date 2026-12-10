//! The assistant's window: its body, and the forms and procedures it asks
//! through. The console shell holds the frame and its state (`components.rs`).
//! Without JavaScript its forms post to the workspace's own page
//! (`app/_console/workspaces/workspace/_sections.rs`): the window has no
//! address. Questions start with a POST or a procedure; live views only
//! observe persisted progress.

use std::borrow::Cow;

use serde::Deserialize;
use telmoni_agent::{Access, Agent, State, Turn};
use telmoni_types::{ConversationId, Error, RequestId, WorkspaceId};
use topcoat::{
    Result,
    context::{Cx, context},
    icon::{IconData, icon},
    router::{
        Route as _,
        error::{SeeOther, see_other},
        try_route,
    },
    runtime::{Event, Signal, procedure, record, shard, signal},
    view::{View, attributes, class, component, emit, live, view},
};

use crate::{
    app::{_console::workspaces::workspace, docs},
    components::{
        ARROW_RIGHT, ARROW_UP, BOT, INFO, MESSAGE_SQUARE, MUTED_ICON, SLIDERS, SQUARE, TRASH,
        USER_PLUS, USERS, confirm, maxlength,
    },
    guard::{back_to, current_session, form_error, missing_workspace, page_error, require_me},
    links,
    notice::{Notice, notice, typed},
};

/// What `?assistant=` opens the window on when a page loads without the
/// runtime's state: a conversation, the history, or (any other value) a new
/// conversation. A refused or answered form comes back this way.
pub struct Opened {
    pub conversation: String,
    pub history: bool,
}

pub fn opened(cx: &Cx) -> Option<Opened> {
    let value = links::console(cx)?.assistant.as_deref()?;
    Some(match value {
        "history" => Opened {
            conversation: String::new(),
            history: true,
        },
        id => Opened {
            conversation: id
                .parse::<ConversationId>()
                .map_or_default(|id| id.to_string()),
            history: false,
        },
    })
}

/// The asker's access to the assistant in a workspace.
async fn scope(cx: &Cx, workspace: WorkspaceId) -> Result<Access, Error> {
    let session = current_session(cx)
        .await
        .ok()
        .flatten()
        .ok_or(Error::Unauthenticated)?;
    context::<Agent>(cx).access(session, workspace).await
}

/// The same, by the id a browser sent: anything else is not found, as a
/// stranger's id is.
async fn scope_of(cx: &Cx, workspace: &str) -> Result<Access, Error> {
    scope(cx, workspace.parse()?).await
}

/// The window's POST endpoints cannot be reopened after signing in.
fn window_sign_in(cx: &Cx) -> topcoat::Error {
    see_other(links::login(cx, &links::home(cx))).into()
}

async fn window_access(cx: &Cx, workspace: &str) -> Result<Access> {
    crate::guard::me(cx)
        .await?
        .ok_or_else(|| window_sign_in(cx))?;
    scope_of(cx, workspace).await.map_err(|e| match e {
        Error::Unauthenticated => window_sign_in(cx),
        Error::NotFound => missing_workspace(cx),
        other => page_error(other),
    })
}

/// A conversation id from the browser, or none for a new conversation.
fn conversation_id(raw: &str) -> Result<Option<ConversationId>, Error> {
    match raw {
        "" => Ok(None),
        id => id.parse().map(Some),
    }
}

const GONE: &str = "This conversation is no longer available. Your session or access to the workspace may have changed.";

/// A refusal or failure in the words the window shows, so a lookup the shell
/// swallows still says what happened; the log gets its kind only, the cause
/// having been logged where it arose.
fn said(e: Error) -> String {
    tracing::debug!(kind = e.kind(), "an assistant request was refused");
    match e {
        Error::NotFound | Error::Unauthenticated => GONE.to_owned(),
        Error::Internal => "Something went wrong. Try again.".to_owned(),
        refusal => refusal.to_string(),
    }
}

/// Asks from the window: the conversation it went into, or why not.
#[procedure("/console/assistant/ask")]
pub async fn ask_assistant(
    cx: &Cx,
    workspace: String,
    request: String,
    conversation: String,
    question: String,
) -> Result<Result<String, String>> {
    let scope = window_access(cx, &workspace).await?;
    let asked = async {
        let request: RequestId = request.parse()?;
        let conversation = conversation_id(&conversation)?;
        let documents = docs::documents(cx).await.map_err(|_| Error::Internal)?;
        context::<Agent>(cx)
            .ask(scope, request, conversation, &question, documents)
            .await
    };
    Ok(asked.await.map(|id| id.to_string()).map_err(said))
}

/// Stops a conversation's response: why not, or nothing when it stopped.
#[procedure("/console/assistant/stop")]
pub async fn stop_assistant(cx: &Cx, workspace: String, conversation: String) -> Result<String> {
    let scope = window_access(cx, &workspace).await?;
    let stopped = async {
        let id = conversation_id(&conversation)?.ok_or(Error::NotFound)?;
        context::<Agent>(cx).stop(&scope, id).await
    };
    Ok(stopped.await.err().map_or_default(said))
}

/// Deletes a conversation: why not, or nothing when it went.
#[procedure("/console/assistant/delete")]
pub async fn delete_assistant(cx: &Cx, workspace: String, conversation: String) -> Result<String> {
    let scope = window_access(cx, &workspace).await?;
    let deleted = async {
        let id = conversation_id(&conversation)?.ok_or(Error::NotFound)?;
        context::<Agent>(cx).delete(&scope, id).await
    };
    Ok(deleted.await.err().map_or_default(said))
}

/// The window's state, as its body's parts change it. What its frame changes
/// too is held by the console shell, so it outlives a page; the rest by the
/// body.
#[derive(Clone)]
struct Window {
    /// The conversation shown; empty for a new one.
    conversation: Signal<String>,
    history: Signal<bool>,
    notice: Signal<String>,
    /// Moved on after a question or a deletion, so the body is drawn afresh.
    revision: Signal<usize>,
    draft: Signal<String>,
}

/// The page the window is over: its workspace's id (empty on a page of none)
/// and name, and the page's path, which the forms come back to without
/// JavaScript.
#[record]
#[derive(Clone)]
pub struct Where {
    pub workspace: String,
    pub workspace_name: String,
    pub here: String,
}

/// What the window's parts share, put in their context by its body: the
/// workspace asked about as the browser names it, where the forms go without
/// JavaScript and the page they come back to, and the window's state.
struct Asking {
    workspace: String,
    workspace_name: String,
    action: String,
    here: String,
    window: Window,
}

/// The questions an empty conversation offers to start with.
const STARTERS: &[(IconData, &str)] = &[
    (USER_PLUS, "How do invitations work?"),
    (USERS, "Who can see this workspace?"),
    (SLIDERS, "How do I change my preferences?"),
];

/// The window's body for the page's workspace; drawn only while it is open.
#[shard("/console/assistant")]
pub async fn assistant_body(
    cx: &Cx,
    at: Where,
    open: Signal<bool>,
    conversation: Signal<String>,
    history: Signal<bool>,
    notice: Signal<String>,
) -> Result<impl View> {
    let revision = signal(cx, || 0usize);
    let draft = signal(cx, || typed(cx, "question").unwrap_or_default().to_owned());
    let Where {
        workspace,
        workspace_name,
        here,
    } = at;
    let here = links::return_path(&here).unwrap_or_else(|| "/".to_owned());
    // Each read is tracked: a change in the browser draws the body again.
    let shown = open.get();
    let selected = conversation.get();
    let listing = history.get();
    let _ = revision.get();
    let agent = context::<Agent>(cx);
    enum Body {
        Closed,
        NoWorkspace,
        /// Why the window cannot show what was asked, in its words.
        Refused(String),
        History(Vec<telmoni_agent::Conversation>),
        Conversation(ConversationId),
        Welcome,
    }
    // A redraw is its own request. An embedded, closed window already has its page's guard.
    let redraw = try_route(cx).is_some_and(|route| route.id() == assistant_body.id());
    let access = if workspace.is_empty() {
        if redraw {
            crate::guard::me(cx)
                .await?
                .ok_or_else(|| window_sign_in(cx))?;
        }
        None
    } else if redraw || shown {
        Some(window_access(cx, &workspace).await?)
    } else {
        None
    };
    let body = if !shown {
        Body::Closed
    } else if let Some(scope) = access {
        if listing {
            match agent.conversations(&scope).await {
                Ok(list) => Body::History(list),
                Err(e) => Body::Refused(said(e)),
            }
        } else {
            match conversation_id(&selected) {
                Ok(Some(id)) => Body::Conversation(id),
                _ => Body::Welcome,
            }
        }
    } else {
        Body::NoWorkspace
    };
    let action = workspace
        .parse()
        .map_or_else(|_| String::new(), |id| links::assistant_action(cx, id));
    let cx = cx.with(Asking {
        workspace,
        workspace_name,
        action,
        here,
        window: Window {
            conversation,
            history,
            notice,
            revision,
            draft,
        },
    });
    Ok(view! {
        match body {
            Body::Closed => {

            }
            Body::NoWorkspace => {
                window_notice(text: "Open a workspace to ask the assistant about it.")
            }
            Body::Refused(why) => {
                window_notice(text: why)
            }
            Body::History(list) => {
                <div
                    data-assistant-scroll=""
                    class="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto px-gutter pb-gutter"
                >
                    notices()
                    if list.is_empty() {
                        <p class="my-auto text-center text-sm text-muted-foreground">
                            "No conversations yet."
                        </p>
                    }
                    <ul aria-label="Conversations" class="flex flex-col gap-0.5">
                        #[key(item.id.0.as_bytes())]
                        for item in list {
                            history_row(
                                id: item.id.to_string(),
                                title: item.title.clone(),
                                active: item.id.to_string() == selected
                            )
                        }
                    </ul>
                </div>
            }
            Body::Conversation(id) => {
                transcript(id: id)
            }
            Body::Welcome => {
                fresh()
            }
        }
    })
}

/// A new conversation: what the assistant is for, questions to start with,
/// and the composer.
#[component]
async fn fresh(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <div
            data-assistant-scroll=""
            class="flex min-h-0 flex-1 flex-col overflow-y-auto px-gutter"
        >
            <div class="mx-auto flex w-full max-w-3xl flex-1 flex-col gap-4 pb-gutter">
                notices()
                welcome()
            </div>
        </div>
        composer(conversation: None, running: false)
    })
}

/// The window's word when there is nothing to converse in, in its middle.
#[component]
async fn window_notice(cx: &Cx, #[into] text: Cow<'static, str>) -> Result<impl View> {
    Ok(view! {
        <div class="flex min-h-0 flex-1 items-center justify-center p-gutter">
            <p class="text-center text-sm text-muted-foreground">(text)</p>
        </div>
    })
}

/// A refusal: the browser's, or a form's that came back without JavaScript.
#[component]
async fn notices(cx: &Cx) -> Result<impl View> {
    let notice_signal = context::<Asking>(cx).window.notice.clone();
    let refused = match notice(cx) {
        Some(Notice::Rejected { message, .. }) => Some(message),
        _ => None,
    };
    Ok(view! {
        if let Some(message) = refused {
            <p role="alert" class="text-sm text-destructive">(message)</p>
        }
        <p
            role="alert"
            :hidden=$(notice_signal.get().is_empty())
            class="text-sm text-destructive"
        >
            $(notice_signal.get())
        </p>
    })
}

/// An empty conversation: what the assistant is for, and questions to start.
#[component]
async fn welcome(cx: &Cx) -> Result<impl View> {
    let enabled = context::<Agent>(cx).enabled();
    let workspace_name = &context::<Asking>(cx).workspace_name;
    Ok(view! {
        <div class="my-auto grid justify-items-center gap-page py-4 text-center">
            <div class="grid justify-items-center gap-2">
                icon(
                    data: BOT,
                    attrs: attributes! { class="size-6 text-muted-foreground" }
                )
                <h3 class="text-base font-medium wrap-anywhere">
                    "Ask about "
                    <bdi>(workspace_name)</bdi>
                </h3>
                <p class="max-w-sm text-sm text-muted-foreground">
                    "Ask about Telmoni's documentation in the context of this workspace. Conversations are private to you."
                </p>
            </div>
            if enabled {
                <ul
                    aria-label="Questions to start with"
                    class="grid w-full max-w-md gap-2 text-left"
                >
                    #[key(*question)]
                    for (glyph, question) in STARTERS {
                        <li>starter(glyph: glyph.clone(), question: *question)</li>
                    }
                </ul>
            } else {
                <p class="max-w-sm text-sm text-muted-foreground">
                    "The assistant is not configured on this installation. Saved conversations remain available."
                </p>
            }
        </div>
    })
}

/// One question to start with, sent as it stands.
#[component]
async fn starter(cx: &Cx, glyph: IconData, question: &'static str) -> Result<impl View> {
    let request = RequestId::generate().to_string();
    let Asking {
        workspace,
        action,
        here,
        window,
        ..
    } = context::<Asking>(cx);
    // Its own copies: the browser's side of the form takes them with it.
    let workspace = workspace.clone();
    let Window {
        conversation,
        history,
        revision,
        notice,
        ..
    } = window.clone();
    Ok(view! {
        <form
            method="post"
            action=(action)
            @submit=$(async |e: Event| {
                e.prevent_default();
                notice.set("".to_owned());
                let asked = ask_assistant(
                    workspace.to_owned(),
                    request.to_owned(),
                    "".to_owned(),
                    question.to_owned(),
                ).await;
                if asked.is_ok() {
                    history.set(false);
                    conversation.set(asked.unwrap());
                    revision.increment();
                } else {
                    notice.set(asked.unwrap_err());
                }
            })
        >
            <input type="hidden" name="intent" value="ask">
            <input type="hidden" name="request" value=(&request)>
            <input type="hidden" name="question" value=(question)>
            <input type="hidden" name="return_to" value=(here)>
            <button
                type="submit"
                class="flex w-full cursor-pointer items-center gap-gutter rounded-md bg-button-secondary px-gutter py-2 text-left hover:bg-accent"
            >
                <span
                    class="flex size-8 shrink-0 items-center justify-center rounded-md bg-muted text-muted-foreground"
                >
                    icon(data: glyph, attrs: attributes! { class="size-icon" })
                </span>
                <span class="min-w-0 flex-1 text-sm">(question)</span>
                icon(data: ARROW_RIGHT, attrs: attributes! { class=(MUTED_ICON) })
            </button>
        </form>
    })
}

/// A conversation, live while a response runs: its turns, then the composer,
/// whose Send becomes Stop meanwhile.
#[component]
async fn transcript(cx: &Cx, id: ConversationId) -> Result<impl View> {
    Ok(view! {
        (live! {
            let asking = context::<Asking>(cx);
            let mut first = true;
            let pages = docs::page_urls(cx);
            loop {
                // The shard's endpoint skips the page's guard: look again.
                let turns = match scope_of(cx, &asking.workspace).await {
                    Ok(scope) => context::<Agent>(cx).turns(&scope, id).await,
                    Err(e) => Err(e),
                };
                let turns = match turns {
                    Ok(turns) => turns,
                    // Asked for one of another workspace's, or a deleted one:
                    // a new conversation here.
                    Err(Error::NotFound) if first => {
                        break emit! { fresh() };
                    }
                    Err(e) => break emit! { window_notice(text: said(e)) },
                };
                first = false;
                let running = turns.iter().any(|t| t.state.active());
                let token = emit! {
                    <div
                        data-assistant-scroll=""
                        class="flex min-h-0 flex-1 flex-col overflow-y-auto px-gutter"
                    >
                        <div
                            class="mx-auto flex w-full max-w-3xl flex-1 flex-col gap-4 pb-gutter"
                        >
                            notices()
                            <div
                                role="log"
                                aria-live="polite"
                                aria-busy=(if running { "true" } else { "false" })
                                data-assistant-log=""
                                data-running=(if running { "true" } else { "false" })
                                class="flex min-w-0 flex-col gap-4"
                            >
                                #[key(turn.id.0.as_bytes())]
                                for turn in &turns {
                                    answer(turn: turn, pages: &pages)
                                }
                            </div>
                        </div>
                    </div>
                    composer(conversation: Some(id), running: running)
                }?;
                if !topcoat::runtime::connected(cx) || !running {
                    break Ok(token)
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
        })
    })
}

/// One question and its answer: the answer as text, never markup.
#[component]
async fn answer(cx: &Cx, turn: &Turn, pages: &[String]) -> Result<impl View> {
    let waiting = turn.state.active() && turn.answer.is_empty();
    // A source links only to one of the docs' own pages, as they stand now.
    let linked = move |url: &str| pages.iter().any(|page| page == url);
    let cited = turn.sources.iter().any(|s| linked(&s.url));
    Ok(view! {
        <article
            class="flex min-w-0 flex-col gap-gutter"
            data-assistant-state=(turn.state.as_str())
        >
            <p
                class="ml-8 self-end rounded-md bg-muted px-gutter py-2 text-sm whitespace-pre-wrap wrap-anywhere"
            >
                (&turn.question)
            </p>
            if waiting {
                <div role="status" class="flex h-6 items-center">
                    <div class="assistant-thinking" aria-hidden="true">
                        <span></span>
                        <span></span>
                        <span></span>
                    </div>
                    <span class="sr-only">(turn.state.label())</span>
                </div>
            } else {
                <div
                    class="text-sm leading-6 whitespace-pre-wrap wrap-anywhere"
                    data-assistant-answer=""
                >
                    (&turn.answer)
                </div>
            }
            if !waiting && turn.state != State::Complete {
                <p role="status" class="text-xs text-muted-foreground">
                    (turn.state.label())
                </p>
            }
            if cited {
                <div class="grid gap-1 border-t border-border pt-2">
                    <p
                        class="text-xs font-medium tracking-wide text-muted-foreground uppercase"
                    >
                        "Sources"
                    </p>
                    <ol aria-label="Sources" class="grid gap-1 text-xs">
                        #[key(index)]
                        for (index, source) in turn.sources.iter().enumerate() {
                            if linked(&source.url) {
                                <li class="flex gap-1.5">
                                    <span class="shrink-0 text-muted-foreground">
                                        "["
                                        (index + 1)
                                        "]"
                                    </span>
                                    // The docs are outside the console: a new
                                    // tab keeps the window and its conversation.
                                    <a
                                        href=(&source.url)
                                        target="_blank"
                                        rel="noopener"
                                        class="underline underline-offset-4 hover:no-underline"
                                    >
                                        (&source.title)
                                    </a>
                                </li>
                            }
                        }
                    </ol>
                </div>
            }
        </article>
    })
}

/// The field and its one button, Send or, while a response runs, Stop.
/// Enter sends and Shift+Enter breaks the line (console.js).
#[component]
async fn composer(
    cx: &Cx,
    conversation: Option<ConversationId>,
    running: bool,
) -> Result<impl View> {
    let enabled = context::<Agent>(cx).enabled();
    let request = RequestId::generate().to_string();
    let selected = conversation.map_or_default(|id| id.to_string());
    let Asking {
        workspace,
        workspace_name,
        action,
        here,
        window,
    } = context::<Asking>(cx);
    // Its own copies: the browser's side of the form takes them with it.
    let workspace = workspace.clone();
    let Window {
        conversation: shown,
        history,
        revision,
        draft,
        notice,
    } = window.clone();
    let placeholder = if !enabled {
        "The assistant is unavailable"
    } else if conversation.is_some() {
        "Reply…"
    } else {
        "Ask about this workspace…"
    };
    Ok(view! {
        <form
            method="post"
            action=(action)
            class="shrink-0 px-gutter pb-gutter"
            @submit=$(async |e: Event| {
                e.prevent_default();
                let question = draft.get();
                if question.trim().is_empty() {
                    return;
                }
                notice.set("".to_owned());
                // The conversation drawn here, not the one asked for: that may
                // be another workspace's, or gone, which draws a new one.
                let asked = ask_assistant(
                    workspace.to_owned(),
                    request.to_owned(),
                    selected.to_owned(),
                    question,
                ).await;
                if asked.is_ok() {
                    draft.set("".to_owned());
                    history.set(false);
                    shown.set(asked.unwrap());
                    revision.increment();
                } else {
                    notice.set(asked.unwrap_err());
                }
            })
        >
            <input type="hidden" name="intent" value="ask">
            <input type="hidden" name="request" value=(&request)>
            <input type="hidden" name="conversation" value=(&selected)>
            <input type="hidden" name="return_to" value=(here)>
            <div class="mx-auto w-full max-w-3xl">
                // The box is the field: its focus ring goes round the whole of it.
                <div
                    class="rounded-md border border-input bg-transparent focus-within:outline-2"
                >
                    <textarea
                        id="assistant-question"
                        name="question"
                        data-assistant-input=""
                        rows="1"
                        required=""
                        maxlength=(maxlength(telmoni_agent::QUESTION_MAX_CHARS))
                        disabled=(!enabled)
                        aria-label="Ask the assistant"
                        placeholder=(placeholder)
                        :value=$(draft.get())
                        @input=$(|e: Event| draft.set(e.target.value))
                        class="block max-h-40 min-h-10 w-full resize-none border-0 bg-transparent px-gutter pt-2.5 pb-1 text-sm outline-none [field-sizing:content] placeholder:text-muted-foreground disabled:cursor-not-allowed disabled:opacity-50"
                    >
                        (typed(cx, "question").unwrap_or_default())
                    </textarea>
                    <div
                        class="flex items-center justify-between gap-gutter px-gutter pb-2"
                    >
                        <p
                            class="flex min-w-0 items-center gap-gutter text-xs text-muted-foreground"
                        >
                            icon(
                                data: INFO,
                                attrs: attributes! { class="size-icon shrink-0" }
                            )
                            <span class="truncate">
                                "Asking about "
                                <bdi>(workspace_name)</bdi>
                            </span>
                        </p>
                        if running {
                            <button
                                type="submit"
                                form="assistant-stop"
                                aria-label="Stop response"
                                title="Stop"
                                @click=$(async |e: Event| {
                                    e.prevent_default();
                                    let refused = stop_assistant(
                                        workspace.to_owned(),
                                        selected.to_owned(),
                                    ).await;
                                    notice.set(refused);
                                })
                                class="flex size-control shrink-0 cursor-pointer items-center justify-center rounded-full button-fill transition-colors"
                            >
                                icon(
                                    data: SQUARE,
                                    attrs: attributes! { class="size-3 fill-current" }
                                )
                            </button>
                        } else {
                            <button
                                type="submit"
                                disabled=(!enabled)
                                data-assistant-send=""
                                aria-label="Send"
                                title="Send"
                                class="flex size-control shrink-0 cursor-pointer items-center justify-center rounded-full button-fill transition-colors disabled:cursor-not-allowed disabled:opacity-50"
                            >
                                icon(
                                    data: ARROW_UP,
                                    attrs: attributes! { class="size-icon" }
                                )
                            </button>
                        }
                    </div>
                </div>
                <p class="pt-2 text-center text-xs text-muted-foreground">
                    "Answers can be incomplete. Check the linked documentation."
                </p>
                <p class="text-center text-xs text-muted-foreground">
                    "Your questions, recent messages and workspace context are sent to this installation's configured AI provider."
                </p>
            </div>
        </form>
        // Stop's own form, so a draft in the field is neither sent nor needed.
        if running {
            <form id="assistant-stop" method="post" action=(action) hidden="">
                <input type="hidden" name="intent" value="stop">
                <input type="hidden" name="conversation" value=(&selected)>
                <input type="hidden" name="return_to" value=(here)>
            </form>
        }
    })
}

/// One saved conversation: open it, or delete it after asking.
#[component]
async fn history_row(cx: &Cx, id: String, title: String, active: bool) -> Result<impl View> {
    let Asking {
        workspace,
        action,
        here,
        window,
        ..
    } = context::<Asking>(cx);
    // Its own copies: the browser's side of the form takes them with it.
    let workspace = workspace.clone();
    let Window {
        conversation,
        history,
        revision,
        notice,
        ..
    } = window.clone();
    let delete = attributes! {
        @submit=$(async |e: Event| {
            e.prevent_default();
            let refused = delete_assistant(workspace.to_owned(), id.to_owned()).await;
            if refused.is_empty() {
                if conversation.get() == id {
                    conversation.set("".to_owned());
                }
                revision.increment();
            } else {
                notice.set(refused);
            }
        })
    };
    Ok(view! {
        <li
            class=(class!(
                "flex items-center justify-between gap-gutter rounded-full px-gutter py-1.5 text-sm transition-colors",
                "bg-accent text-accent-foreground" if active else "hover:bg-accent/50",
            ))
        >
            <a
                href=(links::with_assistant(here, &id))
                aria-current=(active.then_some("true"))
                @click=$(|e: Event| {
                    e.prevent_default();
                    notice.set("".to_owned());
                    conversation.set(id.to_owned());
                    history.set(false);
                })
                class="flex min-w-0 flex-1 items-center gap-gutter text-left"
            >
                icon(data: MESSAGE_SQUARE, attrs: attributes! { class=(MUTED_ICON) })
                <span class="truncate"><bdi>(&title)</bdi></span>
            </a>
            confirm(
                label: "Delete conversation",
                question: "Delete this conversation and stop any running response?",
                danger: true,
                action: Some(action.clone()),
                glyph: Some(TRASH),
                form: delete,
                <input type="hidden" name="intent" value="delete">
                <input type="hidden" name="conversation" value=(&id)>
                <input type="hidden" name="return_to" value=(here)>
            )
        </li>
    })
}

#[derive(Deserialize)]
#[serde(tag = "intent", rename_all = "lowercase")]
pub(crate) enum Change {
    Ask {
        request: RequestId,
        question: String,
        conversation: Option<String>,
        return_to: Option<String>,
    },
    Stop {
        conversation: ConversationId,
        return_to: Option<String>,
    },
    Delete {
        conversation: ConversationId,
        return_to: Option<String>,
    },
}

/// The window's forms without JavaScript, posted to the workspace's page: back
/// to the page they were sent from, with the window open on what they changed.
pub(crate) async fn change(cx: &Cx, change: Change) -> Result<SeeOther> {
    require_me(cx).await?;
    let workspace = *workspace::workspace(cx)?;
    let agent = context::<Agent>(cx);
    let back = |return_to: Option<&str>, opened: &str| {
        let path = return_to
            .and_then(links::return_path)
            .unwrap_or_else(|| links::workspace(cx, workspace));
        links::with_assistant(&path, opened)
    };
    let scope = scope(cx, workspace).await.map_err(page_error)?;
    let to = match change {
        Change::Ask {
            request,
            question,
            conversation,
            return_to,
        } => {
            let selected = conversation.as_deref().unwrap_or_default();
            let refused = |e| match e {
                Error::NotFound | Error::Internal | Error::Unauthenticated => {
                    form_error(cx, e, &[])
                }
                refusal => back_to(
                    back(
                        return_to.as_deref(),
                        if selected.is_empty() { "new" } else { selected },
                    ),
                    Notice::Rejected {
                        message: refusal.to_string(),
                        field: None,
                        typed: vec![("question".to_owned(), question.clone())],
                    },
                ),
            };
            let conversation = conversation_id(selected).map_err(page_error)?;
            let id = agent
                .ask(
                    scope,
                    request,
                    conversation,
                    &question,
                    docs::documents(cx).await?,
                )
                .await
                .map_err(refused)?;
            back(return_to.as_deref(), &id.to_string())
        }
        Change::Stop {
            conversation,
            return_to,
        } => {
            agent.stop(&scope, conversation).await.map_err(page_error)?;
            back(return_to.as_deref(), &conversation.to_string())
        }
        Change::Delete {
            conversation,
            return_to,
        } => {
            agent
                .delete(&scope, conversation)
                .await
                .map_err(page_error)?;
            back(return_to.as_deref(), "history")
        }
    };
    Ok(see_other(to))
}
