//! `/workspaces/{workspace}/evaluations`: the evaluations' records the
//! members' machines sent here. For each kind of work, how often each agent's
//! run was kept; the records, newest first; and one record's runs side by
//! side (`?record=`). A measure not taken reads "—", never 0.

use telmoni_auth::service::LISTED;
use telmoni_types::evaluation::{AgentTally, KindTally, Recorded, Run};
use topcoat::{
    Result,
    context::Cx,
    router::page,
    view::{View, class, component, view},
};

use super::workspace;
use crate::{
    components::{
        BADGE, CARD, EMPTY, Section, TABLE_HEAD, TH, TIME_CELL, page_header, section_card,
        table_card, utc_time,
    },
    guard::{auth, page_error, require_me},
    links,
};

#[page(with(Section("Evaluations")))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let me = require_me(cx).await?;
    let workspace = *workspace(cx)?;
    let (records, tallies) = auth(cx)
        .evaluations(me.id, workspace)
        .await
        .map_err(page_error)?;
    let shown = match links::shown_record(cx)? {
        Some(id) => Some(
            auth(cx)
                .evaluation(me.id, workspace, id)
                .await
                .map_err(page_error)?,
        ),
        None => None,
    };
    Ok(view! {
        page_header(title: "Evaluations")
        if let Some(recorded) = &shown {
            side_by_side(recorded: recorded)
        }
        if records.is_empty() {
            <p class=(class!(CARD, EMPTY))>
                "No evaluations yet. The records this workspace's members share are listed here."
            </p>
        } else {
            kept_by_kind(tallies: &tallies)
            table_card(
                <thead class=(TABLE_HEAD)>
                    <tr class="border-b border-border">
                        <th class=(TH)>"When"</th>
                        <th class=(TH)>"Task"</th>
                        <th class=(TH)>"Kind"</th>
                        <th class=(TH)>"Repository"</th>
                        <th class=(TH)>"Kept"</th>
                    </tr>
                </thead>
                <tbody class="divide-y divide-border">
                    #[key(r.evaluation.id.0.as_bytes())]
                    for r in &records {
                        let e = &r.evaluation;
                        <tr data-record=(e.id.to_string())>
                            <td class=(TIME_CELL)>utc_time(at: &r.recorded_at)</td>
                            <td class="px-gutter py-2">
                                <a
                                    (links::nav(cx, links::evaluation(cx, workspace, e.id)))
                                    class="underline-offset-4 hover:underline"
                                >
                                    <bdi>(&e.label)</bdi>
                                </a>
                            </td>
                            <td class="px-gutter py-2"><bdi>(&e.kind)</bdi></td>
                            <td class="px-gutter py-2"><bdi>(&e.repository)</bdi></td>
                            <td class="px-gutter py-2">
                                match e.runs.iter().find(|run| run.kept) {
                                    Some(run) => {
                                        <bdi>(agent(&run.client, run.model.as_deref()))</bdi>
                                    }
                                    None => {
                                        <span class="text-muted-foreground">"None kept"</span>
                                    }
                                }
                            </td>
                        </tr>
                    }
                </tbody>
            )
            if records.len() >= LISTED {
                <p class="text-sm text-muted-foreground">
                    "The "
                    (LISTED.to_string())
                    " newest records are listed; what each kind kept counts them all."
                </p>
            }
        }
    })
}

/// A client and, when named, its model: "claude · opus".
fn agent(client: &str, model: Option<&str>) -> String {
    match model {
        Some(model) => format!("{client} · {model}"),
        None => client.to_owned(),
    }
}

