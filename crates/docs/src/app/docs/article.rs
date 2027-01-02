//! `/docs/{article}`: one page of the docs, by its slug among `pages`.

use topcoat::{
    Result,
    context::Cx,
    metadata::Metadata,
    router::{error::not_found, module_param, page},
    view::{BoxView, View, ViewExt, view},
};

use super::{DocPage, pages};
use crate::links;

module_param!(pub article);

/// The overview has its own route and no article slug.
fn article_page(cx: &Cx) -> Option<&'static DocPage> {
    let slug = article(cx);
    pages(cx).find(|p| !p.slug.is_empty() && p.slug == slug)
}

fn title() -> Metadata {
    Metadata::from_fn(async |cx| {
        Ok(match article_page(cx) {
            Some(doc) => Metadata::new()
                .title(format!("{} · Docs · Telmoni", doc.title))
                .description(doc.summary),
            None => Metadata::new(),
        })
    })
}

#[page(with(title()))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    let doc = article_page(cx).ok_or_else(not_found)?;
    Ok((doc.render)(cx))
}

pub(super) fn quickstart(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "Start with one coding agent and a folder you want to work in. Telmoni runs on your computer. You need no Telmoni account or server. Each agent handles its own sign-in and usage limits."
        </p>
        <h2>"Install from source"</h2>
        <p>
            "You need Rust 1.100 or later, a C compiler and a linker. From the root of a checkout of the "
            <a href=(links::REPO_URL)>"Telmoni repository"</a>
            ", run these commands to install the terminal program and check that it starts."
        </p>
        <pre><code>"cargo install --path . --locked\ntelmoni --help"</code></pre>
        <h2>"Choose an agent"</h2>
        <p>
            "Telmoni talks to coding agents through the Agent Client Protocol (ACP). If you already have an agent, scan for it. The scan works offline and starts no agents."
        </p>
        <pre><code>"telmoni agent scan"</code></pre>
        <p>
            "If the scan finds Codex, for example, run "
            <code>"telmoni agent add codex-acp"</code>
            ". For another agent, use the ID the scan printed."
        </p>
        <p>
            "If you need an agent, browse the ACP Registry and install one available for your computer. Installing it also adds it to your list."
        </p>
        <pre>
            <code>"telmoni agent registry\ntelmoni agent install codex-acp"</code>
        </pre>
        <p>
            "Review the version, source, license and launch settings. Type "
            <code>"yes"</code>
            " to download that agent. Run "
            <code>"telmoni agent list"</code>
            " to start the agents you added and see their models, modes and sign-in guidance. If prompted, sign in through the agent's own program. "
            <a href=(links::doc(cx, "add-agents"))>"Add agents"</a>
            " covers custom commands and protocol versions."
        </p>
        <h2>"Start a thread"</h2>
        <p>
            "In your terminal, change to the folder you want the agent to work in. Use a Git working tree if you want to inspect and undo file changes."
        </p>
        <pre><code>"telmoni chat"</code></pre>
        <p>
            "This opens a line-by-line chat. On a Unix terminal, try "
            <code>"telmoni chat --screen"</code>
            " for an "
            <a href=(links::doc(cx, "screen"))>"interactive screen"</a>
            " where you can watch replies arrive, inspect commands and compare answers."
        </p>
        <p>
            "The first agent you added gets your message. To choose a different one, start with "
            <code>"telmoni chat --agent codex-acp"</code>
            ", substituting its ID. Try asking a question about your code."
        </p>
        <pre>
            <code>"How do I run the tests here? Explain without running them."</code>
        </pre>
        <p>
            "When an agent "
            <a href=(links::doc(cx, "permissions"))>"asks permission"</a>
            ", read the proposed command or change and follow the prompt. Some actions require you to type yes in full. On Unix, Ctrl-C stops a turn. Type "
            <code>"/help"</code>
            " for commands or "
            <code>"/quit"</code>
            " to end the thread."
        </p>
        <p>
            "Next, "
            <a href=(links::doc(cx, "hand-offs"))>"hand work to another agent"</a>
            " or learn how to "
            <a href=(links::doc(cx, "changes"))>"inspect changes and undo a turn"</a>
            "."
        </p>
    }
    .boxed()
}

pub(super) fn add_agents(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "Telmoni runs no model itself. It starts coding agents that speak the Agent Client Protocol (ACP), and each agent uses its own sign-in and usage limits. Add an agent once and every thread can use it."
        </p>
        <h2>"Install from the ACP Registry"</h2>
        <pre>
            <code>"telmoni agent registry\ntelmoni agent install claude-acp"</code>
        </pre>
        <p>
            "The first command lists the registry's agents for your computer and how each one installs: as a binary, with npm or with uv. The second installs one by its ID and adds it to your list. Telmoni reads the current registry for each new install, so a new entry works without updating Telmoni."
        </p>
        <p>
            "Before it downloads the agent, Telmoni shows the version, source, license and launch settings. Type "
            <code>"yes"</code>
            " to go ahead. A blank answer cancels. Telmoni checks a binary's SHA-256 before unpacking it. For a package, it installs the listed version with npm, with install scripts disabled, or with uv, from wheels only."
        </p>
        <p>
            "The listing also names the agents Telmoni does not install on your computer and why, such as no build for your platform or no checksum to check one by. Install one of those yourself, then add it as described next."
        </p>
        <h2>"Use an agent you already have"</h2>
        <pre><code>"telmoni agent scan\ntelmoni agent add codex-acp"</code></pre>
        <p>
            "The scan works offline and starts no agents. It checks Telmoni's own installs, the programs on your PATH and ACP editors that keep agents in their application data folder. Add an agent by the ID the scan printed. Run "
            <code>"telmoni agent registry"</code>
            " to refresh the list of commands the scan recognizes. Installing a new agent also refreshes it."
        </p>
        <p>
            "A matching name alone cannot confirm that a program speaks ACP. "
            <code>"telmoni agent list"</code>
            " starts the agents you added and asks them."
        </p>
        <h2>"Add any other ACP agent"</h2>
        <p>
            "Choose an ID of 1 to 250 lowercase ASCII letters, digits or hyphens, starting with a letter or digit. Give the program's absolute path and, after "
            <code>"--"</code>
            ", the arguments that start it speaking ACP."
        </p>
        <pre>
            <code>
                "telmoni agent add my-agent --command /usr/local/bin/my-agent -- acp"
            </code>
        </pre>
        <p>
            "Where one ID could start several programs, a custom command comes first, then Telmoni's registry install, then your PATH, then an ACP editor."
        </p>
        <h2>"Check sign-in, models and modes"</h2>
        <pre><code>"telmoni agent list"</code></pre>
        <p>
            "The list starts each agent you added and shows its version, whether it is signed in, its models and modes, and what it supports over ACP. The check opens no session and sends no prompt. Some agents offer models and modes only once a thread starts. The list says so, and "
            <code>"/model"</code>
            " and "
            <code>"/mode"</code>
            " show the choices in the thread."
        </p>
        <p>
            "Sign in with each agent's own program. For an agent that is signed out, the list shows the ways to sign in that the agent describes. Telmoni never runs that text."
        </p>
        <p>
            <code>"telmoni agent list --json"</code>
            " prints the same for programs to read. It leaves out an agent's error messages, because they can identify your account."
        </p>
        <h2>"Choose a protocol version"</h2>
        <p>
            "Telmoni offers ACP v1 by default. To offer the ACP v2 preview as well, set "
            <code>"TELMONI_ACP_V2=1"</code>
            ". This applies to agents set to auto and allows v1 on the same connection. Agents on v1 and v2 can share a thread. To hold one agent to one version, whatever the others use:"
        </p>
        <pre>
            <code>
                "telmoni agent protocol codex-acp v2\ntelmoni agent protocol codex-acp auto"
            </code>
        </pre>
        <p>
            "With "
            <code>"v1"</code>
            " or "
            <code>"v2"</code>
            ", Telmoni offers that agent nothing else. This overrides the environment setting. If the agent cannot agree on that version, Telmoni explains why it cannot open a session. "
            <code>"auto"</code>
            " lets the two agree on a version again."
        </p>
        <h2>"Remove an agent"</h2>
        <p>
            <code>"telmoni agent remove ID"</code>
            " takes the agent off your list and clears its custom command, protocol preference and review mode. Its files stay in place. You can add it again offline."
        </p>
        <p>
            "Next, "
            <a href=(links::doc(cx, "quickstart"))>"start a thread"</a>
            " or set a review mode for an agent you want as a "
            <a href=(links::doc(cx, "reviewers"))>"reviewer"</a>
            "."
        </p>
    }
    .boxed()
}

pub(super) fn permissions(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "Type a message and press Enter. It goes to the agent that is working, in the folder where you started the thread. Each agent's provider handles sandboxing and what the agent may run. Telmoni shows what the agent reports and puts its permission questions to you."
        </p>
        <h2>"What a turn shows"</h2>
        <p>
            "In line-by-line chat you see the agent's replies, the commands it reports with the first 40 lines of output, and reported file changes. Files an agent only reads are not shown, and neither are its thinking and plans."
        </p>
        <p>
            "A message you type during a turn waits until the turn ends. To avoid sending truncated text, line-by-line chat rejects typed lines of 4,095 bytes or more on Linux and 1,023 or more on macOS, before the newline. Put long text in a file and ask the agent to read it."
        </p>
        <p>
            "In line-by-line chat, bold text marks Telmoni's questions, notes and tool headings. A nonempty "
            <code>"NO_COLOR"</code>
            " turns bold off. On the "
            <a href=(links::doc(cx, "screen"))>"interactive screen"</a>
            ", a bar beside the agent's words and tool calls identifies them even when the agent uses bold text."
        </p>
        <h2>"Answer a permission question"</h2>
        <p>
            "When an agent asks permission, you see everything it told Telmoni it would do: the whole command, or each file and the change to it, whether that replaces a file you have, and the tool it would use. Type the number of your answer for an ordinary request. When there is a single option to allow or refuse once, you can choose it with "
            <code>"yes"</code>
            " or "
            <code>"no"</code>
            "."
        </p>
        <p>
            "If the agent changes what it is asking for before you answer, you are asked again. If it stops waiting, your answer is sent to no one. Line-by-line chat holds other output until you answer. On the interactive screen, Tab switches between pending questions. Read the selected question to the end with Page Down before answering."
        </p>
        <h2>"Commands that can destroy work"</h2>
        <p>
            "Some commands can destroy work: "
            <code>"rm"</code>
            ", "
            <code>"git reset --hard"</code>
            ", a database's "
            <code>"DROP"</code>
            ", "
            <code>"terraform destroy"</code>
            " and others like them, also inside another command. The question for one of those says so, and names the agent and the folder. Only "
            <code>"yes"</code>
            " typed in full allows it. If there are several ways to approve, add the number shown for your choice, as in "
            <code>"yes 2"</code>
            ". Telmoni hides lasting approval when the agent offers a one-time option. Check the warning carefully. If lasting approval is the only option, yes allows future uses too. Deleting a file with an agent's own tool counts too."
        </p>
        <p>
            "Agents decide when to ask. Telmoni flags destructive commands it recognizes that ran without your approval, even after a refusal or an approval for a different command. Look below the command or at the end of the turn. A second run or a change of folder or deletion target needs its own approval."
        </p>
        <h2>"Stop a turn"</h2>
        <p>
            "Type "
            <code>"/stop"</code>
            " to stop the turn. On Unix, Ctrl-C stops the turn and a second Ctrl-C ends the thread. "
            <code>"/quit"</code>
            " ends it too, and asks first while a turn is going. On Unix, Telmoni also stops the agents and their process groups when the thread ends, even if the thread was killed. Programs that detached themselves from their agent are found only on Linux."
        </p>
        <h2>"Work left running"</h2>
        <p>
            "An agent can leave a command running when its turn ends. Telmoni lists what an agent reports, and on Linux looks for such commands itself. A command that finishes later is shown then, marked as done in the background. A permission an agent asks for between turns is refused."
        </p>
        <p>
            "Work left running can still change files. So a message to another agent, a review and "
            <code>"/undo"</code>
            " wait for it. Between turns, "
            <code>"/stop"</code>
            " stops that work and restarts the agent. "
            <code>"/keep"</code>
            " lets work continue alongside later messages. A reviewer still has to finish its own earlier work."
        </p>
        <h2>"One agent at a time in a folder"</h2>
        <p>
            "Telmoni queues turns from different threads that would write in the same folder or in folders above or below it. Your message waits, and you see which thread it waits for. On Unix, Ctrl-C stops waiting. Whoever asked first goes first. "
            <a href=(links::doc(cx, "reviewers"))>"Reviewers"</a>
            " in a confirmed review mode can share the folder. Telmoni warns if it cannot lock the folder. It cannot prevent work that an agent starts between turns while another thread holds the folder, or edits outside Telmoni."
        </p>
        <h2>"Models, modes and usage"</h2>
        <p>
            <code>"/model"</code>
            " lists every agent's models, and "
            <code>"/model 3"</code>
            " picks the working agent's third numbered model. "
            <code>"/mode"</code>
            " lists the working agent's modes, and "
            <code>"/mode 2"</code>
            " picks the second. "
            <code>"/mode next"</code>
            " moves to the next mode. "
            <code>"/usage"</code>
            " shows reported token use since the thread started or reopened, remaining context and any reported usage limits and reset times. The "
            <a href=(links::doc(cx, "reference"))>"command reference"</a>
            " lists the rest."
        </p>
    }
    .boxed()
}

