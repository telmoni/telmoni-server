//! The public home page and a hand-off between coding agents.

use topcoat::{
    Result,
    context::Cx,
    view::{View, class, component, view},
};

use crate::{
    components::{PaperPage, SPLASH_FRAME, brand::DESCRIPTION, paper_shell},
    embedded::signed_in,
    links,
};

pub(super) fn content(cx: &Cx) -> impl View {
    let signed_in = signed_in(cx);
    let (start, start_href) = match links::signup(cx) {
        Some(href) => ("Create an account", href),
        None => ("Sign in", links::login(cx)),
    };
    let ways_in = [
        (start, start_href, false),
        ("Console", links::console_home(cx), true),
    ];
    view! {
        paper_shell(
            page: PaperPage::Splash,
            <main class="splash">
                <div
                    class=(class!(
                        SPLASH_FRAME,
                        "splash-intro grid items-end gap-4 pt-7 pb-5 sm:gap-6 sm:pt-9 sm:pb-6 lg:grid-cols-[minmax(0,1.65fr)_minmax(21rem,1fr)] lg:gap-12 lg:py-14 xl:gap-16",
                    ))
                >
                    <div class="min-w-0 [container-type:inline-size]">
                        <p
                            class="mb-3 flex items-center gap-3 font-mono text-[0.8125rem] text-muted-foreground lg:mb-5"
                        >
                            <span aria-hidden="true" class="size-2.5 bg-brand-unit"></span>
                            "In development"
                            <span aria-hidden="true">"/"</span>
                            "Open source"
                        </p>
                        <h1
                            class="text-[clamp(1.75rem,11.35cqi,4.875rem)] leading-[1.12] font-normal tracking-[-0.055em] lg:text-[clamp(1.75rem,10.65cqi,4.875rem)]"
                        >
                            "Your coding agents. "
                            <span
                                class="block text-[1.52em] leading-[1.01] font-medium tracking-[-0.06em]"
                            >
                                "One thread."
                            </span>
                        </h1>
                    </div>
                    <div
                        class="grid items-center gap-4 sm:max-lg:grid-cols-[minmax(0,1fr)_auto] sm:max-lg:gap-8 lg:gap-7 lg:pb-2"
                    >
                        <p
                            class="max-w-[34ch] text-[1.0625rem] leading-[1.4] tracking-[-0.02em] text-balance sm:text-[clamp(1.125rem,2.5vw,1.375rem)] lg:text-[clamp(1.125rem,1.6vw,1.5rem)] lg:tracking-tight"
                        >
                            (DESCRIPTION)
                        </p>
                        <a
                            href=(links::doc(cx, "quickstart"))
                            class="inline-flex min-h-control items-center text-sm font-medium underline underline-offset-4 hover:decoration-2 sm:text-[0.9375rem]"
                        >
                            "Start a local chat"
                        </a>
                    </div>
                </div>
                thread_example()
                <div class=(SPLASH_FRAME)>
                    <div
                        class="grid items-start gap-9 py-9 md:grid-cols-2 md:gap-10 lg:gap-20 lg:py-16 xl:gap-28"
                    >
                        getting_started()
                        questions()
                    </div>
                    <section
                        aria-labelledby="start"
                        class="flex flex-wrap items-center justify-between gap-4 border-t border-border py-9 lg:gap-6 lg:py-16"
                    >
                        <h2
                            id="start"
                            class="text-[clamp(1.75rem,4vw,3.5rem)] leading-tight font-medium tracking-[-0.05em]"
                        >
                            "Need a workspace?"
                        </h2>
                        <div class="flex flex-wrap items-center gap-gutter">
                            <a
                                href=(links::doc(cx, "server"))
                                class="inline-flex min-h-control items-center text-sm font-medium underline underline-offset-4 hover:decoration-2 sm:text-[0.9375rem]"
                            >
                                "What the server does"
                            </a>
                            <a
                                href=(links::doc(cx, "self-hosting"))
                                class="inline-flex min-h-control items-center text-sm font-medium underline underline-offset-4 hover:decoration-2 sm:text-[0.9375rem]"
                            >
                                "Self-host Telmoni"
                            </a>
                            #[key(label)]
                            for (label, href, for_signed_in) in ways_in {
                                <a
                                    href=(href)
                                    data-signed-in=(if for_signed_in {
                                        "true"
                                    } else {
                                        "false"
                                    })
                                    hidden=(for_signed_in != signed_in)
                                    class="inline-flex min-h-control items-center text-sm font-medium underline-offset-4 hover:underline sm:text-[0.9375rem]"
                                >
                                    (label)
                                </a>
                            }
                        </div>
                    </section>
                </div>
            </main>
        )
    }
}

const SECTION_TITLE: &str =
    "text-[clamp(1.625rem,2.5vw,2rem)] leading-tight font-medium tracking-[-0.04em]";

#[component]
async fn getting_started(cx: &Cx) -> Result<impl View> {
    let guides = [
        (
            "quickstart",
            "Start your first thread",
            "Install Telmoni, find an agent on your computer and start a chat in your code folder.",
        ),
        (
            "hand-offs",
            "Hand work to another agent",
            "Preview what the next agent will receive, then send the task without copying the conversation.",
        ),
        (
            "changes",
            "Inspect a turn and undo it",
            "See which files changed, put a turn back or pick up the thread tomorrow.",
        ),
    ];
    Ok(view! {
        <section aria-labelledby="getting-started" class="grid min-w-0 gap-4 lg:gap-6">
            <h2 id="getting-started" class=(SECTION_TITLE)>"Getting started"</h2>
            <ol class="grid gap-5">
                #[key(slug)]
                for (slug, label, description) in guides {
                    <li>
                        <a
                            href=(links::doc(cx, slug))
                            class="inline-flex min-h-control items-center font-medium underline underline-offset-4 hover:decoration-2"
                        >
                            (label)
                        </a>
                        <p class="max-w-prose text-muted-foreground">(description)</p>
                    </li>
                }
            </ol>
        </section>
    })
}

