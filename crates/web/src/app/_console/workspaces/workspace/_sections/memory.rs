//! `/workspaces/{workspace}/memory`: the memories the person's machines share
//! here, newest change first, each as its newest version says. They are its
//! author's alone, a team one too until review. An edit or a retirement is a
//! change as a machine's is, made from the version the page showed: when a
//! machine changed it since, the form comes back on the newest version.

use serde::Deserialize;
use telmoni_auth::service::{LISTED, MemoryEdit};
use telmoni_types::{
    MemoryId, RequestId,
    memory::{self, FACT_LEN, Scope, Source, State},
};
use topcoat::{
    Result,
    context::Cx,
    router::{
        content::Form,
        error::{SeeOther, see_other},
        page, route,
    },
    view::{View, class, component, view},
};

use super::workspace;
use crate::{
    components::{
        BADGE, BUTTON, CARD, EMPTY, INPUT, QUIET, Section, confirm, maxlength, page_header,
        request_field, utc_time,
    },
    guard::{auth, form_error, page_error, require_me},
    links,
    notice::{Notice, flash, notice, typed},
};

#[page(with(Section("Memory")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    // A refused form's memory is shown even past the list's end.
    let refused = match notice(cx) {
        Some(Notice::Rejected { typed, .. }) => typed
            .iter()
            .find(|(k, _)| k == "memory")
            .and_then(|(_, v)| v.parse::<MemoryId>().ok()),
        _ => None,
    };
    let memories = auth(cx)
        .memories(me.id, *workspace(cx)?, refused)
        .await
        .map_err(page_error)?;
    Ok(view! {
        page_header(title: "Memory")
        <p class="text-sm text-muted-foreground">
            "What your machines share here, last changed first. Only you see your memories, one proposed for the team included."
        </p>
        if memories.is_empty() {
            <p class=(class!(CARD, EMPTY))>
                "No memories yet. The memories your machines share with this workspace are listed here."
            </p>
        } else {
            <ul class="flex flex-col gap-gutter">
                #[key(m.id.0.as_bytes())]
                for m in &memories {
                    memory_card(memory: m)
                }
            </ul>
            if memories.len() >= LISTED {
                <p class="text-sm text-muted-foreground">
                    "The "
                    (LISTED.to_string())
                    " most recently changed are listed."
                </p>
            }
        }
    })
}

/// The refusal a form about the memory `id` came back with.
fn refusal<'a>(cx: &'a Cx, id: &str) -> Option<&'a str> {
    match notice(cx)? {
        Notice::Rejected { message, typed, .. }
            if typed.iter().any(|(k, v)| k == "memory" && v == id) =>
        {
            Some(message)
        }
        _ => None,
    }
}

/// Where a memory applies, in words.
fn scope(scope: &Scope) -> String {
    match scope {
        Scope::Everywhere => "Everywhere".to_owned(),
        Scope::Project { repository } => format!("In {repository}"),
        Scope::Paths { repository, paths } => format!("In {repository}: {}", paths.join(", ")),
    }
}

/// Who wrote a version, as far as that is shared.
fn source(source: &Source) -> String {
    match source {
        Source::Developer => "Written by you".to_owned(),
        Source::Agent {
            client,
            model: None,
        } => format!("Saved by {client}"),
        Source::Agent {
            client,
            model: Some(model),
        } => format!("Saved by {client} on {model}"),
    }
}