pub(super) fn screen(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "Use the interactive screen to read a reply as it arrives, check what an agent ran or compare two answers without losing your draft. Start a new thread in your project folder with "
            <code>"telmoni chat --screen"</code>
            ". To return to a "
            <a href=(links::doc(cx, "threads"))>"saved thread"</a>
            ", run "
            <code>"telmoni resume ID --screen"</code>
            " in its original folder."
        </p>
        <p>
            "Use a Unix terminal at least 32 columns wide and 8 rows tall. Pipes, redirected standard output and simple terminals use line-by-line chat. Both interfaces have the same "
            <a href=(links::doc(cx, "reference"))>"thread commands"</a>
            "."
        </p>
        <h2>"See who works next"</h2>
        <p>
            "At the top, "
            <code>"›"</code>
            " marks who gets your next message. "
            <code>"✎ can edit"</code>
            " marks who can change files. These can differ while one agent finishes a turn and another waits for a retry. The edit mark disappears while another thread holds the folder."
        </p>
        <p>
            "Press "
            <kbd>"Shift+Tab"</kbd>
            " to cycle through the next recipient's modes. Below the input, "
            <code>"Ask → Plan"</code>
            " means the change is pending. Check that the agent confirms it. Only the provider can enforce a "
            <a href=(links::doc(cx, "reviewers"))>"read-only review mode"</a>
            "."
        </p>
        <p>
            "Scroll with Up, Down, Page Up or Page Down. The screen keeps your place as output arrives. Scroll to the end to follow it again. When "
            <code>"Answer ›"</code>
            " appears, your draft waits while you "
            <a href=(links::doc(cx, "permissions"))>"answer the question"</a>
            "."
        </p>
        <h2>"Compare two replies"</h2>
        <ol>
            <li>
                "Press "
                <kbd>"Ctrl-G"</kbd>
                " to open the newest reply with a "
                <code>"/thread"</code>
                " number. You can read the full text even if a reopened thread shows only an extract."
            </li>
            <li>
                "Use Tab to filter by author and Left or Right to find a reply. Press Space to mark it as A. Find another reply and press Space again to compare them."
            </li>
            <li>
                "Use Left or Right to move the * between A and B. Scroll each answer independently. Space removes the selected answer and keeps the other marked."
            </li>
            <li>
                "Press Ctrl-G to return to your draft and clear the selection. If a question interrupts you, answer it, then press Ctrl-G to resume the comparison."
            </li>
        </ol>
        <h2>"Inspect a command, diff or hand-off"</h2>
        <p>
            "Press "
            <kbd>"Ctrl-O"</kbd>
            " to select the last item in view. Move between items with Left and Right. Space opens or closes a folded row. In an open tool call, Tab moves between the command and each file diff. Press Ctrl-O again to return to chat."
        </p>
        <p>
            "Open a "
            <a href=(links::doc(cx, "hand-offs"))>"hand-off"</a>
            " to check the recipient, delivery status and exactly what you sent, including edits. You can inspect recorded hand-offs after reopening the thread. Tool output is available only in the live chat."
        </p>
        <h2>"Copy what you selected"</h2>
        <p>
            "Press "
            <kbd>"Ctrl-Y"</kbd>
            " in the details view to copy a message, command or diff. For a whole answer split by tool calls, use Ctrl-Y in the reply reader. A copied diff includes the path and change signs and may need editing before you can apply it as a patch."
        </p>
        <p>
            <code>"Copy requested"</code>
            " means Telmoni sent an OSC 52 clipboard request. Some terminals and multiplexers ignore it. Telmoni never reads the clipboard and sends nothing if the selection exceeds 64 KiB."
        </p>
    }
    .boxed()
}

pub(super) fn hand_offs(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "A thread keeps the conversation together as you switch agents. Each message goes to the agent that is working until you name another. You can come back to an earlier agent without pasting in what the others said."
        </p>
        <h2>"Plan a CSV export"</h2>
        <p>
            "For this example, "
            <a href=(links::doc(cx, "add-agents"))>"add and sign in to the agents"</a>
            " with IDs "
            <code>"claude-acp"</code>
            ", "
            <code>"codex-acp"</code>
            " and "
            <code>"antigravity-acp"</code>
            ". Open a terminal in the folder of a command-line program."
        </p>
        <pre><code>"telmoni chat --agent claude-acp"</code></pre>
        <p>
            "Ask Claude Code to plan the change. Wait for the reply, then refine the plan."
        </p>
        <pre>
            <code>
                "Plan a CSV export. Keep the usual output unchanged.\nUse account_id, name and email in that order."
            </code>
        </pre>
        <h2>"Name who works next"</h2>
        <p>
            "Begin a message with "
            <code>"@"</code>
            " and an agent to hand it the thread. The first line below previews what Codex would receive. The second hands over the task."
        </p>
        <pre><code>"/brief codex\n@codex Implement the agreed plan."</code></pre>
        <p>
            "Later messages stay with Codex until you name another agent. Name an agent by its ID without the "
            <code>"-acp"</code>
            " suffix, by a known alias such as "
            <code>"@agy"</code>
            " where "
            <code>"agy"</code>
            " starts Antigravity, or by one of its models, as in "
            <code>"@codex/MODEL"</code>
            ". "
            <code>"/codex Implement the agreed plan."</code>
            " does the same as the second line above. One message goes to one agent."
        </p>
        <p>
            "An "
            <code>"@"</code>
            " can name a file too, so Telmoni says which agent or file each one names before it sends anything. If your message begins with one that names neither, Telmoni asks before sending it interactively and rejects it in piped input."
        </p>
        <h2>"Check what the next agent receives"</h2>
        <p>
            "When an ordinary message moves the thread to an agent that needs context, Telmoni shows what that agent would be sent to catch up, and nothing is sent until you type "
            <code>"yes"</code>
            ". Type "
            <code>"no"</code>
            " to decline, or "
            <code>"edit"</code>
            " to change the catch-up. Save the file Telmoni names and answer yes to preview the changes, then confirm to send them. Editing does not change the thread copy the agent can read. Use "
            <a href=(links::doc(cx, "notes"))>"/exclude"</a>
            " to omit a message from both."
        </p>
        <p>
            "At the question you can also use "
            <code>"/exclude"</code>
            ", "
            <code>"/include"</code>
            ", "
            <code>"/note"</code>
            ", "
            <code>"/pin"</code>
            " or "
            <code>"/unpin"</code>
            " and check the updated preview. Returning agents get what they missed in a catch-up that can include the following."
        </p>
        <ul>
            <li>
                "What the thread "
                <a href=(links::doc(cx, "notes"))>"keeps as notes"</a>
                " and, for a new agent, the original task when available."
            </li>
            <li>
                "What was said since that agent's last turn. A long gap can leave messages out. A shortened answer keeps its beginning and end, up to 16 lines selected by English keywords and parts of any lists or blocks they introduce."
            </li>
            <li>
                "What changed in the files, including edits you made by hand, and which turns you undid."
            </li>
            <li>
                "Where to read a copy of the thread filtered for that agent, if available."
            </li>
        </ul>
        <p>
            "Other agents' answers are quoted, so none can pass for your words. Where an agent says how much context it has left, you see that beside the question. An ordinary follow-up in the same trusted session needs no confirmation of the catch-up. Here, what it missed, such as a file you edited, goes with your message."
        </p>
        <p>
            "Agents can send code and messages to their providers. The list of file changes omits files Telmoni "
            <a href=(links::doc(cx, "changes"))>"keeps out of snapshots"</a>
            ", though messages and notes can still name them. Check for sensitive information before sending."
        </p>
        <h2>"Review and return"</h2>
        <p>
            "After Codex finishes, inspect the changes and ask Antigravity for a review."
        </p>
        <pre>
            <code>"/changes\n@antigravity Review the diff against the plan."</code>
        </pre>
        <p>
            "The equivalent slash command is "
            <code>"/antigravity Review the diff against the plan."</code>
            " If offered a review mode, you can accept it or continue with normal permissions. To require the mode its provider enforces as read-only, make the agent a "
            <a href=(links::doc(cx, "reviewers"))>"reviewer"</a>
            ". When the review arrives, send the work back to Codex. It receives the findings without you quoting them."
        </p>
        <pre>
            <code>"@codex Address the review findings and add a regression test."</code>
        </pre>
        <p>"Then come back to the agent that made the plan."</p>
        <pre><code>"@claude Which findings still need work?"</code></pre>
        <p>
            "Claude Code has not worked since the plan. Telmoni shows what it would be sent to catch up: what Codex and Antigravity said since, what changed in the files and what the thread keeps as notes. Type "
            <code>"yes"</code>
            ", and Claude Code answers from that. You paste nothing in."
        </p>
        <h2>"An agent's own commands"</h2>
        <p>
            "A slash command that belongs to the working agent goes to that agent. To send one to another agent, or one that shares its name with a Telmoni command, address the agent first: "
            <code>"/claude /help topic"</code>
            " sends "
            <code>"/help topic"</code>
            " to Claude Code. An agent's own command goes alone. What that agent missed goes with your next message, and you see it first."
        </p>
        <h2>"When an agent reaches its limit"</h2>
        <p>
            "If an agent reaches a usage limit in an interactive thread, Telmoni offers to hand the message to another available agent. For a review, only agents with a configured review mode qualify. Nothing moves until you pick one."
        </p>
        <h2>"Check a hand-off"</h2>
        <p>
            "Use "
            <code>"/handoff"</code>
            " to see the last hand-off and whether it was received. If a hand-off was interrupted and delivery is uncertain, "
            <code>"/retry"</code>
            " shows the message again. Telmoni rebuilds the catch-up without your earlier manual edits. Check the files if the agent might already have started, then review the new preview before saying yes. If you excluded the message itself from the recipient, Telmoni holds it back on a retry or transfer until you use "
            <code>"/include"</code>
            "."
        </p>
        <p>
            "An agent can lose its session, for example when a program it runs on crashes. Telmoni then opens another session with it, on the model and mode it starts with, and says so. Send your message again: you see what the agent would be sent to catch up first."
        </p>
    }
    .boxed()
}

pub(super) fn notes(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "Use notes to keep decisions and unfinished work for the next agent. Pin a message to preserve its wording, or exclude it to keep it out of an agent's hand-off."
        </p>
        <h2>"Find a message by its number"</h2>
        <p>
            "Every message in a thread has a number. "
            <code>"/thread"</code>
            " lists the last 20 messages, "
            <code>"/thread all"</code>
            " lists every one and "
            <code>"/thread 4"</code>
            " shows message 4 whole."
        </p>
        <h2>"Keep a decision"</h2>
        <pre>
            <code>"/note decision: The columns are account_id, name and email"</code>
        </pre>
        <p>
            "This keeps a decision for whoever works next. "
            <code>"objective"</code>
            ", "
            <code>"constraint"</code>
            ", "
            <code>"rejected"</code>
            ", "
            <code>"question"</code>
            " and "
            <code>"todo"</code>
            " work the same way. Add a reason in parentheses, as in "
            <code>
                "/note constraint: Use the standard library (reason: offline builds)"
            </code>
            ". Only you can set the objective. "
            <code>"/note"</code>
            " lists current notes and the ten most recent changes to their history. Use "
            <code>"/note all"</code>
            " for the full history."
        </p>
        <p>
            "Each note has a number. "
            <code>"/note 3: TEXT"</code>
            " corrects note 3 and "
            <code>"/note 3 drop"</code>
            " retires it. Telmoni can link the note to the latest exchange unless it was excluded. You can also name a source message at the end, as in "
            <code>"(#2)"</code>
            ". Agents are told what stands, which message it came from and what a correction replaced, so an old decision does not come back."
        </p>
        <h2>"Track work and questions"</h2>
        <pre>
            <code>
                "/note question: Which encoding does the importer expect?\n/note todo: Test the CSV export\n/note done: Read the schema\n/note"
            </code>
        </pre>
        <p>
            "Check the numbers in the list. If the question is note 2 and the task is note 3, use "
            <code>"/note 2 answered"</code>
            " and "
            <code>"/note 3 done"</code>
            " to close them. To link the work to message 5, use "
            <code>"/note 3 done (#5)"</code>
            ". If you undo those changes, the note and the next hand-off flag the work for another check."
        </p>
        <p>
            "A Markdown checklist works in a message too. "
            <code>"- [ ] Test the CSV export"</code>
            " opens a task. A checked box with the same wording reports it done."
        </p>
        <h2>"What agents propose"</h2>
        <p>
            "When an agent begins a line with "
            <code>"Decision:"</code>
            ", "
            <code>"Rejected:"</code>
            ", "
            <code>"Open question:"</code>
            ", "
            <code>"To do:"</code>
            " or "
            <code>"Done:"</code>
            ", Telmoni keeps up to 12 labelled items per message. For an agent note longer than 500 characters, the hand-off shows the beginning and end. The agent's copy of the thread keeps the full text. "
            <code>"/note 3 keep"</code>
            " accepts a proposal, and so does saying the same yourself. If an agent reports your task done or your question answered, it stays open until you confirm."
        </p>
        <h2>"Pin a message"</h2>
        <p>
            <code>"/pin 4"</code>
            " puts up to the first 16,000 characters of message 4 in the hand-off. The rest is in the agent's copy of the thread. "
            <code>"/pin TEXT"</code>
            " pins an instruction of your own. Each pin has a note number."
        </p>
        <p>
            <code>"/unpin #4"</code>
            " removes the pin on message 4. "
            <code>"/unpin 4"</code>
            " tries that first, then looks for a pinned instruction with note number 4. Use "
            <code>"/note 4 drop"</code>
            " to remove a pin by note number."
        </p>
        <h2>"Keep a message from an agent"</h2>
        <pre><code>"/exclude 4 @codex"</code></pre>
        <p>
            "This removes message 4 and its notes from Codex's catch-up and saved copy, even after you reopen the thread. Use "
            <code>"/exclude 3 5-7 @codex"</code>
            " for several messages. Without a name, the exclusion applies to every agent. It also blocks retrying an excluded message with that agent. "
            <code>"/include 4 @codex"</code>
            " lets Codex receive it again. If the exchange with another agent was never shared with Codex, you still approve it first."
        </p>
        <p>
            "Telmoni warns you if an agent already has the message in its session, since that cannot be taken back. That agent gets a new session the next time it starts. If the thread's record is damaged where an exclusion may have been, Telmoni says so and keeps everything before that from every agent until you include it."
        </p>
        <p>
            "An exclusion is not a lock. Agents run as you, and one that goes looking can read any file you can. See "
            <a href=(links::doc(cx, "local-data"))>"Local data and privacy"</a>
            "."
        </p>
    }
    .boxed()
}