/// "1 evaluation", "2 evaluations".
fn counted(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// For each kind of work, how often each agent's run was kept.
#[component]
async fn kept_by_kind(cx: &Cx, tallies: &[KindTally]) -> Result<impl View> {
    Ok(view! {
        section_card(
            title: "Kept, by kind of work",
            description: "How often each agent's run was the one kept, of the runs it made. A record sent again counts once.",
            #[key(tally.kind.as_bytes())]
            for tally in tallies {
                <div data-kind=(&tally.kind) class="grid gap-1">
                    <p>
                        <bdi class="font-medium">(&tally.kind)</bdi>
                        <span class="text-muted-foreground">
                            " · "
                            (counted(tally.evaluations, "evaluation", "evaluations"))
                            if tally.none_kept > 0 {
                                ", "
                                (tally.none_kept.to_string())
                                " with none kept"
                            }
                        </span>
                    </p>
                    <ul class="grid gap-1 text-muted-foreground">
                        #[key(index)]
                        for (index, a) in tally.agents.iter().enumerate() {
                            agent_tally(tally: a)
                        }
                    </ul>
                </div>
            }
        )
    })
}

#[component]
async fn agent_tally(cx: &Cx, tally: &AgentTally) -> Result<impl View> {
    Ok(view! {
        <li data-agent=(agent(&tally.client, tally.model.as_deref()))>
            <bdi class="text-foreground">
                (agent(&tally.client, tally.model.as_deref()))
            </bdi>
            ": kept "
            (tally.kept.to_string())
            " of "
            (counted(tally.runs, "run", "runs"))
        </li>
    })
}

/// One record's runs, a column each, and what the record says of itself.
#[component]
async fn side_by_side(cx: &Cx, recorded: &Recorded) -> Result<impl View> {
    let e = &recorded.evaluation;
    let measured = |measure: fn(&Run) -> Option<String>| -> Vec<Option<String>> {
        e.runs.iter().map(measure).collect()
    };
    let rows: Vec<(&str, Vec<Option<String>>)> = vec![
        ("Client version", measured(|r| r.client_version.clone())),
        ("Mode", measured(|r| r.mode.clone())),
        ("Effort", measured(|r| r.effort.clone())),
        ("Ended", measured(|r| Some(r.ended.as_str().to_owned()))),
        (
            "Tests",
            measured(|r| r.tests.map(|tests| tests.as_str().to_owned())),
        ),
        (
            "Files changed",
            measured(|r| r.files.map(|n| n.to_string())),
        ),
        ("Lines added", measured(|r| r.added.map(|n| n.to_string()))),
        (
            "Lines removed",
            measured(|r| r.removed.map(|n| n.to_string())),
        ),
        ("Seconds", measured(|r| r.seconds.map(|n| n.to_string()))),
        ("Tokens", measured(|r| r.tokens.map(|n| n.to_string()))),
        (
            "Permission requests",
            measured(|r| r.requests.map(|n| n.to_string())),
        ),
        ("Score", measured(|r| r.score.map(|s| format!("{s:.1}")))),
    ];
    let mut about = vec![format!("{} in {}", e.kind, e.repository)];
    about.push(match e.baseline {
        Some(tests) => format!("tests {} before the runs", tests.as_str()),
        None => "no tests before the runs".to_owned(),
    });
    if let Some(set) = &e.set {
        about.push(format!("from the task set {set}"));
    }
    if e.new_release {
        about.push("on a new release".to_owned());
    }
    if let Some(judge) = &e.judge {
        about.push(format!("scored by {judge}"));
    }
    if e.blind {
        about.push("chosen blind".to_owned());
    }
    Ok(view! {
        <section data-shown=(e.id.to_string()) class="flex flex-col gap-gutter">
            <div class="grid gap-1">
                <h2 class="text-base font-medium wrap-anywhere">
                    <bdi>(&e.label)</bdi>
                </h2>
                <p class="text-sm text-muted-foreground">
                    <bdi>(about.join(", "))</bdi>
                    ". Recorded "
                    utc_time(at: &recorded.recorded_at)
                </p>
            </div>
            table_card(
                <thead class=(TABLE_HEAD)>
                    <tr class="border-b border-border">
                        <th class=(TH)></th>
                        #[key(index)]
                        for (index, run) in e.runs.iter().enumerate() {
                            <th class=(TH)>
                                <bdi class="text-foreground">
                                    (agent(&run.client, run.model.as_deref()))
                                </bdi>
                                if run.kept {
                                    " "
                                    <span data-kept="" class=(BADGE)>"kept"</span>
                                }
                            </th>
                        }
                    </tr>
                </thead>
                <tbody class="divide-y divide-border">
                    #[key(label)]
                    for (label, values) in rows {
                        <tr>
                            <th
                                scope="row"
                                class="px-gutter py-2 text-left font-normal text-muted-foreground"
                            >
                                (label)
                            </th>
                            #[key(index)]
                            for (index, value) in values.into_iter().enumerate() {
                                <td class="px-gutter py-2 tabular-nums">
                                    match value {
                                        Some(value) => {
                                            <bdi>(value)</bdi>
                                        }
                                        None => {
                                            <span data-unmeasured="" title="Not measured">
                                                "—"
                                                <span class="sr-only">" (not measured)"</span>
                                            </span>
                                        }
                                    }
                                </td>
                            }
                        </tr>
                    }
                </tbody>
            )
            if e.runs.iter().all(|run| !run.kept) {
                <p class="text-sm text-muted-foreground">"No run was kept."</p>
            }
        </section>
    })
}
