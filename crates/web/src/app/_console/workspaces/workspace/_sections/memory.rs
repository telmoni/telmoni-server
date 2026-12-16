//! `/workspaces/{workspace}/memory`: the memories the person's machines share
//! here, newest change first, each as its newest version says. Personal
//! memories are their author's alone. An edit or a retirement is a
//! change as a machine's is, made from the version the page showed: when a
//! machine changed it since, the form comes back on the newest version.
//!
//! Whoever runs the workspace also reviews here: the team's proposals that
//! wait, the longest wait first, and one of them opened (`?proposal=`, with
//! its `version=`), which stays that version's address whatever became of it.

use serde::Deserialize;
use telmoni_auth::service::{LISTED, MemoryEdit, Verdict};
use telmoni_types::{
    Action, MemoryId, PersonId, RequestId, WorkspaceId, can,
    dto::Matches,
    memory::{self, Audience, FACT_LEN, Memory, Outcome, Scope, Source, Standing, State},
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
        BADGE, BUTTON, CARD, EMPTY, INPUT, LIST_ROWS, QUIET, ROW_LINK, Section, confirm, maxlength,
        page_header, request_field, utc_time,
    },
    guard::{auth, form_error, form_error_to, page_error, require_me},
    links, load,
    notice::{Notice, flash, notice, typed},
};