pub(super) fn reviewers(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "A reviewer is an agent that Telmoni holds to one mode while it reviews: the mode its provider enforces as read-only. The provider handles sandboxing and decides what each mode allows. Telmoni selects the mode, checks that it is active and sends nothing without it."
        </p>
        <h2>"Set an agent's review mode"</h2>
        <p>
            "In a thread, "
            <code>"/mode"</code>
            " shows the working agent's mode IDs. A name such as Plan tells you nothing about write access, so check the provider's documentation for a mode that blocks writes by the agent, its commands and their child processes. If it has one, set that exact ID before you open the thread."
        </p>
        <pre><code>"telmoni agent review-mode antigravity-acp MODE"</code></pre>
        <h2>"Ask for a review"</h2>
        <pre>
            <code>"/reviewer @antigravity Review the change against the plan."</code>
        </pre>
        <p>
            "Telmoni sends nothing if the agent does not offer or confirm the configured mode. While an agent reviews, Telmoni declines its permission requests and asks it to stop if it leaves the mode. The requirement follows the reviewer across messages and reopened threads. If "
            <code>"/stop"</code>
            " restarts a reviewer during the mode check, address your message to the reviewer again so Telmoni can check the new session."
        </p>
        <p>
            "A review waits for work an agent left running, since that could still change files. With "
            <a href=(links::doc(cx, "changes"))>"snapshots"</a>
            " available, Telmoni warns about file changes during a review. Snapshots cannot tell who made them. Outside a Git working tree, Telmoni says as the review begins that changes go unnoticed."
        </p>
        <h2>"End the requirement"</h2>
        <p>
            <code>"/reviewer"</code>
            " alone shows who reviews. "
            <code>"/reviewer off @antigravity"</code>
            " ends the requirement and leaves the provider's mode as it is. Use "
            <code>"/mode"</code>
            " to change that. To remove the setting for future threads, run "
            <code>"telmoni agent review-mode antigravity-acp --clear"</code>
            "."
        </p>
        <h2>"Ordinary review requests"</h2>
        <p>
            "A message such as "
            <code>"@antigravity Review the diff"</code>
            " does not by itself require review mode. In an interactive thread, Telmoni offers the configured mode when you ask another agent this way. Use "
            <code>"/reviewer"</code>
            " whenever you require the provider's mode, including in scripts."
        </p>
        <h2>"What Telmoni cannot check"</h2>
        <p>
            "ACP lets Telmoni select a mode and see which one is active. It cannot verify that the provider enforces it. Blocking writes is the provider's part."
        </p>
    }
    .boxed()
}

pub(super) fn changes(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "A turn starts when you send an agent a message. Telmoni takes local file snapshots before and after the turn so you can inspect the difference and put files back."
        </p>
        <h2>"Read the diff"</h2>
        <p>
            "Type "
            <code>"/changes"</code>
            " to see what the agent reported changing during the last turn, what else changed during it and what changed afterwards. Use a path from the list to see one diff."
        </p>
        <pre><code>"/changes src/main.rs"</code></pre>
        <p>
            "On the "
            <a href=(links::doc(cx, "screen"))>"interactive screen"</a>
            ", press Ctrl-O to inspect the turn's diff and later edits separately."
        </p>
        <h2>"Undo a turn"</h2>
        <ul>
            <li>
                <code>"/undo"</code>
                " offers to restore files the agent reported changing. Review the list before confirming. Run it again to go back one more turn."
            </li>
            <li>
                <code>"/undo all"</code>
                " also offers to restore changes the agent did not report. A command, another thread or your own editor may have made them. During a reviewer turn, even this command leaves unreported changes alone."
            </li>
            <li>
                <code>"/redo"</code>
                " reverses the last undo unless a later turn changed files."
            </li>
        </ul>
        <p>
            "Telmoni leaves later edits alone and reports conflicts. It also skips files with hard links, older files moved into the folder during the turn and anything in a nested Git repository. Your Git index, branches and commits stay intact. Undo only restores files. It cannot reverse a command's effects on a database or a remote service."
        </p>
        <p>
            "An undo waits for "
            <a href=(links::doc(cx, "permissions"))>"work an agent left running"</a>
            ". If one is cut short, reopen the thread: Telmoni tidies up and says which files went back. Agents that join later are told what changed, including edits you made by hand, and which turns you undid."
        </p>
        <h2>"What gets saved"</h2>
        <p>
            "Snapshots require a Git working tree, Git at "
            <code>"/usr/bin/git"</code>
            " and at most 256 MiB of files. They cover tracked files and new files Git does not ignore. Ignored files, "
            <code>".env*"</code>
            ", "
            <code>"credentials.json"</code>
            " and "
            <code>".credentials.json"</code>
            " stay out of snapshots. Telmoni cannot show or restore those files."
        </p>
        <p>
            "Snapshots are kept with the thread on your computer, and Telmoni fetches nothing from your remote. To reopen a thread later or delete its snapshots, see "
            <a href=(links::doc(cx, "threads"))>"Saved threads"</a>
            "."
        </p>
    }
    .boxed()
}

pub(super) fn threads(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "Telmoni saves each thread on your computer as it goes. Reopen one from the folder where it started, search every thread for something that was said, or delete one."
        </p>
        <h2>"Reopen a thread"</h2>
        <p>
            "Type "
            <code>"/quit"</code>
            " to leave a thread. Run "
            <code>"telmoni resume"</code>
            " from the same folder to list its saved threads, newest first. Replace ID with the one you want."
        </p>
        <pre><code>"telmoni resume ID"</code></pre>
        <p>
            "Use "
            <code>"telmoni resume ID --screen"</code>
            " to open the "
            <a href=(links::doc(cx, "screen"))>"interactive screen"</a>
            " and browse complete replies with Ctrl-G."
        </p>
        <p>
            "Your recent messages appear and undo is still available. An agent that can reopen its own session goes on in it and is sent only what it missed. Another starts a fresh session with the model and mode it starts with, so your next message shows what it would be sent to catch up. Add "
            <code>"--agent"</code>
            " with an agent's ID to choose who works. Without it, the last agent that worked in the thread does."
        </p>
        <p>
            "A turn that was running when you ended the thread or closed its terminal is kept as far as it went. If a listed thread uses a newer record format, you need a compatible version to reopen or forget it. Use a version that supports any exclusions and reviewer requirements you set in the thread."
        </p>
        <h2>"Search every thread"</h2>
        <pre><code>"telmoni search column order"</code></pre>
        <p>
            "This lists the messages that hold all of those words, in every folder, by thread, the newest thread first. It shows up to five messages from each thread and says how many more there are. Reopen a thread from its folder, then type "
            <code>"/thread"</code>
            " with a message's number to read it whole."
        </p>
        <h2>"Delete a thread"</h2>
        <pre><code>"telmoni forget ID"</code></pre>
        <p>
            "This deletes the thread's local record and snapshots. Each agent manages its own session history separately. Telmoni keeps a thread that may hold the only copy of what was in one of your files, for example after an undo that did not put every file back. It then explains why, and how to delete the thread all the same."
        </p>
        <h2>"Where threads are kept"</h2>
        <p>
            "Telmoni stores thread records and snapshots under "
            <code>"~/.config/telmoni/chats/"</code>
            " by default on Unix. Check the storage location and permissions for your system. "
            <a href=(links::doc(cx, "local-data"))>"Local data and privacy"</a>
            " lists everything Telmoni keeps."
        </p>
    }
    .boxed()
}

pub(super) fn reference(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "This page lists every command of the "
            <code>"telmoni"</code>
            " program and every command you can type in a thread. For the list your version has, run "
            <code>"telmoni --help"</code>
            " or type "
            <code>"/help"</code>
            " in a thread."
        </p>
        <h2>"Threads"</h2>
        <p>
            "Add "
            <code>"--screen"</code>
            " to "
            <code>"telmoni chat"</code>
            " or "
            <code>"telmoni resume ID"</code>
            " for the "
            <a href=(links::doc(cx, "screen"))>"interactive screen"</a>
            ". Use Ctrl-G to compare replies, Ctrl-O to inspect details, Ctrl-Y to request a copy and Shift+Tab to change modes."
        </p>
        <table>
            <thead>
                <tr>
                    <th>"Command"</th>
                    <th>"What it does"</th>
                </tr>
            </thead>
            <tbody>
                <tr>
                    <td><code>"telmoni chat"</code></td>
                    <td>
                        "Start a thread in this folder with the first agent you added. "
                        <code>"--agent ID"</code>
                        " starts with another."
                    </td>
                </tr>
                <tr>
                    <td><code>"telmoni resume"</code></td>
                    <td>"List the threads saved in this folder, newest first."</td>
                </tr>
                <tr>
                    <td><code>"telmoni resume ID"</code></td>
                    <td>
                        "Reopen one. "
                        <code>"--agent ID"</code>
                        " chooses who works."
                    </td>
                </tr>
                <tr>
                    <td><code>"telmoni search WORDS"</code></td>
                    <td>
                        "List up to five messages containing all those words per thread."
                    </td>
                </tr>
                <tr>
                    <td><code>"telmoni forget ID"</code></td>
                    <td>"Delete a thread's record and its snapshots of your files."</td>
                </tr>
            </tbody>
        </table>
        <h2>"Agents"</h2>
        <table>
            <thead>
                <tr>
                    <th>"Command"</th>
                    <th>"What it does"</th>
                </tr>
            </thead>
            <tbody>
                <tr>
                    <td><code>"telmoni agent registry"</code></td>
                    <td>
                        "List the ACP Registry's agents and refresh which commands a scan recognizes."
                    </td>
                </tr>
                <tr>
                    <td><code>"telmoni agent install ID"</code></td>
                    <td>
                        "Install an agent from the registry and add it to your list."
                    </td>
                </tr>
                <tr>
                    <td><code>"telmoni agent scan"</code></td>
                    <td>
                        "Find agents on your PATH, in ACP editors and among Telmoni's installs, offline."
                    </td>
                </tr>
                <tr>
                    <td><code>"telmoni agent add ID"</code></td>
                    <td>
                        "Add an agent a scan found. With "
                        <code>"--command PATH -- ARGS"</code>
                        ", add any ACP program under a name of your own."
                    </td>
                </tr>
                <tr>
                    <td><code>"telmoni agent list"</code></td>
                    <td>
                        "Start the agents you added and show their sign-in, models, modes and capabilities. "
                        <code>"--json"</code>
                        " prints them for programs."
                    </td>
                </tr>
                <tr>
                    <td><code>"telmoni agent protocol ID VERSION"</code></td>
                    <td>
                        "Hold an agent to ACP "
                        <code>"v1"</code>
                        " or "
                        <code>"v2"</code>
                        ", or let it agree on one with "
                        <code>"auto"</code>
                        "."
                    </td>
                </tr>
                <tr>
                    <td><code>"telmoni agent review-mode ID MODE"</code></td>
                    <td>
                        "Set the provider mode a reviewer must be in. "
                        <code>"--clear"</code>
                        " in place of the mode removes it."
                    </td>
                </tr>
                <tr>
                    <td><code>"telmoni agent remove ID"</code></td>
                    <td>"Take an agent off your list. Its files stay."</td>
                </tr>
            </tbody>
        </table>
        <h2>"In a thread"</h2>
        <table>
            <thead>
                <tr>
                    <th>"Command"</th>
                    <th>"What it does"</th>
                </tr>
            </thead>
            <tbody>
                <tr>
                    <td>
                        <code>"@NAME MESSAGE"</code>
                        ", "
                        <code>"/NAME MESSAGE"</code>
                    </td>
                    <td>
                        "Send a message to that agent or model, which works from then on."
                    </td>
                </tr>
                <tr>
                    <td><code>"/brief NAME"</code></td>
                    <td>"Preview what that agent would receive to catch up."</td>
                </tr>
                <tr>
                    <td>
                        <code>"/handoff"</code>
                        ", "
                        <code>"/retry"</code>
                    </td>
                    <td>
                        "Show the last hand-off and whether it arrived, or offer one that was interrupted again."
                    </td>
                </tr>
                <tr>
                    <td>
                        <code>"/model"</code>
                        ", "
                        <code>"/model NUMBER"</code>
                    </td>
                    <td>"List every agent's models, or pick one."</td>
                </tr>
                <tr>
                    <td>
                        <code>"/mode"</code>
                        ", "
                        <code>"/mode NUMBER"</code>
                        ", "
                        <code>"/mode next"</code>
                    </td>
                    <td>
                        "List the working agent's modes, pick one or cycle to the next."
                    </td>
                </tr>
                <tr>
                    <td>
                        <code>"/thread"</code>
                        ", "
                        <code>"/thread all"</code>
                        ", "
                        <code>"/thread NUMBER"</code>
                    </td>
                    <td>
                        "List the last messages by number, list every one, or show one whole."
                    </td>
                </tr>
                <tr>
                    <td>
                        <code>"/note"</code>
                        ", "
                        <code>"/note all"</code>
                        ", "
                        <code>"/note decision: TEXT"</code>
                    </td>
                    <td>
                        "List current notes and recent history, include all history or keep a decision. Other labels include "
                        <code>"objective"</code>
                        ", "
                        <code>"constraint"</code>
                        ", "
                        <code>"rejected"</code>
                        ", "
                        <code>"question"</code>
                        ", "
                        <code>"todo"</code>
                        " and "
                        <code>"done"</code>
                        "."
                    </td>
                </tr>
                <tr>
                    <td>
                        <code>"/note NUMBER: TEXT"</code>
                        ", "
                        <code>"/note NUMBER done"</code>
                        ", "
                        <code>"/note NUMBER answered"</code>
                    </td>
                    <td>
                        "Correct a note, complete a task or objective, or close a question. Append "
                        <code>"(#5)"</code>
                        " to link message 5. Use "
                        <code>"drop"</code>
                        " to retire a note or "
                        <code>"keep"</code>
                        " to accept a proposal."
                    </td>
                </tr>
                <tr>
                    <td>
                        <code>"/pin NUMBER"</code>
                        ", "
                        <code>"/pin TEXT"</code>
                        ", "
                        <code>"/unpin NUMBER"</code>
                    </td>
                    <td>
                        "Pin a message or instruction, or remove a pin. Use /unpin #4 to specify message 4."
                    </td>
                </tr>
                <tr>
                    <td>
                        <code>"/exclude NUMBER @NAME"</code>
                        ", "
                        <code>"/include NUMBER @NAME"</code>
                    </td>
                    <td>
                        "Keep a message from that agent, or let it have the message again. Without a name, every agent."
                    </td>
                </tr>
                <tr>
                    <td>
                        <code>"/reviewer"</code>
                        ", "
                        <code>"/reviewer @NAME MESSAGE"</code>
                        ", "
                        <code>"/reviewer off @NAME"</code>
                    </td>
                    <td>
                        "List reviewers, require the configured review mode for a review or end that requirement."
                    </td>
                </tr>
                <tr>
                    <td>
                        <code>"/changes"</code>
                        ", "
                        <code>"/changes FILE"</code>
                    </td>
                    <td>"Show what the last turn changed, or how one file changed."</td>
                </tr>
                <tr>
                    <td>
                        <code>"/undo"</code>
                        ", "
                        <code>"/undo all"</code>
                        ", "
                        <code>"/redo"</code>
                    </td>
                    <td>
                        "Restore reported edits, include unreported changes outside reviews, or reverse the last undo. Each asks first."
                    </td>
                </tr>
                <tr>
                    <td>
                        <code>"/stop"</code>
                        ", "
                        <code>"/keep"</code>
                    </td>
                    <td>
                        "Stop the turn. Between turns, end what goes on in the background, or let it go on beside your next message."
                    </td>
                </tr>
                <tr>
                    <td><code>"/usage"</code></td>
                    <td>
                        "Show what each agent said it used, and how much context it has left."
                    </td>
                </tr>
                <tr>
                    <td><code>"/help"</code></td>
                    <td>"Show the thread's commands and the terminal's keys."</td>
                </tr>
                <tr>
                    <td>
                        <code>"/quit"</code>
                        ", "
                        <code>"/exit"</code>
                    </td>
                    <td>"End the thread. Asks first while a turn is going."</td>
                </tr>
                <tr>
                    <td><kbd>"Ctrl-C"</kbd></td>
                    <td>"On Unix, stop the turn. Press it again to end the thread."</td>
                </tr>
                <tr>
                    <td><kbd>"Ctrl-\\"</kbd></td>
                    <td>
                        "On Unix, end the thread even during a turn. Press again if it does not end."
                    </td>
                </tr>
                <tr>
                    <td><kbd>"Ctrl-D"</kbd></td>
                    <td>
                        "Close input on an empty line. A turn that is going can finish."
                    </td>
                </tr>
            </tbody>
        </table>
        <p>
            "If you add text to a command that takes none, Telmoni shows how to use it and sends nothing. The guides on "
            <a href=(links::doc(cx, "hand-offs"))>"hand-offs"</a>
            ", "
            <a href=(links::doc(cx, "notes"))>"notes"</a>
            ", "
            <a href=(links::doc(cx, "reviewers"))>"reviewers"</a>
            " and "
            <a href=(links::doc(cx, "changes"))>"changes"</a>
            " show these commands at work."
        </p>
        <h2>"In scripts"</h2>
        <p>
            "Results go to standard output. Prompts and errors go to standard error. When typing at a terminal, keep standard error visible there or pipe it together with standard output so you see the questions. The exit code is 0 on success, 2 for a mistyped command line rejected by the argument parser, 4 when you are signed out of a server or the session has ended, and 1 for anything else."
        </p>
        <p>
            <code>"telmoni chat"</code>
            " also takes its messages from a pipe, one per line. The line after a question is its answer, so a message that hands work to another agent is followed by "
            <code>"yes"</code>
            ". If nothing had to be asked, that "
            <code>"yes"</code>
            " is not sent to the agent. A permission is answered only by a line that comes after the agent asks for it."
        </p>
        <pre>
            <code>
                "printf '%s\\n' '@codex Run the tests and list the failures.' yes | telmoni chat"
            </code>
        </pre>
        <p>
            "If a line cannot reach the agent or model it names, Telmoni says so and drops follow-up messages to the current agent until you address an agent again. Local thread commands still work. When the input ends, the turn in hand finishes, and anything an agent still asks permission for is refused. "
            <code>"telmoni agent list --json"</code>
            " is for programs to read."
        </p>
        <h2>"Environment variables"</h2>
        <table>
            <thead>
                <tr>
                    <th>"Variable"</th>
                    <th>"What it does"</th>
                </tr>
            </thead>
            <tbody>
                <tr>
                    <td><code>"TELMONI_CONFIG_DIR"</code></td>
                    <td>
                        "An absolute path where Telmoni keeps its settings, agents and threads, in place of "
                        <code>"~/.config/telmoni"</code>
                        "."
                    </td>
                </tr>
                <tr>
                    <td><code>"TELMONI_ACP_V2"</code></td>
                    <td>
                        "A nonempty value other than "
                        <code>"0"</code>
                        " offers the ACP v2 preview to agents set to auto."
                    </td>
                </tr>
                <tr>
                    <td><code>"NO_COLOR"</code></td>
                    <td>
                        "A nonempty value turns off bold in line-by-line chat and colour on the interactive screen."
                    </td>
                </tr>
                <tr>
                    <td><code>"TELMONI_HOST"</code></td>
                    <td>
                        "A server address. An explicit "
                        <code>"--host"</code>
                        " overrides it. A positional address takes precedence over both. Without an override, login uses the hosted service and other server commands use your current sign-in."
                    </td>
                </tr>
            </tbody>
        </table>
        <h2>"Server commands"</h2>
        <p>
            "These use an optional Telmoni server and act as the person who signed in. "
            <a href=(links::doc(cx, "server"))>"Connect to a server"</a>
            " shows them in use."
        </p>
        <table>
            <thead>
                <tr>
                    <th>"Command"</th>
                    <th>"What it does"</th>
                </tr>
            </thead>
            <tbody>
                <tr>
                    <td><code>"telmoni login HOST"</code></td>
                    <td>
                        "Give your server address or omit HOST to use the default. Sign in through the browser or follow the displayed code instructions. "
                        <code>"--device"</code>
                        " shows a code to enter in a browser on another computer."
                    </td>
                </tr>
                <tr>
                    <td>
                        <code>"telmoni whoami"</code>
                        ", "
                        <code>"telmoni logout"</code>
                    </td>
                    <td>
                        "Show who is signed in and to which server, or end the session. Logout also accepts a server address."
                    </td>
                </tr>
                <tr>
                    <td><code>"telmoni workspace list"</code></td>
                    <td>"List your workspaces, the selected one starred."</td>
                </tr>
                <tr>
                    <td><code>"telmoni workspace new NAME"</code></td>
                    <td>"Create a workspace and select it."</td>
                </tr>
                <tr>
                    <td><code>"telmoni workspace select ID"</code></td>
                    <td>
                        "Choose the workspace other commands act on, by its ID or its name. "
                        <code>"telmoni workspace show"</code>
                        " shows the choice."
                    </td>
                </tr>
                <tr>
                    <td><code>"telmoni workspace delete ID"</code></td>
                    <td>
                        "Delete an additional workspace you own by ID or name. Select another workspace first. Type the name to confirm unless you passed "
                        <code>"--force"</code>
                        "."
                    </td>
                </tr>
                <tr>
                    <td>
                        <code>"telmoni api-key list"</code>
                        ", "
                        <code>"telmoni api-key create"</code>
                        ", "
                        <code>"telmoni api-key revoke ID"</code>
                    </td>
                    <td>
                        "List, issue or revoke the selected workspace's API keys. Only the new key's secret goes to standard output, once. Its ID goes to standard error."
                    </td>
                </tr>
            </tbody>
        </table>
    }
    .boxed()
}