#[component]
async fn questions(cx: &Cx) -> Result<impl View> {
    let questions = [
        (
            "Do I need a Telmoni account?",
            "No. Start a thread locally with one agent. Each agent handles its own sign-in and usage limits.",
        ),
        (
            "Which coding agents can I use?",
            "Telmoni works with agents that speak the Agent Client Protocol (ACP). Browse the registry or add a compatible agent you already use.",
        ),
        (
            "What leaves my computer?",
            "Telmoni keeps the thread and file snapshots on your computer. The agents you choose can send messages and code to their own providers. Check the preview before bringing a new agent into the thread.",
        ),
        (
            "What does the optional server do?",
            "You can manage workspaces, invite people, connect devices and issue API keys. Thread sync and sharing are planned. Signing in today leaves your local chats on your computer.",
        ),
    ];
    Ok(view! {
        <section aria-labelledby="questions" class="grid min-w-0 gap-4 lg:gap-6">
            <h2 id="questions" class=(SECTION_TITLE)>"Common questions"</h2>
            <div class="divide-y divide-border border-y border-border">
                for (question, answer) in questions {
                    <details>
                        <summary>(question)</summary>
                        <p>(answer)</p>
                    </details>
                }
            </div>
        </section>
    })
}

#[component]
async fn thread_example(cx: &Cx) -> Result<impl View> {
    let steps = [
        ("show-plan", "Plan", "plan-example"),
        ("show-build", "Build", "build-example"),
        ("show-review", "Review", "review-example"),
    ];
    Ok(view! {
        <figure aria-labelledby="example-caption">
            <div class="sample-stage relative isolate px-gutter md:px-10">
                <div class="mx-auto max-w-3xl rounded-sm shadow-surface">
                    <fieldset
                        aria-describedby="example-caption"
                        class="sample-example min-w-0 overflow-hidden rounded-sm bg-card text-foreground dark:bg-background"
                    >
                        <legend class="sr-only">"Follow a coding task"</legend>
                        <div
                            class="flex flex-col items-center justify-between border-b border-border bg-secondary pt-2.5 font-mono sm:flex-row-reverse sm:gap-2 sm:pr-8 sm:pl-5 sm:pt-0 dark:bg-card"
                        >
                            <span
                                id="example-caption"
                                class="text-[0.8125rem] text-muted-foreground"
                            >
                                "Example · CSV export"
                            </span>
                            <div
                                class="sample-steps grid w-full grid-cols-3 gap-0 font-sans sm:flex sm:w-auto"
                            >
                                #[key(id)]
                                for (id, label, panel) in steps {
                                    <label
                                        class="relative inline-flex min-h-control min-w-control cursor-pointer items-center justify-center px-1 text-sm font-medium sm:px-3 sm:text-[0.9375rem]"
                                    >
                                        <input
                                            class="sr-only"
                                            type="radio"
                                            name="sample-step"
                                            id=(id)
                                            aria-controls=(panel)
                                            checked=(id == "show-plan")
                                        >
                                        (label)
                                    </label>
                                }
                            </div>
                        </div>
                        <div
                            class="sample-body grid p-4 font-mono text-[0.8125rem] leading-normal min-[22rem]:text-sm sm:p-6 sm:text-[0.9375rem] md:px-8 md:py-7 md:text-base md:leading-relaxed"
                        >
                            <div class="sample-step" id="plan-example">
                                <p class="text-muted-foreground">
                                    "$ telmoni chat --agent claude-acp"
                                </p>
                                <p>
                                    "> Plan a CSV export. Keep the usual output unchanged."
                                </p>
                                <p class="sample-brief">
                                    <span class="block text-sample-accent">"Claude Code"</span>
                                    "Add a --csv flag. Write id, name and email in that order."
                                </p>
                                <p>"> Call the first column account_id."</p>
                            </div>
                            <div class="sample-step" id="build-example">
                                <p>"> /codex Implement the agreed plan."</p>
                                <p class="text-muted-foreground">"yes or no? yes"</p>
                                <p class="sample-brief">
                                    <span class="block text-sample-accent">"Codex"</span>
                                    "Added --csv with the header account_id,name,email. The default output is unchanged."
                                </p>
                                <p>"> /changes"</p>
                            </div>
                            <div class="sample-step" id="review-example">
                                <p>"> /antigravity Review the diff against the plan."</p>
                                <p class="text-muted-foreground">"yes or no? yes"</p>
                                <p class="sample-brief">
                                    <span class="block text-sample-accent">"Antigravity"</span>
                                    "The header matches. But a name like Rivera, Ana splits into two columns. Quote fields that contain commas."
                                </p>
                                <p>"> /codex Fix that and add a regression test."</p>
                            </div>
                        </div>
                    </fieldset>
                </div>
            </div>
            <figcaption
                class="mt-4 max-w-[58ch] px-gutter text-base tracking-[-0.015em] text-pretty text-muted-foreground sm:mx-auto sm:mt-6 sm:text-center sm:text-lg sm:leading-relaxed sm:text-balance md:px-6"
            >
                "You choose who works next. Preview the hand-off before a new agent joins the thread."
            </figcaption>
        </figure>
    })
}