/// One memory: its newest version, any standing beside it, and its forms.
#[component]
async fn memory_card(cx: &Cx, memory: &memory::View) -> Result<impl View> {
    let id = memory.id.to_string();
    let head = &memory.head;
    let said = &head.memory;
    let refused = refusal(cx, &id);
    // After a refused edit, what was typed; else what the newest version says.
    let retyped = refused.and(typed(cx, "fact"));
    let (fact, reason) = match retyped {
        Some(fact) => (fact, typed(cx, "reason").unwrap_or_default()),
        None => (
            said.fact.as_str(),
            said.reason.as_deref().unwrap_or_default(),
        ),
    };
    let base = head.version.to_string();
    let (fact_field, reason_field) = (format!("fact-{id}"), format!("reason-{id}"));
    Ok(view! {
        <li
            data-memory=(&id)
            data-state=(said.state.as_str())
            class=(class!(CARD, "flex flex-col gap-gutter p-gutter text-sm"))
        >
            <div class="flex flex-col gap-1">
                <p class="wrap-anywhere"><bdi>(&said.fact)</bdi></p>
                if let Some(reason) = &said.reason {
                    <p class="wrap-anywhere text-muted-foreground">
                        <bdi>(reason)</bdi>
                    </p>
                }
            </div>
            <div
                class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground"
            >
                <span class=(BADGE)>(said.state.as_str())</span>
                <span class=(BADGE)>(said.kind.as_str())</span>
                <span class=(BADGE)>(memory.audience.as_str())</span>
                <bdi class="wrap-anywhere">(scope(&said.scope))</bdi>
                if !said.clients.is_empty() {
                    <span>
                        "· for "
                        <bdi>(said.clients.join(", "))</bdi>
                    </span>
                }
                if !said.models.is_empty() {
                    <span>
                        "· on "
                        <bdi>(said.models.join(", "))</bdi>
                    </span>
                }
            </div>
            <p class="text-xs text-muted-foreground">
                <bdi>(source(&said.source))</bdi>
                ", version "
                (head.version.to_string())
                ", "
                utc_time(at: &head.written_at)
            </p>
            if !memory.rivals.is_empty() {
                <div
                    data-slot="conflict"
                    class="flex flex-col gap-1 border-l-2 border-destructive pl-gutter"
                >
                    <p>
                        "Changed on two machines from the same version. Each change stands until the memory is saved again here:"
                    </p>
                    <ul class="flex flex-col gap-1">
                        #[key(rival.version)]
                        for rival in &memory.rivals {
                            <li class="wrap-anywhere text-muted-foreground">
                                "Version "
                                (rival.version.to_string())
                                ": "
                                <bdi class="text-foreground">(&rival.memory.fact)</bdi>
                                if let Some(reason) = &rival.memory.reason {
                                    " ("
                                    <bdi>(reason)</bdi>
                                    ")"
                                }
                                ", "
                                (rival.memory.state.as_str())
                                ". "
                                <bdi>(source(&rival.memory.source))</bdi>
                                ", "
                                utc_time(at: &rival.written_at)
                            </li>
                        }
                    </ul>
                </div>
            }
            if let Some(message) = refused {
                <p role="alert" class="text-destructive">(message)</p>
            }
            <div class="flex flex-wrap items-start justify-between gap-gutter">
                <details open=(retyped.is_some()) class="min-w-0 flex-1">
                    <summary class=(class!(QUIET, "cursor-pointer"))>"Edit"</summary>
                    <form method="post" class="mt-gutter grid gap-gutter">
                        <input type="hidden" name="intent" value="edit">
                        <input type="hidden" name="memory" value=(&id)>
                        <input type="hidden" name="base" value=(&base)>
                        request_field()
                        <label for=(&fact_field) class="grid gap-1.5">
                            "Fact"
                            <input
                                id=(&fact_field)
                                type="text"
                                name="fact"
                                required=""
                                maxlength=(maxlength(FACT_LEN))
                                value=(fact)
                                class=(INPUT)
                            >
                        </label>
                        <label for=(&reason_field) class="grid gap-1.5">
                            "Why (optional)"
                            <input
                                id=(&reason_field)
                                type="text"
                                name="reason"
                                maxlength=(maxlength(FACT_LEN))
                                value=(reason)
                                class=(INPUT)
                            >
                        </label>
                        <div><button type="submit" class=(BUTTON)>"Save"</button></div>
                    </form>
                </details>
                if said.state != State::Retired {
                    confirm(
                        label: "Retire",
                        question: "Retire this memory? Your machines stop giving it to agents, and each learns it was retired.",
                        danger: true,
                        <input type="hidden" name="intent" value="retire">
                        <input type="hidden" name="memory" value=(&id)>
                        <input type="hidden" name="base" value=(&base)>
                        request_field()
                    )
                }
            </div>
        </li>
    })
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Intent {
    Edit,
    Retire,
}

/// What a memory's form sends: which memory, the version it showed, and
/// for an edit the words.
#[derive(Deserialize)]
struct Change {
    intent: Intent,
    memory: MemoryId,
    base: i64,
    request: RequestId,
    #[serde(default)]
    fact: String,
    #[serde(default)]
    reason: String,
}

#[route(POST)]
async fn change(cx: &Cx, Form(change): Form<Change>) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    let workspace = *workspace(cx)?;
    let edit = match change.intent {
        Intent::Edit => MemoryEdit::Words {
            fact: change.fact.trim().to_owned(),
            reason: Some(change.reason.trim())
                .filter(|reason| !reason.is_empty())
                .map(str::to_owned),
        },
        Intent::Retire => MemoryEdit::Retire,
    };
    let id = change.memory.to_string();
    let mut typed = vec![("memory", id.as_str())];
    if change.intent == Intent::Edit {
        typed.extend([
            ("fact", change.fact.as_str()),
            ("reason", change.reason.as_str()),
        ]);
    }
    auth(cx)
        .edit_memory(
            me.id,
            workspace,
            change.memory,
            (change.base, change.request),
            edit,
        )
        .await
        .map_err(|e| form_error(cx, e, &typed))?;
    flash(
        cx,
        match change.intent {
            Intent::Edit => "Memory saved.",
            Intent::Retire => "Memory retired.",
        },
    );
    Ok(see_other(links::memory(cx, workspace)))
}