pub(super) fn local_data(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "Telmoni keeps your threads, file snapshots and settings on your computer. It runs no model and needs no account. This page says where everything is kept, what an agent receives and what leaves your computer."
        </p>
        <h2>"Where Telmoni keeps things"</h2>
        <p>
            "Everything is in "
            <code>"~/.config/telmoni"</code>
            ", or in "
            <code>"$XDG_CONFIG_HOME/telmoni"</code>
            " when XDG_CONFIG_HOME is absolute, or in "
            <code>"%APPDATA%\\telmoni"</code>
            " on Windows. Set "
            <code>"TELMONI_CONFIG_DIR"</code>
            " to an absolute path to keep it elsewhere."
        </p>
        <table>
            <thead>
                <tr>
                    <th>"File"</th>
                    <th>"What it holds"</th>
                </tr>
            </thead>
            <tbody>
                <tr>
                    <td><code>"config.json"</code></td>
                    <td>
                        "The agents you added, and the ACP version and review mode you set for any of them."
                    </td>
                </tr>
                <tr>
                    <td><code>"agents/"</code></td>
                    <td>
                        "Registry installs, their launch settings and the offline PATH cache for each platform."
                    </td>
                </tr>
                <tr>
                    <td><code>"chats/"</code></td>
                    <td>"Each thread's messages, recorded hand-offs and snapshots."</td>
                </tr>
                <tr>
                    <td><code>"shared/"</code></td>
                    <td>
                        "For each agent, the threads as that agent may read them. "
                        <code>"telmoni forget ID"</code>
                        " deletes a thread's copies here too."
                    </td>
                </tr>
                <tr>
                    <td><code>"folders/"</code></td>
                    <td>
                        "Which thread works in which folder now, and which ones wait."
                    </td>
                </tr>
                <tr>
                    <td><code>"credentials.json"</code></td>
                    <td>"Your sessions on servers."</td>
                </tr>
            </tbody>
        </table>
        <p>
            "On Unix, Telmoni creates thread records and the credentials file with owner-only permissions. On Windows, check who has access to the folder."
        </p>
        <h2>"What an agent receives"</h2>
        <p>
            "An agent receives the messages you send it and the "
            <a href=(links::doc(cx, "hand-offs"))>"catch-up you approve"</a>
            " when the thread moves to it. Telmoni can prepare a copy for the agent before you approve. New exchanges with other agents and the notes and pins drawn from them stay out of that copy until you approve sharing them. Agents may send messages and code to their providers."
        </p>
        <p>
            "Excluding a message removes it from the affected agents' copies. Your local history still shows what you sent, including edits you made to a hand-off. Exclusion cannot retract material an agent has already received."
        </p>
        <p>
            "An agent runs as you, in the folder where you started the thread, so it can read any file you can. Telmoni's own part is narrower. It leaves "
            <code>".env*"</code>
            ", "
            <code>"credentials.json"</code>
            ", "
            <code>".credentials.json"</code>
            " and the files Git ignores out of snapshots. Quoted messages and notes can still name those files. To keep a message out of what Telmoni tells an agent, "
            <a href=(links::doc(cx, "notes"))>"exclude it"</a>
            "."
        </p>
        <h2>"What leaves your computer"</h2>
        <p>
            "Telmoni contacts the ACP Registry when you run "
            <code>"telmoni agent registry"</code>
            " or "
            <code>"telmoni agent install ID"</code>
            ", and downloads the agent you confirm from the source the registry names, with npm or uv for a package. A thread contacts no Telmoni service. What your agents send to their providers is for each provider to describe."
        </p>
        <p>
            "The "
            <a href=(links::doc(cx, "server"))>"server commands"</a>
            " talk to the Telmoni server you sign in to. Signing in does not upload your threads or file snapshots. Beyond these, Telmoni makes no network requests of its own."
        </p>
        <h2>"Delete what Telmoni keeps"</h2>
        <p>
            <code>"telmoni forget ID"</code>
            " deletes one "
            <a href=(links::doc(cx, "threads"))>"thread's record and snapshots"</a>
            ". If an agent keeps separate session history, remove it with the agent's own program. "
            <code>"telmoni logout"</code>
            " ends a server session and forgets it on this computer."
        </p>
    }
    .boxed()
}