#[page(with(Section("Memory")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let workspace = *workspace(cx)?;
    // To anyone who may not review, a proposal's address holds nothing.
    let opened = match links::opened_proposal(cx)? {
        Some((id, version)) => Some(
            auth(cx)
                .proposal(me.id, workspace, id, version)
                .await
                .map_err(page_error)?,
        ),
        None => None,
    };
    let queue = if can(load::workspace(cx).await?.role, Action::ReviewMemories) {
        Some(
            auth(cx)
                .proposals(me.id, workspace)
                .await
                .map_err(page_error)?,
        )
    } else {
        None
    };
    // A refused form's memory is shown even past the list's end.
    let refused = match notice(cx) {
        Some(Notice::Rejected { typed, .. }) => typed
            .iter()
            .find(|(k, _)| k == "memory")
            .and_then(|(_, v)| v.parse::<MemoryId>().ok()),
        _ => None,
    };
    let memories = auth(cx)
        .memories(me.id, workspace, refused)
        .await
        .map_err(page_error)?;
    Ok(view! {
        page_header(title: "Memory")
        <p class="text-sm text-muted-foreground">
            "What your machines share here, last changed first. Only you see personal memories. A proposal for the team waits until the owner or an admin accepts it, as proposed or in other words, or declines it. Other members' agents receive only approved wording."
        </p>
        if let Some(proposal) = &opened {
            proposal_card(proposal: proposal)
        }
        if let Some(queue) = &queue {
            review_queue(queue: queue)
            <h2 class="text-base font-medium">"Your memories"</h2>
        }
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

/// The refusal a form about `id` came back with: its author's form names it
/// as `memory`, a review of it as `proposal`, so neither answers the other.
fn refusal<'a>(cx: &'a Cx, named: &str, id: &str) -> Option<&'a str> {
    match notice(cx)? {
        Notice::Rejected { message, typed, .. }
            if typed.iter().any(|(k, v)| k == named && v == id) =>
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

/// Who wrote a version, as far as that is shared; `developer` says so of
/// its own author.
fn source(source: &Source, developer: &str) -> String {
    match source {
        Source::Developer => developer.to_owned(),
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

/// What a version says: its fact, and the reason for it, if any.
#[component]
async fn words(cx: &Cx, said: &Memory) -> Result<impl View> {
    Ok(view! {
        <div class="flex flex-col gap-1">
            <p class="wrap-anywhere"><bdi>(&said.fact)</bdi></p>
            if let Some(reason) = &said.reason {
                <p class="wrap-anywhere text-muted-foreground"><bdi>(reason)</bdi></p>
            }
        </div>
    })
}

/// Where a version applies, and the clients and models it is kept to.
#[component]
async fn applies(cx: &Cx, said: &Memory) -> Result<impl View> {
    Ok(view! {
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
    })
}

/// One memory: its newest version, any standing beside it, and its forms.
#[component]
async fn memory_card(cx: &Cx, memory: &memory::View) -> Result<impl View> {
    let id = memory.id.to_string();
    let head = &memory.head;
    let said = &head.memory;
    let refused = refusal(cx, "memory", &id);
    let base = head.version.to_string();
    // A newer proposal can follow a decline without changing the team's copy.
    let review = memory
        .review
        .as_ref()
        .filter(|r| r.accepted == Some(head.version) || r.proposal == head.version);
    // A declined proposal stays stored as proposed: its badge says what became of it.
    let badge = match review {
        Some(r) if r.outcome == Outcome::Declined => "declined",
        _ => said.state.as_str(),
    };
    Ok(view! {
        <li
            data-memory=(&id)
            data-state=(said.state.as_str())
            class=(class!(CARD, "flex flex-col gap-gutter p-gutter text-sm"))
        >
            words(said: said)
            <div
                class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground"
            >
                <span class=(BADGE)>(badge)</span>
                <span class=(BADGE)>(said.kind.as_str())</span>
                <span class=(BADGE)>(memory.audience.as_str())</span>
                applies(said: said)
            </div>
            <p class="text-xs text-muted-foreground">
                if let Some(editor) = &head.edited_by {
                    "Edited and accepted by "
                    <bdi>(editor)</bdi>
                } else {
                    <bdi>(source(&said.source, "Written by you"))</bdi>
                    if let Some(review) = review {
                        match review.outcome {
                            Outcome::Accepted => {
                                " · Accepted by "
                            }
                            Outcome::Declined => {
                                " · Declined by "
                            }
                        }
                        <bdi>(&review.reviewer)</bdi>
                    } else if memory.audience == Audience::Team
                        && said.state == State::Proposed {
                        " · Review pending"
                    }
                }
                ", version "
                (head.version.to_string())
                ", "
                utc_time(at: &head.written_at)
            </p>
            if let Some(approved) = &memory.published && approved.version <= head.base {
                version_said(
                    slot: "published",
                    label: Some("Given to the team now"),
                    version: approved
                )
            }
            if !memory.rivals.is_empty() {
                <div
                    data-slot="conflict"
                    class="flex flex-col gap-1 border-l-2 border-destructive pl-gutter"
                >
                    <p>
                        "These versions conflict. Saving here keeps the newest version’s kind, scope and restrictions and resolves the conflict."
                    </p>
                    <ul class="flex flex-col gap-1">
                        #[key(rival.version)]
                        for rival in &memory.rivals {
                            <li class="wrap-anywhere text-muted-foreground">
                                if memory
                                    .published
                                    .as_ref()
                                    .is_some_and(|p| p.version == rival.version) {
                                    "Given to the team now · "
                                }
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
                                if let Some(editor) = &rival.edited_by {
                                    "Edited and accepted by "
                                    <bdi>(editor)</bdi>
                                } else {
                                    <bdi>(source(&rival.memory.source, "Written by you"))</bdi>
                                }
                                ", "
                                utc_time(at: &rival.written_at)
                                <div class="flex flex-wrap items-center gap-2 text-xs">
                                    <span class=(BADGE)>(rival.memory.kind.as_str())</span>
                                    applies(said: &rival.memory)
                                </div>
                            </li>
                        }
                    </ul>
                </div>
            }
            if let Some(message) = refused {
                <p role="alert" class="text-destructive">(message)</p>
            }
            <div class="flex flex-wrap items-start justify-between gap-gutter">
                words_form(
                    intent: "edit",
                    summary: "Edit",
                    submit: "Save",
                    id: &id,
                    base: &base,
                    refused: refused.is_some(),
                    said: said
                )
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

/// A form that rewrites a version's words, folded until it is opened: its
/// author's edit (`edit`), or a reviewer's acceptance in other words
/// (`amend`). After a refusal of it, it stands open on what was typed.
#[component]
async fn words_form(
    cx: &Cx,
    intent: &'static str,
    summary: &'static str,
    submit: &'static str,
    id: &str,
    base: &str,
    refused: bool,
    said: &Memory,
) -> Result<impl View> {
    let retyped = typed(cx, "fact").filter(|_| refused);
    let (fact, reason) = match retyped {
        Some(fact) => (fact, typed(cx, "reason").unwrap_or_default()),
        None => (
            said.fact.as_str(),
            said.reason.as_deref().unwrap_or_default(),
        ),
    };
    let (fact_field, reason_field) = (
        format!("{intent}-fact-{id}"),
        format!("{intent}-reason-{id}"),
    );
    Ok(view! {
        <details open=(retyped.is_some()) class="min-w-0 flex-1">
            <summary class=(class!(QUIET, "cursor-pointer"))>(summary)</summary>
            <form method="post" class="mt-gutter grid gap-gutter">
                <input type="hidden" name="intent" value=(intent)>
                <input type="hidden" name="memory" value=(id)>
                <input type="hidden" name="base" value=(base)>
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
                <div><button type="submit" class=(BUTTON)>(submit)</button></div>
            </form>
        </details>
    })
}

/// The team's proposals that wait for review, the longest wait first, each a
/// link to its own page.
#[component]
async fn review_queue(cx: &Cx, queue: &Matches<memory::Proposal>) -> Result<impl View> {
    let workspace = *workspace(cx)?;
    Ok(view! {
        <section data-slot="review-queue" class="flex flex-col gap-gutter">
            <div class="grid gap-1">
                <h2 class="flex items-center gap-2 text-base font-medium">
                    "Waiting for review"
                    if queue.total > 0 {
                        <span data-slot="waiting" class=(BADGE)>(queue.total)</span>
                    }
                </h2>
                <p class="text-sm text-muted-foreground">
                    "What members propose for the team, the longest wait first. Open a proposal to accept it, as proposed or in other words, or to decline it."
                </p>
            </div>
            if queue.shown.is_empty() {
                <p class=(class!(CARD, EMPTY))>"No proposal is waiting for review."</p>
            } else {
                <ul class=(class!(CARD, LIST_ROWS))>
                    #[key(p.id.0.as_bytes())]
                    for p in &queue.shown {
                        let said = &p.proposed.memory;
                        let replaces = matches!(
                            p.standing,
                            Standing::Waiting { approved: Some(_) },
                        );
                        <li
                            data-proposal=(p.id.to_string())
                            data-version=(p.proposed.version.to_string())
                        >
                            <a
                                (links::nav(
                                    cx,
                                    links::proposal(cx, workspace, p.id, p.proposed.version),
                                ))
                                class=(ROW_LINK)
                            >
                                <span class="flex min-w-0 flex-col gap-1">
                                    <span class="truncate"><bdi>(&said.fact)</bdi></span>
                                    <span
                                        class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground"
                                    >
                                        <span>
                                            "Proposed by "
                                            <bdi>(&p.proposer)</bdi>
                                        </span>
                                        <span class=(BADGE)>(said.kind.as_str())</span>
                                        applies(said: said)
                                        utc_time(at: &p.proposed.written_at)
                                    </span>
                                </span>
                                if replaces {
                                    <span class="shrink-0 text-xs text-muted-foreground">
                                        "Replaces approved wording"
                                    </span>
                                }
                            </a>
                        </li>
                    }
                </ul>
                if queue.total > queue.shown.len() {
                    <p class="text-sm text-muted-foreground">
                        "The "
                        (queue.shown.len())
                        " waiting longest are listed, of "
                        (queue.total)
                        "."
                    </p>
                }
            }
        </section>
    })
}

/// Where a proposal stands, in a word.
fn standing(standing: &Standing) -> &'static str {
    match standing {
        Standing::Waiting { .. } => "waiting",
        Standing::Reviewed { review, .. } => review.outcome.as_str(),
        Standing::Superseded => "superseded",
        Standing::Withdrawn => "withdrawn",
    }
}

/// One version's words and where they apply, under what the page calls it
/// when another is set beside it.
#[component]
async fn version_said(
    cx: &Cx,
    slot: &'static str,
    #[default] label: Option<&'static str>,
    version: &memory::Version,
) -> Result<impl View> {
    let said = &version.memory;
    Ok(view! {
        <div data-slot=(slot) class="flex min-w-0 flex-col gap-2">
            if let Some(label) = label {
                <p class="text-xs text-muted-foreground">
                    (label)
                    ", version "
                    (version.version)
                </p>
            }
            words(said: said)
            <div
                class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground"
            >
                <span class=(BADGE)>(said.kind.as_str())</span>
                applies(said: said)
            </div>
        </div>
    })
}

/// One proposal opened for its review: what it says, who proposed it and
/// where it stands. While it waits, the forms that accept it, accept it in
/// other words or decline it; after that what became of it, and no form.
#[component]
async fn proposal_card(cx: &Cx, proposal: &memory::Proposal) -> Result<impl View> {
    let workspace = *workspace(cx)?;
    let id = proposal.id.to_string();
    let shown = &proposal.proposed;
    let said = &shown.memory;
    let version = shown.version.to_string();
    let refused = refusal(cx, "proposal", &id);
    // The version read beside the proposal: what the team is given now, or
    // the words a reviewer accepted in place of the proposal's.
    let beside = match &proposal.standing {
        Standing::Waiting {
            approved: Some(approved),
        } => Some(("approved", "Given to the team now", approved)),
        Standing::Reviewed {
            accepted: Some(accepted),
            ..
        } if (&accepted.memory.fact, &accepted.memory.reason) != (&said.fact, &said.reason) => {
            Some(("accepted", "Accepted", accepted))
        }
        _ => None,
    };
    Ok(view! {
        <section
            data-slot="proposal"
            data-proposal=(&id)
            data-version=(&version)
            data-standing=(standing(&proposal.standing))
            aria-labelledby="proposal-title"
            class=(class!(CARD, "flex flex-col gap-gutter p-gutter text-sm"))
        >
            <div class="grid gap-1">
                <h2 id="proposal-title" class="text-base font-medium">
                    "Proposal for the team"
                </h2>
                <p class="text-xs text-muted-foreground">
                    "Proposed by "
                    <bdi>(&proposal.proposer)</bdi>
                    " · "
                    <bdi>(source(&said.source, "Written by its proposer"))</bdi>
                    ", version "
                    (&version)
                    ", "
                    utc_time(at: &shown.written_at)
                </p>
            </div>
            if let Some(message) = refused {
                <p role="alert" class="text-destructive">(message)</p>
            }
            <div
                class=(class!("grid gap-gutter", "sm:grid-cols-2" if beside.is_some()))
            >
                version_said(
                    slot: "proposed",
                    label: beside.map(|_| "Proposed"),
                    version: shown
                )
                if let Some((slot, label, other)) = beside {
                    version_said(slot: slot, label: Some(label), version: other)
                }
            </div>
            match &proposal.standing {
                Standing::Waiting { approved } => {
                    if approved.is_some() {
                        <p class="text-muted-foreground">
                            "Accepting this proposal replaces what the team is given now."
                        </p>
                    }
                    <div class="flex flex-wrap items-start justify-between gap-gutter">
                        words_form(
                            intent: "amend",
                            summary: "Edit and accept",
                            submit: "Accept as edited",
                            id: &id,
                            base: &version,
                            refused: refused.is_some(),
                            said: said
                        )
                        <div class="flex items-center gap-gutter">
                            confirm(
                                label: "Decline",
                                question: "Decline this proposal? Its outcome stands: other words need a new proposal.",
                                <input type="hidden" name="intent" value="decline">
                                <input type="hidden" name="memory" value=(&id)>
                                <input type="hidden" name="base" value=(&version)>
                                request_field()
                            )
                            <form method="post">
                                <input type="hidden" name="intent" value="accept">
                                <input type="hidden" name="memory" value=(&id)>
                                <input type="hidden" name="base" value=(&version)>
                                request_field()
                                <button type="submit" class=(BUTTON)>"Accept"</button>
                            </form>
                        </div>
                    </div>
                }
                Standing::Reviewed { review, .. } => {
                    <p data-slot="outcome">
                        match (review.outcome, beside.is_some()) {
                            (Outcome::Declined, _) => {
                                "Declined by "
                            }
                            (Outcome::Accepted, true) => {
                                "Accepted in other words by "
                            }
                            (Outcome::Accepted, false) => {
                                "Accepted as proposed by "
                            }
                        }
                        <bdi>(&review.reviewer)</bdi>
                        ", "
                        utc_time(at: &review.reviewed_at)
                        if let Some(made) = review.accepted {
                            ", as version "
                            (made)
                        }
                        ". This outcome stands."
                    </p>
                }
                Standing::Superseded => {
                    <p data-slot="outcome">
                        "Its proposer changed it: this version was never reviewed."
                    </p>
                }
                Standing::Withdrawn => {
                    <p data-slot="outcome">
                        "Its proposer withdrew it: this version was never reviewed."
                    </p>
                }
            }
            if let Some(newer) = proposal.waiting {
                <p data-slot="waiting-now">
                    "A later version of this memory waits for review now. "
                    <a
                        (links::nav(
                            cx,
                            links::proposal(cx, workspace, proposal.id, newer),
                        ))
                        class="underline underline-offset-4"
                    >
                        "Open version "
                        (newer)
                    </a>
                </p>
            }
        </section>
    })
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Intent {
    Edit,
    Retire,
    Accept,
    /// Accept in the words the form carries.
    Amend,
    Decline,
}

/// What a form here sends: which memory, the version it showed, and for a
/// change of words the words. Its author's form changes the memory from that
/// version; a reviewer's reviews that version, and no other.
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

impl Change {
    /// The words typed: the fact, and the reason unless it was left blank.
    fn words(&self) -> (String, Option<String>) {
        (
            self.fact.trim().to_owned(),
            Some(self.reason.trim())
                .filter(|reason| !reason.is_empty())
                .map(str::to_owned),
        )
    }

    /// What a refusal puts back on the page: the form's subject, named as
    /// `named`, and the words when the form carried any.
    fn typed<'a>(&'a self, named: &'static str, id: &'a str) -> Vec<(&'static str, &'a str)> {
        let mut typed = vec![(named, id)];
        if matches!(self.intent, Intent::Edit | Intent::Amend) {
            typed.extend([
                ("fact", self.fact.as_str()),
                ("reason", self.reason.as_str()),
            ]);
        }
        typed
    }
}

#[route(POST)]
async fn change(cx: &Cx, Form(change): Form<Change>) -> Result<SeeOther> {
    let me = require_me(cx).await?;
    let workspace = *workspace(cx)?;
    let (fact, reason) = change.words();
    match change.intent {
        Intent::Edit => {
            edit(
                cx,
                me.id,
                workspace,
                &change,
                MemoryEdit::Words { fact, reason },
            )
            .await
        }
        Intent::Retire => edit(cx, me.id, workspace, &change, MemoryEdit::Retire).await,
        Intent::Accept => review(cx, me.id, workspace, &change, Verdict::Accept).await,
        Intent::Amend => {
            review(
                cx,
                me.id,
                workspace,
                &change,
                Verdict::Edit { fact, reason },
            )
            .await
        }
        Intent::Decline => review(cx, me.id, workspace, &change, Verdict::Decline).await,
    }
}

/// Its author's change to a memory, from the version the form showed.
async fn edit(
    cx: &Cx,
    me: PersonId,
    workspace: WorkspaceId,
    form: &Change,
    edit: MemoryEdit,
) -> Result<SeeOther> {
    let id = form.memory.to_string();
    let saved = match edit {
        MemoryEdit::Words { .. } => "Memory saved.",
        MemoryEdit::Retire => "Memory retired.",
    };
    auth(cx)
        .edit_memory(me, workspace, form.memory, (form.base, form.request), edit)
        .await
        .map_err(|e| form_error(cx, e, &form.typed("memory", &id)))?;
    flash(cx, saved);
    Ok(see_other(links::memory(cx, workspace)))
}

/// A review of the proposal the form showed, that version alone. Its
/// answer, a refusal too, is that proposal's own page.
async fn review(
    cx: &Cx,
    me: PersonId,
    workspace: WorkspaceId,
    form: &Change,
    verdict: Verdict,
) -> Result<SeeOther> {
    let id = form.memory.to_string();
    let answer = links::proposal(cx, workspace, form.memory, form.base);
    let reviewed = auth(cx)
        .review_memory(
            me,
            workspace,
            form.memory,
            (form.base, form.request),
            verdict,
        )
        .await
        .map_err(|e| form_error_to(cx, e, answer.clone(), &form.typed("proposal", &id)))?;
    flash(
        cx,
        match reviewed.review.outcome {
            Outcome::Accepted => "Proposal accepted.",
            Outcome::Declined => "Proposal declined.",
        },
    );
    Ok(see_other(answer))
}
