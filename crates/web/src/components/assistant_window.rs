//! The assistant's floating window over the console: its title bar, its
//! buttons and the grips that move and size it (console.js).

use topcoat::{
    Result,
    context::Cx,
    icon::icon,
    runtime::{Event, Signal, signal},
    view::{View, attributes, class, component, view},
};

use super::{
    classes::ICON_BUTTON,
    console::{Here, Place},
    icons::{HISTORY, MAXIMIZE, MESSAGE_SQUARE, MINIMIZE, MINUS, PLUS},
};
use crate::{assistant, links};

/// The assistant window's grips: the right edge lies wholly outside, clear of
/// the conversation's scrollbar; a corner is the larger target.
const ASSISTANT_EDGES: &[(&str, &str)] = &[
    ("n", "inset-x-3 -top-1 h-2 cursor-ns-resize"),
    ("s", "inset-x-3 -bottom-1 h-2 cursor-ns-resize"),
    ("e", "inset-y-3 -right-1.5 w-1.5 cursor-ew-resize"),
    ("w", "inset-y-3 -left-1 w-2 cursor-ew-resize"),
    ("nw", "-top-1.5 -left-1.5 size-4 cursor-nwse-resize"),
    ("se", "-right-1.5 -bottom-1.5 size-4 cursor-nwse-resize"),
    ("ne", "-top-1.5 -right-1.5 size-4 cursor-nesw-resize"),
    ("sw", "-bottom-1.5 -left-1.5 size-4 cursor-nesw-resize"),
];

/// The assistant floats over the console without shutting it off, after the
/// page in keyboard order. console.js moves and sizes it by its title bar and
/// edges, and remembers where it was left. Its state is signals, so it stays
/// as it was while pages change in place.
#[component]
pub(super) async fn assistant_window(
    cx: &Cx,
    open: Signal<bool>,
    here: &Here,
) -> Result<impl View> {
    let page_path = links::here_without_panel(cx);
    let opened = assistant::opened(cx);
    let (first_conversation, first_history) =
        opened.map_or((String::new(), false), |o| (o.conversation, o.history));
    let back_from_history = if first_conversation.is_empty() {
        "new".to_owned()
    } else {
        first_conversation.clone()
    };
    let conversation = signal(cx, move || first_conversation);
    let history = signal(cx, move || first_history);
    let notice = signal(cx, String::new);
    let full = signal(cx, || false);
    // Only in a workspace: the person's own pages are no place to ask from.
    let (workspace, workspace_name) = match (&here.workspace, here.place) {
        (Some(o), Some(Place::Workspace)) => (o.id.to_string(), o.name.clone()),
        _ => (String::new(), String::new()),
    };
    let at = assistant::Where {
        workspace,
        workspace_name,
        here: page_path.clone(),
    };
    Ok(view! {
        <div
            id="assistant"
            :hidden=$(!open.get())
            :data-mode=$(if full.get() { "full" } else { "float" })
            class="group/assistant fixed z-[55]"
        >
            <section
                id="assistant-window"
                role="dialog"
                aria-modal="false"
                aria-labelledby="assistant-title"
                tabindex="-1"
                class="flex size-full flex-col overflow-hidden rounded-menu border border-border bg-card text-card-foreground shadow-menu outline-none"
            >
                <div
                    data-assistant-bar=""
                    class="flex shrink-0 items-center gap-gutter p-gutter select-none"
                >
                    <h2
                        id="assistant-title"
                        class="flex min-w-0 items-center gap-gutter text-base font-medium"
                    >
                        <span class="truncate">"Assistant"</span>
                    </h2>
                    <div class="ml-auto flex shrink-0 items-center gap-0.5">
                        <a
                            href=(links::with_assistant(&page_path, "new"))
                            aria-label="New conversation"
                            title="New conversation"
                            @click=$(|e: Event| {
                                e.prevent_default();
                                conversation.set("".to_owned());
                                history.set(false);
                                notice.set("".to_owned());
                            })
                            class=(ICON_BUTTON)
                        >
                            icon(data: PLUS, attrs: attributes! { class="size-icon" })
                        </a>
                        <a
                            href=(links::with_assistant(
                                &page_path,
                                if first_history { &back_from_history } else { "history" },
                            ))
                            :aria-label=$(if history.get() {
                                "Back to the conversation"
                            } else {
                                "Conversation history"
                            })
                            :title=$(if history.get() {
                                "Back to the conversation"
                            } else {
                                "Conversation history"
                            })
                            :data-history=$(if history.get() { "true" } else { "false" })
                            @click=$(|e: Event| {
                                e.prevent_default();
                                history.toggle();
                            })
                            class=(class!(ICON_BUTTON, "group/history"))
                        >
                            icon(
                                data: HISTORY,
                                attrs: attributes! {
                                    class="size-icon group-data-[history=true]/history:hidden"
                                }
                            )
                            icon(
                                data: MESSAGE_SQUARE,
                                attrs: attributes! {
                                    class="hidden size-icon group-data-[history=true]/history:block"
                                }
                            )
                        </a>
                        <button
                            type="button"
                            data-assistant-size=""
                            :aria-label=$(if full.get() {
                                "Exit full size"
                            } else {
                                "Full size"
                            })
                            :title=$(if full.get() {
                                "Exit full size"
                            } else {
                                "Full size"
                            })
                            @click=$(|_e: Event| full.toggle())
                            class=(ICON_BUTTON)
                        >
                            icon(
                                data: MAXIMIZE,
                                attrs: attributes! {
                                    class="size-icon group-data-[mode=full]/assistant:hidden"
                                }
                            )
                            icon(
                                data: MINIMIZE,
                                attrs: attributes! {
                                    class="hidden size-icon group-data-[mode=full]/assistant:block"
                                }
                            )
                        </button>
                        <a
                            href=(&page_path)
                            data-assistant-close=""
                            aria-label="Minimize the assistant"
                            title="Minimize"
                            @click=$(|e: Event| {
                                e.prevent_default();
                                open.set(false);
                            })
                            class=(ICON_BUTTON)
                        >
                            icon(data: MINUS, attrs: attributes! { class="size-icon" })
                        </a>
                    </div>
                </div>
                assistant::assistant_body(
                    at: at,
                    open: open.clone(),
                    conversation: conversation.clone(),
                    history: history.clone(),
                    notice: notice.clone()
                )
            </section>
            // Grips straddling each edge and corner; none at full size.
            #[key(*edge)]
            for (edge, place) in ASSISTANT_EDGES {
                <div
                    data-assistant-edge=(*edge)
                    aria-hidden="true"
                    class=(class!(
                        "absolute touch-none group-data-[mode=full]/assistant:hidden",
                        *place,
                    ))
                ></div>
            }
        </div>
    })
}