pub(super) fn cloud(cx: &Cx) -> BoxView<'_> {
    let sign_up = links::signup(cx).unwrap_or_else(|| links::login(cx));
    view! {
        <p>
            "Telmoni Cloud is the Telmoni server, run for you. It has the same console, workspaces, roles and API as a server you run yourself, with no server, database, sign-in provider or mail to set up. Working in a thread still needs no account. Use Telmoni Cloud for what "
            <a href=(links::doc(cx, "server"))>"the server adds"</a>
            ": workspaces, people and their access."
        </p>
        <p>
            "These steps assume the hosted console is available and accepting sign-ups. You need a verified email address."
        </p>
        <h2>"Create your account"</h2>
        <ol>
            <li>
                "Choose "
                <a href=(sign_up)>"Sign up"</a>
                " and follow the screen that opens. Your first sign-in creates your account. If you already have one, "
                <a href=(links::login(cx))>"sign in"</a>
                "."
            </li>
            <li>
                "When workspace sign-ups are open, the console creates a default workspace named from your email address. You own it and can rename it under its Settings."
            </li>
            <li>
                "Invite people under Manage → Members and choose each person's "
                <a href=(links::doc(cx, "members"))>"role"</a>
                ". Give an email address and Telmoni Cloud mails the invitation."
            </li>
        </ol>
        <p>
            <a href=(links::doc(cx, "sign-in"))>"Signing in"</a>
            " covers the first sign-in and signing out. "
            <a href=(links::doc(cx, "workspaces"))>"Workspaces"</a>
            " covers creating more of them."
        </p>
        <h2>"Connect your terminal"</h2>
        <p>
            "With no address and "
            <code>"TELMONI_HOST"</code>
            " unset, "
            <code>"telmoni login"</code>
            " signs in to Telmoni Cloud."
        </p>
        <pre><code>"telmoni login\ntelmoni whoami\ntelmoni workspace list"</code></pre>
        <p>
            "Open the address shown if the browser does not open, and enter a code if prompted. Sign in, check the account and client, then choose Sign in this device. For a remote terminal, use "
            <code>"telmoni login --device"</code>
            " and enter the displayed code in a browser. "
            <code>"telmoni whoami"</code>
            " then shows your account and the server, "
            <code>(crate::DEFAULT_CONSOLE_URL)</code>
            ". If your console has another address, specify it with --host for each command."
        </p>
        <p>
            "From here, Telmoni Cloud works like any server. "
            <a href=(links::doc(cx, "server"))>"Connect to a server"</a>
            " covers choosing a workspace and managing API keys. If you are also signed in to a server of your own, commands after login default to the current sign-in. To name another, use "
            <code>"--host"</code>
            " or "
            <code>"TELMONI_HOST"</code>
            " ("
            <a href=(links::doc(cx, "reference"))>"Commands and scripts"</a>
            ")."
        </p>
        <h2>"Telmoni Cloud or your own server"</h2>
        <p>"Both are the same server. The difference is who runs it."</p>
        <table>
            <thead>
                <tr>
                    <th>"What"</th>
                    <th>"Telmoni Cloud"</th>
                    <th>"A server you run"</th>
                </tr>
            </thead>
            <tbody>
                <tr>
                    <td>"The server"</td>
                    <td>"Run for you, with its database."</td>
                    <td>"You install it with Postgres and keep both running."</td>
                </tr>
                <tr>
                    <td>"Updates"</td>
                    <td>"Applied for you."</td>
                    <td>"You migrate the database, then start the new version."</td>
                </tr>
                <tr>
                    <td>"Sign-in"</td>
                    <td>"Telmoni Cloud's sign-in screen."</td>
                    <td>"Your own OIDC provider."</td>
                </tr>
                <tr>
                    <td>"Mail"</td>
                    <td>
                        "Invitations and account deletion codes are mailed for you."
                    </td>
                    <td>
                        "Sent through your SMTP server. Without one, invitations are links to pass on."
                    </td>
                </tr>
                <tr>
                    <td>"Limits"</td>
                    <td>
                        "Depend on the workspace owner’s account and service limits."
                    </td>
                    <td>"None on workspaces, the audit log or MCP tool calls."</td>
                </tr>
                <tr>
                    <td>"Workspace data"</td>
                    <td>"In Telmoni Cloud's database."</td>
                    <td>"In your database."</td>
                </tr>
            </tbody>
        </table>
        <p>
            "Whoever runs a server can read what its workspaces hold, which "
            <a href=(links::doc(cx, "workspaces"))>"Workspaces"</a>
            " lists. To keep that with you, see "
            <a href=(links::doc(cx, "self-hosting"))>"Self-hosting"</a>
            "."
        </p>
        <h2>"Plans and limits"</h2>
        <p>
            "A plan belongs to an account and applies to the workspaces that account owns. Settings → Billing, in the console, shows the plan your account is on and lets you change it."
        </p>
        <p>"Limits can affect the following actions."</p>
        <ul>
            <li>
                "The service can cap the number of workspaces you own. The cap includes your default "
                <a href=(links::doc(cx, "workspaces"))>"workspace"</a>
                "."
            </li>
            <li>
                "A restricted workspace blocks invitations, new API keys and assistant questions. Owners and admins can still remove people and revoke invitations and keys. Other members can leave, and the owner can delete an additional workspace."
            </li>
            <li>
                "The "
                <a href=(links::doc(cx, "audit-log"))>"Audit log"</a>
                " page explains any restriction on reading the log. Events are recorded either way."
            </li>
            <li>
                "An "
                <a href=(links::doc(cx, "mcp"))>"MCP client"</a>
                " gets 429 Too Many Requests with a Retry-After header when the workspace owner’s daily allowance runs out. All members and all workspaces that account owns share the allowance. It resets at midnight UTC."
            </li>
        </ul>
        <h2>"What stays on your computer"</h2>
        <p>
            "Signing in does not upload your threads or file snapshots. Telmoni keeps them on your computer, as "
            <a href=(links::doc(cx, "local-data"))>"Local data and privacy"</a>
            " describes. Agents may still send messages and code to their own providers. Opt-in thread sync is planned and is not available yet."
        </p>
        <h2>"Closing your account"</h2>
        <p>
            "Delete your account under Settings → Privacy. That deletes every workspace you own and removes you from the others. Telmoni Cloud mails a code to confirm, so the account needs a verified email address. If the page says to cancel a subscription first, do that under Manage billing on the Billing page, then delete the account. "
            <a href=(links::doc(cx, "account"))>"Your account"</a>
            " has each step."
        </p>
    }
    .boxed()
}

pub(super) fn server(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "You can work with coding agents in a thread without a server. The optional Telmoni server adds workspaces: a workspace groups people and their access, with its API keys and audit log. Connect Telmoni to one to manage workspaces and API keys from your terminal. You can work in any number of local repositories without registering them."
        </p>
        <h2>"Connect from the terminal"</h2>
        <p>
            "Use the address your administrator gives you or "
            <a href=(links::doc(cx, "self-hosting"))>"run your own server"</a>
            ". Replace the example hostname with yours."
            if links::hosted(cx) {
                " For "
                <a href=(links::doc(cx, "cloud"))>"Telmoni Cloud"</a>
                ", leave the address out. Make sure "
                <code>"TELMONI_HOST"</code>
                " is unset."
            }
        </p>
        <pre><code>"telmoni login telmoni.example.com"</code></pre>
        <p>
            "Check the account and client in your browser, then choose Sign in this device. For a remote terminal, use "
            <code>"telmoni login --device telmoni.example.com"</code>
            " and enter the displayed code in a browser. Telmoni also offers a code when it cannot use a local browser or open a local port. Each coding agent still handles its own sign-in."
        </p>
        <p>
            "You can stay signed in to several servers. Commands use the last one you signed in to unless you specify "
            <code>"--host"</code>
            " or set "
            <code>"TELMONI_HOST"</code>
            "."
        </p>
        <h2>"Choose a workspace"</h2>
        <p>
            "Check the server and account first. Replace ID with a workspace ID from the list."
        </p>
        <pre>
            <code>
                "telmoni whoami\ntelmoni workspace list\ntelmoni workspace select ID\ntelmoni workspace show"
            </code>
        </pre>
        <p>
            "The star marks the selection, initially your default workspace if you have one. You can select by name, but use the ID if names look alike or a name looks like a UUID. If you lose access to your selection, choose another workspace before managing keys."
        </p>
        <p>
            "Owners and admins can manage "
            <a href=(links::doc(cx, "connect"))>"API keys"</a>
            " for applications. "
            <code>"telmoni api-key create"</code>
            " writes the secret once to standard output. If Telmoni loses the response or cannot write the secret, it tries to revoke the key. If it cannot confirm revocation, check "
            <code>"telmoni api-key list"</code>
            " for the ID in the error. If present, run "
            <code>"telmoni api-key revoke ID"</code>
            " before issuing a replacement."
        </p>
        <p>
            "Run "
            <code>"telmoni logout"</code>
            " to end the session on this computer. The "
            <a href=(links::doc(cx, "reference"))>"command reference"</a>
            " lists every server command."
        </p>
        <h2>"Your first workspace in the console"</h2>
        <p>
            "These steps use a writable workspace where you are an owner or admin. If you have no workspace yet, sign-in opens Settings → Notifications."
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
                "If your server includes audit access, owners and admins can see the invitation and key issuance under Manage → "
                <a href=(links::doc(cx, "audit-log"))>"Audit log"</a>
                "."
            </li>
        </ol>
        <p>
            "You can read downloaded guides offline. With the website enabled, a local server also serves its bundled guides without internet access. Reading and updating workspace data requires a connection to the server. Sign-in and the assistant need their configured providers."
        </p>
        <h2>"What stays on your computer"</h2>
        <p>
            "Signing in does not upload your threads or file snapshots. The console's "
            <a href=(links::doc(cx, "assistant"))>"Assistant"</a>
            " answers questions about the guides. It cannot see your local threads or work on your files."
        </p>
        <h2>"Planned for the server"</h2>
        <p>
            "Opt-in thread sync, browser history, sharing with selected workspace members and remote approvals are planned. These features are not available yet. For now, reopen a thread with "
            <code>"telmoni resume ID"</code>
            " from the folder where you started it."
        </p>
    }
    .boxed()
}

pub(super) fn assistant(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "The Assistant button stays in the upper right of the console as you scroll. Select it or press ⌘J (Ctrl J) to ask how Telmoni works. The assistant floats over the current page. From your account settings, open a workspace first. It knows the current workspace's name and your role in it. Its answers draw on the documentation and your conversation. It changes nothing."
        </p>
        <p>
            "The window stays open as you move between pages. Drag it by its title bar, size it from any edge or corner, or use Full size (or double-click the title bar) to fill the screen; it opens where you left it. On a small screen it fills the screen. Minimize closes it, as Escape does from inside it. Enter sends a question, and Shift+Enter starts a new line. If a question is refused, the window keeps your text and shows the reason."
        </p>
        <h2>"What it answers from"</h2>
        <p>
            "For each question, the assistant searches the documentation. It cannot read the list of members, invitations, API keys, devices, the audit log or another workspace."
        </p>
        <p>
            "Sources, under a response, lists the guides it cites, each opening in a new tab. A response that cites nothing lists every guide found for your question."
        </p>
        <h2>"Conversations and background responses"</h2>
        <p>
            "Conversations are private to you and the workspace you asked from. Conversation history lists the 50 most recent, and New conversation starts another. A conversation takes up to 100 questions; after that, start a new one. A response keeps running when you close the window, navigate away or close the tab; open its conversation from the history to see it. Stop response cancels it; Delete conversation, in the history, removes it and stops its response. A failed or stopped response is marked as incomplete, and is not reused as context for another answer."
        </p>
        <h2>"Privacy and limits"</h2>
        <p>
            "A server allows 30 questions per person in a rolling hour, across workspaces, unless its administrator sets another limit, and can cap the questions everyone together may ask in a rolling day; by default there is no such cap. A server with no chat provider set up takes no new questions. Self-hosting, below, has the settings."
        </p>
        <p>
            "The embeddings provider receives your question to find relevant passages. It also receives documentation passages when they need indexing. The chat provider receives your question, recent completed messages, the workspace's name, your role in it and the retrieved passages. A server can use different providers for these two requests. Check the sources before relying on an answer. Responses stop when your session expires, you are no longer in the workspace, or it becomes read-only, and a read-only workspace takes no new questions; its conversations stay readable and deletable. Deleting the workspace or your account erases the associated history; leaving or being removed makes your conversations there unavailable."
        </p>
        <p>
            "History expires after 30 days without a new question. Resending the same form reopens its existing conversation, even when every response slot is busy, though not once the workspace is read-only. This uses no extra allowance. A form is the same only with the same question, in the same conversation or in none; a changed copy is refused. Expired or deleted history stays closed. A form that was never answered can be sent for 30 days; after that, reload the page before asking. Cleanup continues while the assistant is disabled. One response per person can run at once, and 8 in all on a server. Servers that share a database share those 8. Stopping a response or deleting its conversation frees its place when the worker stops. If a server exits unexpectedly or you delete your account, each reserved place becomes available at its deadline. The hourly question limit applies across workspaces. Deleting history does not reset it. A question holds at most 4000 characters, and a response can run for at most 3 minutes. Once a response times out, choosing Stop leaves it marked failed. A response still running when the server stops is marked failed; if the server stops without warning, once its time is up. Reconnecting never resubmits your question."
        </p>
        <h2>"Self-hosting"</h2>
        <p>
            "The assistant is off by default. If AGENT_MODEL_PROVIDER is unset or blank, the assistant starts no model clients or answer workers. You can still read and delete your saved conversations until they expire. The server bundles a copy of the Telmoni guides. Configure the chat and embedding models to use them. Leave AGENT_DOCS_FILE unset to use the guides included with your server version."
        </p>
        <p>
            "Check the provider's data policy before you turn it on. Choose a chat model with a context of at least 32,000 tokens."
        </p>
        <p>
            "To replace the guides with your own articles, set AGENT_DOCS_FILE to a readable UTF-8 file in the format of the public /llms-full.txt export. Only the assistant uses this file. The public /docs pages and downloads still show the bundled guides. Start each article with # and a title, followed by a Source line with an HTTPS address, a blank line and the article text. Separate articles with a blank line. Give each source a unique path without credentials, a query or a fragment. Loopback HTTP is also accepted for local development."
        </p>
        <p>
            "The server reads the file at startup. A missing or malformed custom file stops startup. So does a file over 16 MiB. Restart after replacing it. Citations open the listed addresses. All workspaces share the file, so include only material they may read and you may share with your configured model providers."
        </p>
        <p>
            "Set AGENT_MODEL_PROVIDER to openai (Chat Completions) or anthropic, plus AGENT_MODEL_URL and AGENT_MODEL. Set EMBEDDINGS_URL and EMBEDDINGS_MODEL to an embedding endpoint returning 768 values. Set API keys in AGENT_MODEL_API_KEY and EMBEDDINGS_API_KEY. Startup checks that each configured key can be sent in an HTTP header. Endpoints require HTTPS; a local model may use HTTP on loopback. For the Anthropic protocol, use the base URL without /v1; compatible chat and embedding endpoints use their /v1 base."
        </p>
        <p>
            "AGENT_MAX_TOKENS defaults to 2048, at most 4096, and AGENT_QUESTIONS_PER_HOUR to 30, at most 1000. AGENT_QUESTIONS_PER_DAY, at most 1,000,000, optionally caps the questions everyone together may ask in a rolling day, which bounds what the model costs; unset, there is no cap. AGENT_REASONING_EFFORT optionally sets the compatible chat protocol's reasoning effort: none, minimal, low, medium, high or xhigh. Leave it unset for models without reasoning support, and with anthropic, where it stops startup. Startup requires keys for api.openai.com and api.anthropic.com. For other endpoints, supply any keys the provider requires. Set EMBEDDINGS_REQUEST_DIMENSIONS to true (false when unset) to ask the embedding provider explicitly for 768 values when needed. The database needs pgvector, supplied by the development Postgres image. The server embeds changed passages on the next question. The index accepts up to 1,000 passages and 16 MiB of documentation, including the title and URL on each passage. Those two limits are checked when a question is asked, not at startup: a file within 16 MiB whose passages, with their titles and URLs, pass them starts the server and then fails every question. Removing AGENT_MODEL_PROVIDER disables new questions while saved conversations remain readable and deletable."
        </p>
    }
    .boxed()
}

pub(super) fn sign_in(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "Use your server's identity provider to sign in to the browser console. Sign in opens /auth/sign-in, which sends you directly to your provider. Telmoni has no passwords of its own. To sign in from a device, follow "
            <a href=(links::doc(cx, "connect"))>"API"</a>
            "."
        </p>
        <h2>"Your first sign-in"</h2>
        <p>
            "Your first sign-in creates your account; Telmoni has no sign-up form of its own. If your provider has a sign-up screen and your server takes new accounts, Sign up opens that screen from /auth/sign-up. Otherwise there is only Sign in, and whoever runs the server adds you at the provider. A server can close account sign-ups: a first sign-in is then accepted only for an address with an open invitation, and anyone else is told \"Sign-ups are closed. Ask somebody to invite you.\" The name and email the provider gives are the ones Telmoni shows, until you choose a name of your own ("
            <a href=(links::doc(cx, "account"))>"Your account"</a>
            ")."
        </p>
        <p>
            "Your provider must share a verified email address. When workspace sign-ups are open, your first visit to the console creates your default workspace, whether or not you were invited to another. Telmoni takes up to 80 characters from your email before the @ or any +tag and trims the name. If the name is blank or disallowed, you get Untitled workspace. You own it and can rename it whenever you like. When workspace sign-ups are closed, your account and invitations remain available."
        </p>
        <h2>"When a sign-in doesn't complete"</h2>
        <p>
            "If the provider refuses or cancels a sign-in, or it was started in another browser, or took longer than ten minutes, start a fresh sign-in from the browser you want to use. When Telmoni itself turns away an account the provider has signed in, it also ends that provider session where the provider allows it, so starting again can use another account."
        </p>
        <p>
            "Too many sign-in requests may ask you to wait up to a minute before trying again. Networks can share this allowance; existing signed-in sessions are unaffected."
        </p>
        <h2>"Signing out"</h2>
        <p>
            "Sign out from the account menu at the bottom of the console sidebar. If your server has a public website, select the Telmoni name at the top of that sidebar to visit it. While you're signed in, the home page and the Site menu at the bottom of the docs sidebar show Console in place of Sign in, which returns you to your workspace. A website with a Sign up button shows Sign out in its place, which opens the confirmation page."
        </p>
        <p>
            "A link to "
            <code>"/auth/logout"</code>
            " asks first, so a link elsewhere cannot sign you out. Signing out ends your Telmoni session; some identity providers end their own with it. Where yours does not, its single sign-on may let you back in without asking again. To end your sessions in other browsers, see "
            <a href=(links::doc(cx, "account"))>"Your account"</a>
            "."
        </p>
    }
    .boxed()
}

pub(super) fn connect(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "Use /v1 from a CLI, an SDK or your application. Sign in as a person to list, create and delete workspaces and manage API keys. An application uses a workspace API key. An editor or a desktop assistant can connect over "
            <a href=(links::doc(cx, "mcp"))>"MCP"</a>
            " instead."
        </p>
        <h2>"Sign in on your own computer"</h2>
        <p>
            "Use this when the client and the browser run on the same computer. It is the authorization code flow with PKCE (RFC 8252)."
        </p>
        <ol>
            <li>
                "Listen on a free port from 1024 to 65535 at 127.0.0.1. Make a code_verifier and a state, each 32 random bytes in base64url. Make code_challenge, the base64url SHA-256 of code_verifier. Keep the verifier private."
            </li>
            <li>
                "Send "
                <code>"POST /v1/auth/browser-sign-ins"</code>
                " with port, code_challenge and state as JSON. Open the returned authorization_uri in the browser. The person signs in and chooses Sign in this device."
            </li>
            <li>
                "The browser arrives at http://127.0.0.1:<port>/callback with state and either code or error=access_denied. Ignore a request with any other state."
            </li>
            <li>
                "Send "
                <code>"POST /v1/auth/token"</code>
                " with code and code_verifier within two minutes. A code works once. A wrong verifier spends it. Signing out of any browser session voids outstanding codes. On 400 invalid_grant, start again."
            </li>
        </ol>
        <h2>"Sign in from another device"</h2>
        <p>
            "Use a code when the browser is elsewhere, such as over SSH or in a container."
        </p>
        <ol>
            <li>
                "Send "
                <code>"POST /v1/auth/device-codes"</code>
                " without a body. Show the user_code and verification_uri to the person signing in. Keep device_code private. To be named on the approval page, an SDK sends a User-Agent such as telmoni-python/1.2.0: telmoni-python, telmoni-typescript, telmoni-rust or telmoni-go, then a version of numbers and dots. The CLI includes its operating system and architecture, for example telmoni-cli/1.2.0 (linux; x86_64). Other clients show as unknown. The response also includes verification_uri_complete with the code filled in, expires_in in seconds and interval."
            </li>
            <li>
                "Open the verification address, sign in and enter the code. Choose Continue and check the request. Choose Sign in this device only for a code your own client showed you. The code expires after ten minutes. Approving it leaves at most two minutes for the client to claim the session."
            </li>
            <li>
                "Poll "
                <code>"POST /v1/auth/token"</code>
                " with "
                <code>"{\"device_code\":\"<device_code>\"}"</code>
                " as JSON. Wait at least interval seconds between polls. The initial interval is five seconds. On HTTP 400, read error. Keep waiting on authorization_pending. Add five seconds on each slow_down up to 60. Stop on access_denied, expired_token or invalid_grant. A code can be claimed only once. Start again if the token response is lost."
            </li>
            <li>
                "Use the returned access_token in "
                <code>"Authorization: Bearer <access_token>"</code>
                " on API requests. Keep it private. Send JSON bodies with Content-Type application/json."
            </li>
        </ol>
        <h2>"Authenticate a client"</h2>
        <p>
            "GET /v1/auth/session returns your id, nullable email, name and display_name, and expires_in in seconds. Exchanging an approved code creates a device session for up to 90 days. Keep its bearer on the client that requested it. A browser cookie, an MCP grant and a workspace API key cannot act as this session. Review devices under Manage → Devices. DELETE /v1/auth/session with this session’s bearer returns 204 even when it has already ended. You can also sign out under Settings → Privacy."
        </p>
        <p>
            "Use lowercase hyphenated UUIDs, including in paths. Send UTF-8 JSON objects. The encoded body limit is 64 KiB, except 1 KiB for the token request. Omit unknown fields. A positional array returns 422 invalid when creating a workspace, 422 invalid when issuing an API key and 400 invalid_grant when polling. Read the exact schemas and examples in crates/api/openapi.json in the server source."
        </p>
        <h2>"Choose a workspace"</h2>
        <p>
            "GET /v1/workspaces returns workspaces with id, name and default in membership order, oldest first. Pass the exact next value as ?after=<next> for another page of up to 100. It identifies a membership and differs from the workspace ID. Leaving and rejoining invalidates that membership’s cursor. Restart on feed_changed."
        </p>
        <p>
            "POST /v1/workspaces with a fresh request UUID and a name creates a workspace you own and returns it. After a timeout, send the same request again: it returns the workspace already created. DELETE /v1/workspaces/{workspace} deletes one you own and everything in it, returning 204. It asks for no confirmation, so have your client ask first. Your default workspace returns 422."
        </p>
        <h2>"Connect an application"</h2>
        <p>
            "An owner or admin opens Manage → API keys and issues a key. The console shows the key ID and a first request to try. Save the secret immediately. Submitting the same form again identifies the key without revealing the secret. With a device session, POST a fresh id to /v1/workspaces/{workspace}/api-keys and save the returned secret immediately on your server. Repeating the same ID returns 409 conflict and cannot recover the secret. If issuance times out or you lose the secret, send DELETE /v1/workspaces/{workspace}/api-keys/{key} before issuing a replacement with a fresh ID. GET the same collection for active key IDs in UUID order, up to 100 at a time. Use ?after=<next> while next is present. Restart to see concurrent insertions before the cursor."
        </p>
        <p>
            "Send the secret as Authorization: Bearer <secret> to GET /v1/workspaces/{workspace}, which returns the workspace's id and name. A key opens that one workspace and nothing else; no other route takes it yet. Never put a workspace API key in a browser. Removing or demoting the issuer revokes the key, and the audit log records each key that ended. Before that person leaves, have another owner or admin issue a replacement."
        </p>
        <h2>"Handle errors"</h2>
        <p>
            "For HTTP 400 from POST /v1/auth/token, read the protocol error from error. For other failures, branch on code and display error as text. A 401 unauthenticated response challenges with WWW-Authenticate: Bearer. Check the credential type and expiry. On 403 the code says what to change: forbidden is the person’s role or access and workspace_restricted a workspace that takes no writes. A 404 not_found conceals workspace membership, while resource_not_found identifies a missing resource. Correct a 422 invalid request before sending it again."
        </p>
        <p>
            "For 409 conflict, refresh state before deciding what to submit. Restart a listing on feed_changed. A 500 internal error or a timeout does not prove the operation failed. On 429 rate_limited follow Retry-After or wait a minute if it’s missing."
        </p>
    }
    .boxed()
}

pub(super) fn mcp(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "Connect an MCP client, such as an editor or a desktop assistant, to one of your workspaces. It signs in as you, to that workspace alone, and works only while you are a member of it."
        </p>
        <h2>"Connecting a client"</h2>
        <p>
            "In the client, add a remote MCP server at the workspace's endpoint: the server's address, then "
            <code>"/mcp/"</code>
            " followed by the workspace's ID, as Settings → Workspaces lists it. The client opens the server's Connect a client page in your browser; sign in if asked. Check that the client it names is the one you just set up, and where you will be sent back to, then choose Connect. Cancel sends the client away with nothing."
        </p>
        <h2>"What a connection reaches"</h2>
        <p>
            "A client gets a token for the one workspace you connected it to. The token lasts an hour, and the client renews it on its own for up to 90 days, after which it asks you to connect it again. Each call is checked against your membership: leaving the workspace, or its deletion, ends the connection, as deleting your account does."
        </p>
        <p>
            "It has one tool so far. "
            <code>"get_workspace"</code>
            " takes no arguments and returns the workspace's ID, its name and your role in it. It changes nothing. Each successful call appears in the workspace audit log. A server can limit tool calls. A refused call answers 429 Too Many Requests, with the reason as the call's error and a Retry-After header saying when to try again."
        </p>
        <h2>"Revoking a client"</h2>
        <p>
            "Settings → Privacy → Connected MCP clients lists every client you connected, with its workspace, when it connected and when it was last used, to the minute. Revoke, in its … menu, ends its access at once."
        </p>
        <h2>"For client developers"</h2>
        <p>
            "The endpoint uses MCP's Streamable HTTP transport without sessions. JSON-RPC requests get JSON replies. Accepted notifications get HTTP 202 Accepted with no body. Called without a valid token, it answers 401 with a WWW-Authenticate header naming its protected resource metadata (RFC 9728), at "
            <code>"/.well-known/oauth-protected-resource/mcp/"</code>
            " followed by the workspace's ID, which names the server as the authorization server; that server's metadata (RFC 8414) is at "
            <code>"/.well-known/oauth-authorization-server"</code>
            ". A client registers itself (RFC 7591) as a public client, with one to five redirect URIs, each HTTPS, loopback HTTP or its own app scheme; signs its person in with the authorization code flow, PKCE (S256), one of those redirect URIs, named at both steps, and the endpoint as its resource (RFC 8707); and renews with refresh tokens, each replaced when used. A token works only at the endpoint it was issued for. A request must name the server's own host. A browser's posts from another site's page are refused before they are read, and no CORS headers are sent, so a client running in a web page cannot connect. A registration that no one connects within a day lapses, and while 1,000 wait unconnected the server refuses new ones, saying to try again tomorrow."
        </p>
    }
    .boxed()
}

pub(super) fn workspaces(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "Your account holds workspaces. A workspace is where things are kept and who they are shared with: it holds the people invited to it, its API keys and its audit log. Everyone in it has a role ("
            <a href=(links::doc(cx, "members"))>"Members and roles"</a>
            "): everyone sees its members, and the owner and admins can see open invitations and the audit log where included. Whoever creates it is its owner."
        </p>
        <h2>"Your default workspace"</h2>
        <p>
            "When workspace sign-ups are open, your first visit to the console creates a workspace for your account. Telmoni takes up to 80 characters from your email before the @ or any +tag and trims the name. If the name is blank or disallowed, you get Untitled workspace. You can rename it and invite people to it like any other. You cannot delete it separately because it goes with your account."
        </p>
        <h2>"Managing them"</h2>
        <p>
            "Manage workspaces, at the foot of the workspace switcher, opens Settings → Workspaces: every workspace you belong to, oldest membership first, with its ID, your role, which one is your default and, if you chose one under Account, which one signing in opens. From there, open one, go to its settings if you run it, leave it unless you own it, or create another."
        </p>
        <h2>"Creating another"</h2>
        <p>
            "Choose New workspace from the workspace switcher for another. A name containing an offensive word is refused, and so is a new workspace while workspace sign-ups are closed. Sending the same form again, say after a slow answer, creates no second workspace."
        </p>
        <p>
            "A server can limit how many workspaces you own. The limit counts the workspace made with your account. Check the New workspace form for any conditions on creating a workspace."
        </p>
        <h2>"Its name"</h2>
        <p>
            "An owner or admin renames it under Settings. Its address is "
            <code>"/workspaces/"</code>
            " followed by its ID, so links to it keep working after a rename; Settings shows the ID, with a button to copy it, and Settings → Workspaces shows it to everyone in it."
        </p>
        <h2>"The one you open in"</h2>
        <p>
            "Signing in opens the workspace you choose under Settings → Account → Home workspace, otherwise your default workspace, otherwise the oldest one you own, otherwise the oldest one you belong to."
        </p>
        <h2>"API keys"</h2>
        <p>
            "Owners and admins issue and revoke keys under Manage → API keys. See "
            <a href=(links::doc(cx, "connect"))>"API"</a>
            " for using one. A read-only workspace issues no new keys. You can still revoke them."
        </p>
        <h2>"Devices"</h2>
        <p>
            "Manage → Devices lists only your own signed-in devices, the same ones in every workspace. View in Privacy takes you to the sign-in, where you can revoke access. Each new sign-in registers a new device. See "
            <a href=(links::doc(cx, "connect"))>"API"</a>
            "."
        </p>
        <h2>"Who can see what"</h2>
        <p>
            "These are the visibility rules inside Telmoni. A connected workspace MCP client acts with your access to the tools you authorized."
        </p>
        <table>
            <thead>
                <tr>
                    <th>"What"</th>
                    <th>"Who can see it"</th>
                </tr>
            </thead>
            <tbody>
                <tr>
                    <td>"The list of members"</td>
                    <td>"Every member: each person's name, email address and role"</td>
                </tr>
                <tr>
                    <td>"Open invitations and the audit log where included"</td>
                    <td>"The owner and admins"</td>
                </tr>
                <tr>
                    <td>"Your devices and sign-ins"</td>
                    <td>"You alone, whatever your role"</td>
                </tr>
                <tr>
                    <td>"API keys"</td>
                    <td>
                        "The owner and admins see each key's ID. Its secret is shown once, to whoever issued it."
                    </td>
                </tr>
                <tr>
                    <td>"Your MCP client connections"</td>
                    <td>
                        "You alone. Anyone with audit access sees each successful tool call in the log, with the client's ID and name."
                    </td>
                </tr>
                <tr>
                    <td>"Your conversations with the assistant"</td>
                    <td>
                        "You alone, while you are a member. The embeddings provider receives your question and the guides it indexes. The chat provider receives your question, recent completed messages, relevant passages, the workspace name and your role ("
                        <a href=(links::doc(cx, "assistant"))>"Assistant"</a>
                        ")."
                    </td>
                </tr>
            </tbody>
        </table>
        <p>
            "When someone leaves a workspace or is removed, the API keys they issued end ("
            <a href=(links::doc(cx, "members"))>"Members and roles"</a>
            "). A server keeps what a workspace holds in its database, so whoever runs the server can read it. To keep that with you, run the server yourself ("
            <a href=(links::doc(cx, "self-hosting"))>"Self-hosting"</a>
            ")."
        </p>
        <h2>"Deleting it"</h2>
        <p>
            "Its owner deletes a workspace under its Settings, by typing delete followed by its name to confirm, or from a signed-in device through the API. Deletion removes its invitations, API keys and audit log, and its other members lose access; a read-only workspace can still be deleted. Your default workspace has no such button: it ends when you delete your account, as every workspace you own does. See "
            <a href=(links::doc(cx, "account"))>"Your account"</a>
            " for those confirmation steps."
        </p>
    }
    .boxed()
}

pub(super) fn members(cx: &Cx) -> BoxView<'_> {
    view! {
        <table>
            <thead>
                <tr>
                    <th>"Role"</th>
                    <th>"What it may do"</th>
                </tr>
            </thead>
            <tbody>
                <tr>
                    <td>"Owner"</td>
                    <td>
                        "The creator has admin powers and can delete the workspace. Their default workspace goes only with their account. Ownership gives no access to another person's private records."
                    </td>
                </tr>
                <tr>
                    <td>"Admin"</td>
                    <td>
                        "Manages invitations and roles, manages API keys and can rename the workspace. Can read and export the audit log where included. Only the owner can delete the workspace."
                    </td>
                </tr>
                <tr>
                    <td>"Member"</td>
                    <td>
                        "Sees its members, but not its audit log, API keys, open invitations or Settings. Can leave."
                    </td>
                </tr>
            </tbody>
        </table>
        <h2>"Finding someone"</h2>
        <p>
            "The Members page lists the owner first, then admins, then members, each by name. It shows the first 100 people, and says how many there are when that is not everyone. Search by name or email address to find anyone else. A change made from a search comes back to it."
        </p>
        <h2>"Inviting people"</h2>
        <p>
            "On the Members page, an owner or admin chooses Invite member and, in the panel that opens, invites someone as an admin or a member. Give a plain email address, without a name or angle brackets, and Telmoni mails them the link (when mail is set up), and the invitation also waits under their Settings → Notifications once they sign in with that address. Leave it blank to share the link yourself. Anyone signed in who has an open invitation link can use it, including a link sent by email. Joining opens to them what their role allows (the table above). A confirmation replaces the invitation form and shows the link once, and says whether the mail went, didn't, or may not have; choose Done to return to Members. The link works once, for a week; open invitations are listed under Pending invitations, and can be revoked. When processing an invitation, Telmoni deletes invitations accepted or expired more than a week ago, including their addresses. The audit entry for an addressed invitation still contains the recipient address and role."
        </p>
        <p>
            "Each sender can create 20 invitations in a rolling hour. Across all senders, an address can receive three invitations in 24 hours; capitals, a +tag (name+tag@example.com) and the dots in a Gmail address count as the same address. Revoking an invitation or deleting a sender's account does not reset these limits; a failed email attempt still counts. If you submit your form again within 24 hours, it counts once and sends at most one invitation. Each sender's forms are independent."
        </p>
        <h2>"Changing roles, and leaving"</h2>
        <p>
            "An owner or admin changes the role of, and removes, anyone but the owner and themselves. A read-only workspace can still lower an admin to member. Anyone but the owner can leave. Removing and leaving ask first. Open invitations created by someone who leaves, is removed, or loses their admin role are revoked. So are the API keys they issued. To remove someone who already joined, remove their membership."
        </p>
    }
    .boxed()
}

pub(super) fn audit_log(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "Where access is included, owners and admins can read and export events from the Audit log page. Members do not. Each line names the person as they were at the time, so it reads the same after a rename or a departure."
        </p>
        <h2>"What is recorded"</h2>
        <p>
            "A name is the one the person chose, else the one their provider gave, else their email address. The actor ID shown with each name identifies the account; it is also included in CSV exports. A declined invitation is recorded under the address it was sent to, with no actor ID: someone who never joined is not named. When an account is deleted, its ID is removed from retained events and its recorded name remains."
        </p>
        <ul>
            <li>"The workspace: created, owner membership created, renamed."</li>
            <li>
                "Members: invited, joined, role changed, removed, left, deleted their account; invitations revoked or declined."
            </li>
            <li>
                "API keys: issued or revoked, by the key's ID, including those revoked when their issuer leaves or is demoted."
            </li>
            <li>
                "Each successful MCP tool call names the member, the registered client and its ID."
            </li>
        </ul>
        <h2>"Exporting it"</h2>
        <p>
            "The page shows up to 500 events, newest first. Export CSV downloads every event of the workspace, in the same order. Deleting a workspace deletes its audit log."
        </p>
        <h2>"When access is restricted"</h2>
        <p>
            "The Audit log page explains any restriction on reading the log. Events continue to be recorded while reading is restricted."
        </p>
    }
    .boxed()
}

pub(super) fn account(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "Settings, in the account menu, holds what is yours rather than a workspace's."
        </p>
        <h2>"Account"</h2>
        <p>
            "Choose your display name and your home workspace, the one a sign-in opens in. A display name needs at least one visible character. Clearing the name uses your provider's name. If the provider supplies no name with visible content, your email is shown. To update the email shown here, change it with your identity provider and sign in again."
        </p>
        <h2>"Notifications"</h2>
        <p>
            "A dot on your account icon means you have pending invitations or unread role changes. Open your account menu at the bottom of the sidebar to see the total and the five most recent items. Both update while the page is open. Choose Notifications to see all items, answer invitations or dismiss role changes."
        </p>
        <h2>"Preferences"</h2>
        <p>
            "Open Appearance in the console account menu or the docs Site menu to choose System, Light or Dark and rounded or sharp corners. You can also use the switches at the bottom of the public pages and guides. Your browser remembers these choices for both the site and the console. If you use a self-hosted console on a separate domain, it keeps its own choices. In Settings → Preferences you can also turn single-letter shortcuts on or off and display times in your own time zone or in UTC."
        </p>
        <h2>"Keyboard shortcuts"</h2>
        <table>
            <tbody>
                <tr>
                    <td>
                        <kbd>"⌘K"</kbd>
                        " / "
                        <kbd>"Ctrl K"</kbd>
                    </td>
                    <td>"Search workspaces and pages"</td>
                </tr>
                <tr>
                    <td>
                        <kbd>"⌘J"</kbd>
                        " / "
                        <kbd>"Ctrl J"</kbd>
                    </td>
                    <td>"Open or close the assistant"</td>
                </tr>
                <tr>
                    <td>
                        <kbd>"⌘⇧K"</kbd>
                        " / "
                        <kbd>"Ctrl ⇧K"</kbd>
                    </td>
                    <td>"The account menu"</td>
                </tr>
                <tr>
                    <td><kbd>"?"</kbd></td>
                    <td>"Every shortcut"</td>
                </tr>
                <tr>
                    <td>
                        <kbd>"g"</kbd>
                        " then a key"
                    </td>
                    <td>
                        "A row of the sidebar: its key, a letter or for Preferences and Settings a comma, is shown beside its name under the pointer"
                    </td>
                </tr>
                <tr>
                    <td><kbd>"Esc"</kbd></td>
                    <td>"Close a menu, a panel or the assistant"</td>
                </tr>
            </tbody>
        </table>
        <h2>"Privacy"</h2>
        <p>
            "Privacy lists your browsers and devices ("
            <a href=(links::doc(cx, "connect"))>"API"</a>
            "). Each row shows the device, its approximate location, sign-in time and recent activity. Your current browser is marked. A device’s name and the start of its ID match the Devices page. Activity is recorded at most once a minute and displayed in minutes, hours or days. The location is a rough place name that the proxy in front of the server reports for the network a session signed in through, kept as it was then; a dash (—) means no location was available. Sign out, in a session's … menu, ends it; on the one you are using, it signs this browser out. Sign out of all devices ends every Telmoni session, this browser's too, and signs you out. Ending a session also refuses any device sign-in you approved that has not happened yet. Local sessions end immediately. Providers that support remote revocation are contacted afterwards; if that fails, a notice asks you to sign out at the provider too."
        </p>
        <p>
            "Connected MCP clients lists each client you let into one of your workspaces ("
            <a href=(links::doc(cx, "mcp"))>"MCP clients"</a>
            "): its name, as the client gave it, the workspace, and when it connected and was last used. Revoke, in its … menu, ends its access. Signing out of all devices leaves these connections in place."
        </p>
        <p>
            "Deleting your account permanently deletes every workspace you own, your default one included, and removes your memberships elsewhere. In Privacy, type delete followed by each workspace's name, one box per workspace. Match the capitalization shown. Leading, trailing and repeated whitespace are ignored. If you own none, type delete. If you gain another workspace after opening the page, reload it to confirm the new name. Where the server sends mail and your provider verified your email address, Email me a code first: it mails a 6-digit code that works for 15 minutes, and Delete account asks for it. You can request a new code after one minute. Ten wrong codes block requests and checks for the rest of the 24-hour window. If your server requires a code for every account, you need a verified address to delete yours. If deletion is refused, the page explains why. After deletion, your browser goes through provider logout if supported."
        </p>
    }
    .boxed()
}

pub(super) fn self_hosting(cx: &Cx) -> BoxView<'_> {
    view! {
        <p>
            "The Docker image, the Helm chart and .env.example set DISABLE_WEBSITE=true, so / opens the console. Set it to false to serve the home page at / and the guides for your version at /docs, even offline. Open Docs from the home page header or footer, or from the console account menu. Sign in opens your provider directly. Sign up is beside it only when your provider has a sign-up screen and AUTH_DISABLE_SIGNUP isn't true. Otherwise, add people at your provider. Once you're signed in, Console takes the place of Sign in on the home page and opens your workspace."
        </p>
        <p>
            "The server repository includes the public website and guides in crates/docs. From the root of the "
            <code>"telmoni-server"</code>
            " checkout, install the build tools listed in the README. Copy .env.example to .env, set DISABLE_WEBSITE to false and run "
            <code>"cargo xtask dev"</code>
            " to serve the website and console together at http://127.0.0.1:3000. To work on the site alone without a database, run "
            <code>"cargo xtask docs dev"</code>
            "."
        </p>
        <p>
            "For a release build, run "
            <code>
                "topcoat asset bundle --release --package telmoni-server --bin telmoni-server"
            </code>
            " and keep target/release/assets beside the telmoni-server executable. Use Postgres 17 or later with pgvector. The core migration always installs the vector extension, which the assistant uses. If an upgrade, restore or custom grant gave PUBLIC the CREATE privilege on the public schema, run REVOKE CREATE ON SCHEMA public FROM PUBLIC."
        </p>
        <p>
            "Applying the schema is its own step. Run "
            <code>"telmoni-server migrate"</code>
            " before the first start and before starting a new version: it signs in as the tables' owner, applies the migrations and exits, and running it again changes nothing. It needs only DATABASE_URL and the logging settings. The server itself never migrates and never signs in as the owner: it refuses to start on a database that does not hold its version's schema, and says to migrate."
        </p>
        <p>
            "Both read their settings from the environment, where an optional .env in the working directory fills in any left unset. The assistant's settings are on the "
            <a href=(links::doc(cx, "assistant"))>"Assistant"</a>
            " page, the logging settings under Logs, and the others here:"
        </p>
        <table>
            <tbody>
                <tr>
                    <td><code>"DATABASE_URL"</code></td>
                    <td>
                        "Postgres, as the tables' owner. Read by "
                        <code>"telmoni-server migrate"</code>
                        " alone: leave it out of the serving environment."
                    </td>
                </tr>
                <tr>
                    <td><code>"APP_DATABASE_URL"</code></td>
                    <td>
                        "Postgres, as "
                        <code>"telmoni_app"</code>
                        " for runtime queries under row-level security, in the same database the migration ran on. Give the runtime login no table ownership, superuser, BYPASSRLS or membership in the migration owner role. At startup the server checks for superuser access, BYPASSRLS and membership in the role that owns the persons table."
                    </td>
                </tr>
                <tr>
                    <td><code>"APP_DATABASE_MAX_CONNECTIONS"</code></td>
                    <td>
                        "The most connections the core's application pool opens on each server, 1 to 1000; 10 if unset."
                    </td>
                </tr>
                <tr>
                    <td>
                        <code>"OIDC_ISSUER"</code>
                        ", "
                        <code>"OIDC_CLIENT_ID"</code>
                        ", "
                        <code>"OIDC_CLIENT_SECRET"</code>
                        ", "
                        <code>"OIDC_REDIRECT_URL"</code>
                    </td>
                    <td>
                        "Set all four values to enable sign-in. Leaving all four unset disables sign-in. A partial configuration stops startup. The provider must support discovery and return email and email_verified=true in the ID token. Sign up appears only if the discovery document's prompt_values_supported lists create. The discovery document, signing key set and token response must each fit within 1 MiB. Use HTTPS for the issuer, provider endpoints and redirect. Local development may use loopback HTTP. Register "
                        <code>"{PUBLIC_URL}/auth/callback"</code>
                        " with the provider. Startup checks the redirect's scheme, host and port against the app's PUBLIC_URL. Signing out ends only Telmoni's session."
                    </td>
                </tr>
                <tr>
                    <td><code>"OIDC_PKCE"</code></td>
                    <td>
                        <code>"true"</code>
                        " (the default) sends a PKCE challenge with each sign-in; "
                        <code>"false"</code>
                        " only for a provider that refuses one."
                    </td>
                </tr>
                <tr>
                    <td><code>"OIDC_CLIENT_AUTH"</code></td>
                    <td>
                        "How the client secret reaches the provider: "
                        <code>"basic"</code>
                        " (the default, an Authorization header) or "
                        <code>"post"</code>
                        " (in the form)."
                    </td>
                </tr>
                <tr>
                    <td><code>"AUTH_DISABLE_SIGNUP"</code></td>
                    <td>
                        <code>"true"</code>
                        " removes Sign up and lets in only people who have signed in before or hold an invitation to their address; "
                        <code>"false"</code>
                        " (the default when unset) lets anyone the provider vouches for sign up. An empty value stops startup. It closes account sign-ups only. Workspace sign-ups, whether a first visit makes a default workspace and whether New workspace makes another, are a switch of their own in the database: open while the newest row in "
                        <code>"feature_flags"</code>
                        " is enabled, or while there is none. As the role that owns the tables, "
                        <code>
                            "INSERT INTO feature_flags (key, enabled) VALUES ('signup', false)"
                        </code>
                        " closes them, and a newer row with "
                        <code>"true"</code>
                        " opens them again."
                    </td>
                </tr>
                <tr>
                    <td><code>"PUBLIC_URL"</code></td>
                    <td>
                        "Set this to the HTTPS address people visit through the proxy or tunnel. Telmoni uses it for invitation links and secure cookies. Required unless "
                        <code>"HOST"</code>
                        " is a loopback address, when it defaults to the address served."
                    </td>
                </tr>
                <tr>
                    <td><code>"DISABLE_WEBSITE"</code></td>
                    <td>
                        <code>"true"</code>
                        ", which the Docker image, the Helm chart and .env.example set, turns off the home page and these guides, and / opens the console instead; "
                        <code>"false"</code>
                        ", or no setting at all, serves them. With them off, the assistant still answers from its guides and links to them on the public site."
                    </td>
                </tr>
                <tr>
                    <td><code>"AGENT_DOCS_FILE"</code></td>
                    <td>
                        "Optional path to a local file that replaces the bundled guides. This affects only the assistant. Leave AGENT_MODEL_PROVIDER unset to disable new assistant questions. See the "
                        <a href=(links::doc(cx, "assistant"))>"Assistant guide"</a>
                        " for the file format."
                    </td>
                </tr>
                <tr>
                    <td><code>"TRUSTED_PROXY_HOPS"</code></td>
                    <td>
                        "How many addresses the proxies in front of Telmoni add to "
                        <code>"X-Forwarded-For"</code>
                        ", usually one for each proxy, from 0 (the default) to 99. A positive count assumes every request passed through that chain. Restrict the HTTP listener to those proxies and have the edge replace client-supplied forwarding headers. At zero, visitors behind one proxy share its sign-in allowance. All servers using the same database share the limits. In a rolling minute a network can start 60 browser sign-ins or sign-ups combined, return 30 sign-in codes and start 60 device sign-ins. An IPv6 /64 counts as one network. The counters store times and a bucket number. They never store the address. Different networks can share a bucket."
                    </td>
                </tr>
                <tr>
                    <td><code>"LOCATION_HEADERS"</code></td>
                    <td>
                        "Up to five request headers, separated by commas, most specific first, in which the proxies in front put a place name for where a request comes from; Privacy shows them, joined, as where a session signed in. Used only when "
                        <code>"TRUSTED_PROXY_HOPS"</code>
                        " is above 0. Configure place names such as city and country. An IP or identity header would store that value as the location. Have the proxy overwrite or strip client-supplied location headers. Duplicate headers and place names with no visible content are ignored. Leaving this setting unset stores no location."
                    </td>
                </tr>
                <tr>
                    <td>
                        <code>"HOST"</code>
                        ", "
                        <code>"PORT"</code>
                    </td>
                    <td>
                        "Where it listens; "
                        <code>"127.0.0.1:3000"</code>
                        " by default."
                    </td>
                </tr>
                <tr>
                    <td>
                        <code>"SMTP_URL"</code>
                        ", "
                        <code>"MAIL_FROM"</code>
                    </td>
                    <td>
                        "SMTP mail for invitations and account deletion codes ("
                        <code>"smtp://host:587?tls=required"</code>
                        ", "
                        <code>"smtps://user:pass@host"</code>
                        "). The host is a name or an IPv4 address. A username requires a password. Omit both for anonymous mail. Remote SMTP requires encryption. Only loopback allows plaintext. A send has ten seconds; one that takes longer is shown as possibly not delivered. MAIL_FROM, read only with SMTP_URL, is the sender: a mailbox such as Telmoni <noreply@example.com>, and Telmoni <noreply@localhost> when unset. A value that is not a mailbox stops startup. Without a mail transport, invitations are links to pass on."
                    </td>
                </tr>
            </tbody>
        </table>
        <p>
            "Libraries read a few variables of their own. HTTPS_PROXY or ALL_PROXY selects a proxy for HTTPS model endpoints and HTTPS issuers. NO_PROXY lists exceptions. Lowercase spellings are recognized. Setting REQUEST_METHOD disables this proxy lookup. A loopback HTTP issuer or model endpoint uses a direct connection. Postgres's PG variables (PGSSLMODE and the like) fill in what the database URLs leave out. TOKIO_WORKER_THREADS sets how many threads serve requests. RUST_LIB_BACKTRACE or RUST_BACKTRACE controls panic backtraces. Telmoni ignores the RUST_LOG filter."
        </p>
        <p>
            "Invitation URLs contain a bearer token. Keep invitation paths, authentication callback queries, and cookie and authorization headers out of proxy logs. At the HTTPS proxy, set Cache-Control to no-store, Referrer-Policy to no-referrer, and Content-Security-Policy to frame-ancestors 'none' on every /invite/ response, including errors returned before the application handles the request."
        </p>
        <h2>"Check server health"</h2>
        <p>
            "The Helm chart checks the TCP listener for liveness and "
            <code>"/robots.txt"</code>
            " for readiness so public pages stay available during a database outage. If all traffic requires a writable database, set "
            <code>"server.readinessPath"</code>
            " to "
            <code>"/readyz"</code>
            ". A shared outage or exhausted connection pools can then take every pod out of service. Restrict the path at your ingress."
        </p>
        <p>
            <code>"GET /readyz"</code>
            " needs no sign-in. The server shares one check among concurrent probes and reuses the result for one second. The HTTP response has no body and forbids caching. A 204 means the app completed a database transaction with read-only mode off within one second. A 503 means the check failed. Neither probe checks external providers."
        </p>
        <p>
            "Readiness events appear only when something calls "
            <code>"/readyz"</code>
            ". On a transition to a timeout or read-only database, "
            <code>"server.not_ready"</code>
            " gives the reason. Check pool capacity, connectivity and whether the server is connected to a replica. Database errors appear as "
            <code>"database.failed"</code>
            ". A successful probe after a failure logs "
            <code>"server.ready"</code>
            "."
        </p>
        <p>
            "At INFO, look for these events on each server about once a minute. For a diagnostic report, collect their timestamps and counts. Leave out request bodies, connection strings and credentials."
        </p>
        <ul>
            <li>
                <code>"server.health"</code>
                " reports "
                <code>"database_bytes"</code>
                " for the whole PostgreSQL database. If "
                <code>"size_available"</code>
                " is false, check whether telmoni_app has CONNECT on that database. Check free disk space on the database host separately. A "
                <code>"server.health_timeout"</code>
                " warning means PostgreSQL cancelled the sampling query or the two-second check timed out. Check for "
                <code>"database.failed"</code>
                " if samples stop."
            </li>
            <li>
                "Compare "
                <code>"assistant_slots_in_use"</code>
                " with "
                <code>"assistant_slots_limit"</code>
                " in the same event. These counts cover all servers sharing the database. A lost worker can still hold a reservation until its deadline."
            </li>
            <li>
                <code>"assistant.pruned"</code>
                " reports the cleanup round and duration in milliseconds, even when the assistant is disabled. "
                <code>"assistant.prune_slow"</code>
                " means the same round is still running after a minute. After "
                <code>"assistant.prune_failed"</code>
                ", cleanup retries in a minute. Look for the next successful round."
            </li>
        </ul>
        <p>
            "With "
            <code>"TELMONI_LOG_FORMAT=json"</code>
            ", run this on one server's saved log. The report includes health events and the times of database failures across the server. Share the filtered output and keep the original log private."
        </p>
        <pre>
            <code>
                "jq -c '\n  {timestamp, event} + (\n    if .event == \"server.health\" then\n      {database_bytes, size_available, assistant_slots_in_use, assistant_slots_limit}\n    elif .event == \"server.not_ready\" then {reason}\n    elif .event == \"assistant.pruned\" then {round, duration_ms}\n    elif .event == \"assistant.prune_slow\" or .event == \"assistant.prune_failed\" then {round}\n    elif .event == \"server.ready\" or .event == \"server.health_timeout\"\n      or .event == \"database.failed\" then {}\n    else empty end\n  ) | with_entries(select(.value != null))\n' server.jsonl"
            </code>
        </pre>
        <h2>"Logs"</h2>
        <p>
            "Telmoni logs to standard output, one event per line: INFO and above, as text, unless told otherwise. The host collects and stores the output. Three settings are read at start-up; a change takes a restart."
        </p>
        <table>
            <tbody>
                <tr>
                    <td><code>"TELMONI_LOG_LEVEL"</code></td>
                    <td>
                        "Standard output's level: "
                        <code>"trace"</code>
                        ", "
                        <code>"debug"</code>
                        ", "
                        <code>"info"</code>
                        " (the default), "
                        <code>"warn"</code>
                        ", "
                        <code>"error"</code>
                        " or "
                        <code>"off"</code>
                        ". A level takes itself and everything more severe. A process failure is an ERROR with the event "
                        <code>"process.failed"</code>
                        " and a failing exit status."
                    </td>
                </tr>
                <tr>
                    <td><code>"TELMONI_LOG_FORMAT"</code></td>
                    <td>
                        <code>"text"</code>
                        " (the default) or "
                        <code>"json"</code>
                        ", one object a line. Text on a terminal is coloured unless "
                        <code>"NO_COLOR"</code>
                        " is set."
                    </td>
                </tr>
                <tr>
                    <td><code>"TELMONI_LOG_COMPONENT_LEVELS"</code></td>
                    <td>
                        "A threshold for each component, applied alongside "
                        <code>"TELMONI_LOG_LEVEL"</code>
                        ": an event must pass both, so a rule opens a component only as far as that level. Telmoni's own components start at TRACE; libraries start at INFO. With "
                        <code>"TELMONI_LOG_LEVEL=debug"</code>
                        ", "
                        <code>"telmoni*=info,telmoni_auth=debug,sqlx=debug"</code>
                        " quiets Telmoni to INFO but for accounts and workspaces, and opens each SQL statement. A name covers its modules ("
                        <code>"telmoni_auth::store"</code>
                        "); "
                        <code>"name*"</code>
                        " covers every name starting so, and "
                        <code>"*"</code>
                        " everything else. The most specific wins. Component names need no registration."
                    </td>
                </tr>
            </tbody>
        </table>
        <p>
            "Each log line names the component that wrote it. Use "
            <code>"telmoni_server::request_log"</code>
            " for request logs, requests from API and MCP clients included, "
            <code>"telmoni_server"</code>
            " for startup, migrations and shutdown, "
            <code>"telmoni_log"</code>
            " for logging setup and the process's last line, including a fatal startup error, "
            <code>"telmoni_console"</code>
            " for browser pages, "
            <code>"telmoni_auth"</code>
            " for accounts and workspaces, "
            <code>"telmoni_agent"</code>
            " for the assistant, "
            <code>"telmoni_oidc"</code>
            " for the identity provider, "
            <code>"telmoni_security"</code>
            " for sign-ins and their refusals, sessions, roles, invitations taken, members leaving or removed, MCP clients registered, approved, connected or revoked, and workspaces and accounts deleted, "
            <code>"sqlx::query"</code>
            " for each SQL statement (at DEBUG). The API routes and the MCP endpoint are the components "
            <code>"telmoni_api"</code>
            " and "
            <code>"telmoni_mcp"</code>
            ", which write no lines of their own yet: their requests are in the request log, and their sign-ins and client events under "
            <code>"telmoni_security"</code>
            ". Unknown TELMONI_LOG_ settings produce a startup warning. Invalid values for the supported logging settings stop startup."
        </p>
        <p>"Debugging one component while the others stay at INFO:"</p>
        <pre>
            <code>
                "TELMONI_LOG_LEVEL=debug\nTELMONI_LOG_COMPONENT_LEVELS=telmoni*=info,telmoni_auth=debug"
            </code>
        </pre>
        <p>
            "In production, "
            <code>"TELMONI_LOG_FORMAT=json"</code>
            " suits a log collector. The host manages storage, rotation and retention. Raise the level for an incident, restart, and restore it afterwards: DEBUG and TRACE produce more detail."
        </p>
        <p>
            "Logs redact the values of fields named like a password, token, secret, authorization, cookie, API key, credential, private key, session id, email address, verifier or signature, and of an event's field named host; anything shaped like a key, a bearer token, a signed token, an email address, or a URL's credentials, query, fragment or token-like path segment; and line breaks and control characters, which are escaped. A request is logged by its route, never its path or query. Each response carries an "
            <code>"x-request-id"</code>
            ", and every line logged while serving it carries the same "
            <code>"request_id"</code>
            " (a cross-site form refused before routing gets neither)."
        </p>
        <p>
            "Sensitive fields are redacted even when they hold numbers or flags; integer counts in fields whose names end in tokens remain visible. Panics and process failures use the same redaction and fall back to standard error when filtered out. Redaction is a safety net: never deliberately log credentials or personal data."
        </p>
        <p>
            "A JSON line holds "
            <code>"timestamp"</code>
            " (UTC), "
            <code>"level"</code>
            ", "
            <code>"component"</code>
            ", "
            <code>"message"</code>
            ", the event's own fields ("
            <code>"event"</code>
            " names it), its request's ("
            <code>"request_id"</code>
            ", "
            <code>"method"</code>
            ", "
            <code>"route"</code>
            ", and "
            <code>"trace_id"</code>
            " from a "
            <code>"traceparent"</code>
            " header), "
            <code>"span"</code>
            " (the operation it was in), and "
            <code>"service"</code>
            ", "
            <code>"version"</code>
            " and "
            <code>"host"</code>
            " (the "
            <code>"HOSTNAME"</code>
            " a container platform sets; left out when it is unset). The audit log is kept in the database: no logging setting turns it off."
        </p>
    }
    .boxed()
}
