//! `/docs/{article}`: one page of the docs, by its slug in `PAGES`.

use telmoni_auth::service::{DELETION_WORD, DEVICE_CLAIM_WINDOW};
use topcoat::{
    Result,
    context::{Cx, context},
    metadata::Metadata,
    router::{error::not_found, module_param, page},
    view::{View, view},
};

use super::{DocPage, PAGES};
use crate::{guard::auth, links};

module_param!(pub article);

/// The article `slug` names; the docs' own page has no slug.
fn article_page(slug: &str) -> Option<&'static DocPage> {
    PAGES.iter().find(|p| !p.slug.is_empty() && p.slug == slug)
}

fn title() -> Metadata {
    Metadata::from_fn(async |cx| {
        let slug = article(cx);
        Ok(match article_page(slug) {
            Some(doc) => Metadata::new()
                .title(format!("{} · Docs · Telmoni", doc.title))
                .description(doc.summary),
            None => Metadata::new(),
        })
    })
}

#[page(with(title()))]
pub async fn page(cx: &Cx) -> Result<impl View> {
    content(cx, article(cx))
}

pub(super) fn content(cx: &Cx, slug: &str) -> Result<impl View> {
    if article_page(slug).is_none() {
        return Err(not_found().into());
    }
    let agent = context::<telmoni_agent::Agent>(cx);
    Ok(view! {
        match slug {
            "assistant" => {
                <h1 class="text-2xl">"Assistant"</h1>
                <p>
                    "Open the assistant from the button beside search in the console's header, or with ⌘J (Ctrl J), to ask about Telmoni. Its window floats over the page you are on and asks about that page's workspace; on your own settings pages it asks you to open a workspace first. It searches the documentation and lists the sources behind its response, which open in a new tab. It knows the current workspace's name and your role in it. Its answers draw on the documentation and your conversation."
                </p>
                <p>
                    "The window stays open as you move between pages. Drag it by its title bar, size it from any edge or corner, or use Full size (or double-click the title bar) to fill the screen; it opens where you left it. On a small screen it fills the screen. Minimize closes it, as Escape does from inside it. Enter sends a question, and Shift+Enter starts a new line. If a question is refused, the window keeps your text and shows the reason."
                </p>
                <h2>"Conversations and background responses"</h2>
                <p>
                    "Conversations are private to you and the workspace you asked from. Conversation history lists them, and New conversation starts another. A response keeps running when you close the window, navigate away or close the tab; open its conversation from the history to see it. Stop response cancels it; Delete conversation, in the history, removes it and stops its response. A failed response is marked as incomplete, and is not reused as context for another answer."
                </p>
                <h2>"Privacy and limits"</h2>
                <p>
                    if agent.enabled() {
                        "This installation allows "
                        (agent.questions_per_hour())
                        " questions per person in a rolling hour, across workspaces. "
                        if let Some(cap) = agent.questions_per_day() {
                            "Everyone together may ask "
                            (cap)
                            " questions in a rolling day."
                        } else {
                            "There is no installation-wide daily question cap."
                        }
                    } else {
                        "New assistant questions are disabled on this installation."
                    }
                </p>
                <p>
                    "The embeddings provider receives your question to find relevant passages. It also receives documentation passages when they need indexing. The chat provider receives your question, recent completed messages, the workspace's name, your role in it and the retrieved passages. The installation can use different providers for these two requests. Check the sources before relying on an answer. Responses stop when your session expires, you are no longer in the workspace, or it becomes read-only, and a read-only workspace takes no new questions; its conversations stay readable and deletable. Deleting the workspace or your account erases the associated history; leaving or being removed makes your conversations there unavailable."
                </p>
                <p>
                    "History expires after "
                    (telmoni_agent::HISTORY_DAYS)
                    " days without a new question. Resending the same form reopens its existing conversation, even when every response slot is busy. This uses no extra allowance. A form is the same only with the same question, in the same conversation or in none; a changed copy is refused. Expired or deleted history stays closed. A form that was never answered can be sent for "
                    (telmoni_agent::FORM_DAYS)
                    " days; after that, reload the page before asking. Cleanup continues while the assistant is disabled. One response per person can run at once, and "
                    (telmoni_agent::SLOTS)
                    " in all across this installation. Stopping a response or deleting its conversation frees its place when the worker stops. If a server exits unexpectedly or you delete your account, each reserved place becomes available at its deadline. The hourly question limit applies across workspaces. Deleting history does not reset it. A question holds at most "
                    (telmoni_agent::QUESTION_MAX_CHARS)
                    " characters, and a response can run for at most "
                    (telmoni_agent::TURN_TIMEOUT.as_secs() / 60)
                    " minutes. Once a response times out, choosing Stop leaves it marked failed. A response still running when the server stops is marked failed; if the server stops without warning, once its time is up. Reconnecting never resubmits your question."
                </p>
                <h2>"Self-hosting"</h2>
                <p>
                    "Set AGENT_MODEL_PROVIDER to openai (Chat Completions) or anthropic, plus AGENT_MODEL_URL and AGENT_MODEL. Set EMBEDDINGS_URL and EMBEDDINGS_MODEL to an embedding endpoint returning "
                    (telmoni_agent::DIMENSIONS)
                    " values. Set API keys in AGENT_MODEL_API_KEY and EMBEDDINGS_API_KEY. Startup checks that each configured key can be sent in an HTTP header. Endpoints require HTTPS; a local model may use HTTP on loopback. For the Anthropic protocol, use the base URL without /v1; compatible chat and embedding endpoints use their /v1 base."
                </p>
                <p>
                    "AGENT_MAX_TOKENS defaults to "
                    (telmoni_agent::DEFAULT_MAX_TOKENS)
                    ", at most "
                    (telmoni_agent::MAX_TOKENS)
                    ", and AGENT_QUESTIONS_PER_HOUR to "
                    (telmoni_agent::DEFAULT_QUESTIONS_PER_HOUR)
                    ", at most 1000. AGENT_QUESTIONS_PER_DAY, at most 1,000,000, optionally caps the questions everyone together may ask in a rolling day, which bounds what the model costs; unset, there is no cap. AGENT_REASONING_EFFORT optionally sets the compatible chat protocol's reasoning effort: none, minimal, low, medium, high or xhigh. Leave it unset for models without reasoning support, and with anthropic, where it stops startup. Startup requires keys for api.openai.com and api.anthropic.com. For other endpoints, supply any keys the provider requires. Set EMBEDDINGS_REQUEST_DIMENSIONS to true (false when unset) to ask the embedding provider explicitly for "
                    (telmoni_agent::DIMENSIONS)
                    " values when needed. The database needs pgvector, supplied by the development Postgres image. Documentation is exported at /llms-full.txt from the same pages you read, and changed passages are embedded on the next question. The index accepts up to 1,000 passages and 16 MiB of documentation, including the title and URL on each passage. Removing AGENT_MODEL_PROVIDER disables new questions while saved conversations remain readable and deletable."
                </p>
            }
            "sign-in" => {
                <h1 class="text-2xl">"Signing in"</h1>
                <p>
                    "Telmoni has no passwords of its own. You sign in through the identity provider the Telmoni you use is set up with: on a self-hosted one, the OpenID Connect provider its administrator chose (Google, Okta, Keycloak and the like)."
                </p>
                <h2>"Your first sign-in"</h2>
                <p>
                    "Your first sign-in creates your account; there is no separate sign-up form. \"Sign up\" opens the provider on its sign-up screen where it has one, and on its sign-in screen otherwise. The name and email the provider gives are the ones Telmoni shows, until you choose a name of your own ("
                    <a href=(links::doc(cx, "account"))>"Your account"</a>
                    ")."
                </p>
                <p>
                    "Your provider must share a verified email address. When workspace sign-ups are open, your first visit to the console creates your default workspace, whether or not you were invited to another. Its name comes from the part of your email before @, up to any +tag. Telmoni uses \"Untitled workspace\" if the resulting name has no visible characters or contains a disallowed word. It starts with you as owner; rename it whenever you like. When workspace sign-ups are closed, your account and invitations remain available."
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
                    "Sign out from the account menu (the person icon in the header). A link to "
                    <code>(links::logout(cx))</code>
                    " asks first, so a link elsewhere cannot sign you out. Signing out ends your Telmoni session; some identity providers end their own with it. Where yours does not, its single sign-on may let you back in without asking again. To end your sessions in other browsers, see "
                    <a href=(links::doc(cx, "account"))>"Your account"</a>
                    "."
                </p>
            }
            "cli" => {
                <h1 class="text-2xl">"CLI"</h1>
                <p>
                    "The Telmoni CLI runs a chat in your terminal or in an editor that speaks the Agent Client Protocol (ACP) with the coding agents on your machine, using their existing sign-ins. Sign in to Telmoni when you want to list your workspaces."
                </p>
                <p>
                    "Clone the "
                    <a href=(links::REPO_URL)>"telmoni repository"</a>
                    ", then run "
                    <code>"cargo install --locked --path ."</code>
                    " from that folder."
                </p>
                <h2>"Start a terminal chat"</h2>
                <p>
                    "Run "
                    <code>"telmoni agent registry"</code>
                    " to list the agents in the public ACP registry, and "
                    <code>"telmoni agent install <ID>"</code>
                    " to install one and add it; Telmoni checks a downloaded build against the registry's checksum, or installs an npm package with npm. To use an agent already on your machine, run "
                    <code>"telmoni agent scan"</code>
                    " and add it with "
                    <code>"telmoni agent add <ID>"</code>
                    ", using its ID from the scan. In your project folder, run "
                    <code>"telmoni chat"</code>
                    ". To bring another agent into the conversation, start your next message with a slash followed by its name."
                </p>
                <p>
                    "The first time an agent joins a chat, you are shown what it will be sent to catch up, and nothing is sent without your yes. "
                    <code>"telmoni resume"</code>
                    " lists the chats held in the current folder, and "
                    <code>"telmoni resume <CHAT>"</code>
                    " reopens one from the folder where it started. "
                    <code>"telmoni forget <CHAT>"</code>
                    " deletes a chat's record, its snapshots of your files and its runs' copies. Chats are kept on your machine."
                </p>
                <h2>"Use one thread in an editor"</h2>
                <p>
                    "After adding your agents, add a custom agent server in an ACP v1 editor that provides a picker for session configuration options. Give it the absolute path to your Telmoni binary as its command and "
                    <code>"acp"</code>
                    " as its only argument. Start a Telmoni thread in one project folder. Leave additional folders, a custom system prompt and initial configuration options unset. Use stdio for any MCP servers. Its model picker lets you switch models and agents. When you choose another agent, review the handover and approve it or keep your current agent."
                </p>
                <h2>"Commands in a chat"</h2>
                <p>
                    "Type "
                    <code>"/help"</code>
                    " at the chat's prompt to list its commands and keys. At an interactive terminal, typing "
                    <code>"/"</code>
                    " lists what a line can start with, and Tab writes the next name listed. Ctrl-C stops the agent's turn; pressed again, or with no turn going and no checker looking, it ends the chat. While the chat starts an agent you move it to, or sets the model of another agent in it, Ctrl-C stops only that, and the chat goes on."
                </p>
                <table>
                    <tbody>
                        <tr>
                            <td><code>"/<name> <message>"</code></td>
                            <td>
                                "Send the message to that agent or model, and carry on the chat with it"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/model"</code></td>
                            <td>
                                "List your agents' models. A number picks a model of the working agent."
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/mode"</code></td>
                            <td>
                                "List the working agent's modes; with a number from the list, pick one"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/brief <name>"</code></td>
                            <td>"Preview what that agent would be sent to catch up"</td>
                        </tr>
                        <tr>
                            <td><code>"/ask <agent> <question>"</code></td>
                            <td>
                                "After your yes, have another agent answer one question in a copy of your files while the working agent carries on"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/check <agent>"</code></td>
                            <td>
                                "After your yes, have another agent check what the chat's turns changed in your files; the working agent fixes or answers each finding, and the checker looks once more"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/run <agent or model> = <task>"</code></td>
                            <td>
                                "After your yes, have that agent or model work on the task in its own clone while the working agent carries on. Use /keep to bring changes from the clone into your files."
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/run <number> = <message>"</code></td>
                            <td>"Send that run back to work with a message"</td>
                        </tr>
                        <tr>
                            <td><code>"/eval <agents or models> = <task>"</code></td>
                            <td>
                                "After your yes, give the task to each of them in a run of its own, then compare the runs. Omit the task to use the last request you sent in this chat."
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/eval <number>"</code></td>
                            <td>"Show that evaluation's comparison again"</td>
                        </tr>
                        <tr>
                            <td><code>"/runs"</code></td>
                            <td>
                                "List the working agent and each review and run, with its state"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/board"</code></td>
                            <td>
                                "At a terminal, show every agent, review and run, and their turns, on the whole screen; Enter opens the one picked, and q goes back: from it to the list, and from the list to the chat"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/stop <number>"</code></td>
                            <td>"Stop that review or run"</td>
                        </tr>
                        <tr>
                            <td><code>"/diff <number>"</code></td>
                            <td>
                                "List what that run changed in its copy; with a file's name, how that file changed there"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/keep <number>"</code></td>
                            <td>
                                "After your yes, put that run's changes in your files"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/discard <number>"</code></td>
                            <td>"After your yes, delete that run's copy"</td>
                        </tr>
                        <tr>
                            <td><code>"/changes"</code></td>
                            <td>
                                "Show the changes from the most recent turn that changed files. Add a file name to see its diff"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/undo"</code></td>
                            <td>
                                "After your yes, put a turn's files back as they were before it"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/redo"</code></td>
                            <td>"After your yes, take the last undo back"</td>
                        </tr>
                        <tr>
                            <td><code>"/handoff"</code></td>
                            <td>
                                "Show the last handoff to another agent: what was saved, and how far its delivery got"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/retry"</code></td>
                            <td>
                                "Preview a handoff that was interrupted, and send it again only after a fresh yes"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/remember <fact>"</code></td>
                            <td>
                                "Save a fact for this folder: every agent that works here is given it"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/memory"</code></td>
                            <td>
                                "Show this folder's memories, and what this chat's sessions were given"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/memory retire <number>"</code></td>
                            <td>"Stop giving that memory to the agents here"</td>
                        </tr>
                        <tr>
                            <td><code>"/usage"</code></td>
                            <td>
                                "Show what each agent says it has used since the chat was opened"
                            </td>
                        </tr>
                        <tr>
                            <td><code>"/quit, /exit"</code></td>
                            <td>
                                "End the chat; with a turn, a check, a review, a run or tests still going, you are asked once whether to wait or stop"
                            </td>
                        </tr>
                    </tbody>
                </table>
                <p>
                    <code>"/changes"</code>
                    ", "
                    <code>"/undo"</code>
                    ", "
                    <code>"/redo"</code>
                    " and "
                    <code>"/check"</code>
                    " work in a Git working tree, where the chat snapshots your files around each turn into a store of its own: your repository's index, branches and commits are never touched. "
                    <code>"/ask"</code>
                    " and "
                    <code>"/check"</code>
                    " need Linux and a Git working tree. The reviewer or checker starts in a private copy of the working files. "
                    <code>"/run"</code>
                    " and "
                    <code>"/eval"</code>
                    " need a recorded chat in a Git working tree. Each run starts in its own clone. All these agents use their usual sign-in and can reach the files and network you can. Project tests run in a separate checkout with your environment and permissions."
                </p>
                <h2>"Signing in"</h2>
                <p>
                    "For your first sign-in to this deployment, run "
                    <code>
                        "telmoni login --endpoint "
                        (links::home_absolute(cx))
                    </code>
                    ". You can also set TELMONI_ENDPOINT or configure the endpoint with "
                    <code>
                        "telmoni config set endpoint "
                        (links::home_absolute(cx))
                    </code>
                    ". With an endpoint configured or a login saved, "
                    <code>"telmoni login"</code>
                    " uses it. The CLI shows the address of "
                    <code>(links::device(cx))</code>
                    " on this site and a code, such as BCDF-GHJK. Open the address in a browser and type the code in; capitals, spaces and hyphens make no difference. At a terminal, pressing Enter at the prompt opens that address for you. Choose Continue to review the code, request time and client information. Approve only the code on your own terminal. Optionally give the machine a name, such as Work laptop, to tell it apart later; only you see it. Choose Sign in the CLI to sign that terminal in as you, or Cancel to refuse."
                </p>
                <p>
                    "A code expires after ten minutes and can be redeemed once. Approving it leaves at most "
                    (DEVICE_CLAIM_WINDOW)
                    " for the CLI to claim the session. After ten correctly formatted codes in ten minutes that match no sign-in waiting, the page refuses codes for up to ten minutes. After too many sign-ins started from one network, this site refuses new ones from it for up to a minute, and the CLI stops and says to try again in a minute."
                </p>
                <h2>"Its session"</h2>
                <p>
                    "The CLI's session lasts 90 days, and registers its machine for as long: each sign-in is a machine of its own, listed under Machines in every workspace you belong to. "
                    <code>"telmoni status"</code>
                    " shows who it is signed in as, and the workspace chosen. Privacy, in Settings, lists it as the Telmoni CLI beside your browsers ("
                    <a href=(links::doc(cx, "account"))>"Your account"</a>
                    "), with when it was last active and, where this site is set up to know it, roughly where it signed in from, as the network it reached this site through reports it; that is often blank, and it is not where you are. Sign out on its row ends it, as does Sign out of all devices. Ending any session there, or signing out of a browser, also refuses every code you approved that no CLI has taken up yet: an approval does not record which session made it. "
                    <code>"telmoni logout"</code>
                    " ends it from the terminal."
                </p>
                <h2>"Workspaces"</h2>
                <p>
                    <code>"telmoni workspaces"</code>
                    " lists the workspaces you belong to, each by its ID and name. Choose one with "
                    <code>"telmoni config set workspace"</code>
                    " followed by its ID; "
                    <code>"telmoni status"</code>
                    " shows the one chosen."
                </p>
            }
            "mcp" => {
                <h1 class="text-2xl">"MCP clients"</h1>
                <p>
                    "Connect an MCP client, such as an editor or a desktop assistant, to one of your workspaces. It signs in as you, to that workspace alone, and works only while you are a member of it. Telmoni offers connected clients no tools yet: connecting one tests the sign-in end to end, and the tools follow in a later release."
                </p>
                <h2>"Connecting a client"</h2>
                <p>
                    "In the client, add a remote MCP server at the workspace's endpoint: "
                    <code>
                        (links::home_absolute(cx))
                        "mcp/"
                    </code>
                    " followed by the workspace's ID, as Settings → Workspaces lists it. The client opens this site's Connect a client page in your browser; sign in if asked. Check that the client it names is the one you just set up, and where you will be sent back to, then choose Connect. Cancel sends the client away with nothing."
                </p>
                <h2>"What a connection reaches"</h2>
                <p>
                    "A client gets a token for the one workspace you connected it to. The token lasts an hour, and the client renews it on its own for up to 90 days, after which it asks you to connect it again. Each call is checked against your membership: leaving the workspace, or its deletion, ends the connection, as deleting your account does."
                </p>
                <h2>"Revoking a client"</h2>
                <p>
                    "Settings → Privacy lists every client you connected, with its workspace, when it connected and when it was last used, to the minute. Revoke, in its … menu, ends its access at once."
                </p>
                <h2>"For client developers"</h2>
                <p>
                    "The endpoint uses MCP's Streamable HTTP transport without sessions. JSON-RPC requests get JSON replies. Accepted notifications get HTTP 202 Accepted with no body. Called without a valid token, it answers 401 with a WWW-Authenticate header naming its protected resource metadata (RFC 9728), at "
                    <code>"/.well-known/oauth-protected-resource/mcp/"</code>
                    " followed by the workspace's ID, which names this site as the authorization server; that server's metadata (RFC 8414) is at "
                    <code>"/.well-known/oauth-authorization-server"</code>
                    ". A client registers itself (RFC 7591) as a public client, with HTTPS, loopback HTTP or its own app scheme as redirect URIs; signs its person in with the authorization code flow, PKCE (S256), one of those redirect URIs, named at both steps, and the endpoint as its resource (RFC 8707); and renews with refresh tokens, each replaced when used. A token works only at the endpoint it was issued for. A request must name this site's own host."
                </p>
            }
            "workspaces" => {
                <h1 class="text-2xl">"Workspaces"</h1>
                <p>
                    "Your account holds workspaces. A workspace is where things are kept and who they are shared with: it holds its audit log, the people invited to it, and what their machines share with it. Everyone in it has a role ("
                    <a href=(links::doc(cx, "members"))>"Members and roles"</a>
                    "): everyone sees its members, and its owner and admins also its audit log, Usage and open invitations. Whoever creates it is its owner."
                </p>
                <h2>"Your default workspace"</h2>
                <p>
                    "When workspace sign-ups are open, your first visit to the console creates a workspace for your account, named after the part of your email before @. It is yours to rename, and you can invite people to it like any other. It is never deleted on its own: it goes with your account."
                </p>
                <h2>"Managing them"</h2>
                <p>
                    "Manage workspaces, at the foot of the workspace switcher, opens Settings → Workspaces: every workspace you belong to, oldest membership first, with its ID, your role, which one is your default and, if you chose one under Account, which one signing in opens. From there, open one, go to its settings if you run it, leave it unless you own it, or create another."
                </p>
                <h2>"Creating another"</h2>
                <p>
                    "Choose New workspace from the workspace switcher for another. A name containing an offensive word is refused. Sending the same form again, say after a slow answer, creates no second workspace."
                </p>
                if let Some(note) = auth(cx).workspace_creation_note() {
                    <p>(note)</p>
                }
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
                <h2>"Memory"</h2>
                <p>
                    "Memory, under Agents, lists the memories your machines send to the workspace through the CLI's routes ("
                    <code>"/cli/v1"</code>
                    "), the 500 last changed first: each one's words and the reason for it, its status (proposed, declined, active, stale or retired), its kind, where it applies, and whether you wrote it, an agent saved it or a reviewer edited it. Only you see personal memories. A proposal for the team waits for the owner or an admin to review it. Other members' agents receive only approved wording."
                </p>
                <p>
                    "Edit a memory's words, or retire it, on the page. The change is made from the version the page showed: if one of your machines changed the memory meanwhile, the page shows its newest version, keeping what you typed, to save again. When versions conflict, compare their wording, kind, scope and restrictions. Saving resolves the conflict using the newest version’s kind, scope and restrictions. A change the page refuses is shown with what you typed, even for a memory past the 500 listed."
                </p>
                <p>
                    "Your team memories show whether a proposal is waiting for review, who declined it or who accepted it. If you propose a replacement, the page also shows the approved version your team still receives until the replacement is accepted or the memory is retired."
                </p>
                <h2>"Reviewing for the team"</h2>
                <p>
                    "The owner and admins of a workspace review what its members propose for the team. Their Memory page lists the proposals that wait under Waiting for review, the longest wait first, with how many there are, and their own memories under Your memories. It lists up to 500 and says so when more wait. No other member sees the list, its count or a proposal that is not their own, and no agent but the proposer's is given a proposal."
                </p>
                <p>
                    "Open a proposal to read what was proposed and why, who proposed it and when, its kind, and where it applies. When it would replace wording the team already has, that wording is shown beside it. Then accept it, edit its words and accept those, or decline it. Other members' agents receive an accepted proposal in the words accepted, with the names of its proposer and of its reviewer. A declined proposal is given to no agent but its proposer's own, and wording the team already had stays in force. An owner or admin reviews their own proposals the same way. A decision stands: other words need a new proposal."
                </p>
                <p>
                    "A proposal's address names one version of it, and stays that version's address. After the review it shows what was decided and by whom, with the words accepted beside the words proposed when they differ. If its proposer changed or withdrew it before its review, the address says which, links to a later version when one waits, and a form opened before that decides nothing. When two reviewers decide the same version at once, the first decision stands and the second reviewer is shown it. A form sent twice decides once. To anyone who may not review, there is nothing at the address, nor to anyone once its proposer has left the workspace."
                </p>
                <h2>"Evaluations"</h2>
                <p>
                    "Evaluations, under Agents, shows every member the evaluation records shared with the workspace: for each kind of work, how often each agent's run was the one kept, counting every record, and the 500 newest records. Open a record to set its runs side by side. A measure that was not taken reads —, never 0, and a record sent twice counts once. Records hold the task's label, never its prompt, code or diffs."
                </p>
                <p>
                    "Each label in a memory or evaluation can contain up to "
                    (telmoni_types::name::LABEL_LEN)
                    " characters. A read-only workspace still shows both pages, with what waits for review and what was decided. It takes no review, and no change from the page or a machine."
                </p>
                <h2>"Machines"</h2>
                <p>
                    "Machines, under Agents, lists the machines you signed the CLI in on ("
                    <a href=(links::doc(cx, "cli"))>"CLI"</a>
                    "), to you alone: no other member, owner or admin sees them. Each sign-in is one machine, with the name you gave it when you approved it, or Machine, and the start of its ID, so two machines running the same CLI stay apart. It shows the CLI it reported, when it signed in and from roughly where, and when it was last seen, which is recorded at most once a minute as it syncs. The list is the same in every workspace. View in Privacy opens its sign-in in Settings, where Sign out removes the machine; one whose 90 days are up goes on its own. Either way, its CLI can no longer push or pull, and has to sign in again, as a new machine."
                </p>
                <p>
                    "This site may limit which of your machines can sync. A machine it refuses is told why on each push and pull, and your other machines sync on."
                </p>
                <h2>"Usage"</h2>
                <p>
                    "A workspace's Usage page (owners and admins) shows how many members it has, and how many workspaces you own beside the most this installation allows, if it sets a limit. The limit counts the workspace made with your account."
                </p>
                <h2>"Billing"</h2>
                <p>
                    "Anyone can view the plans and prices offered on this installation on the "
                    <a href=(links::plans(cx))>"Plans page"</a>
                    ". On installations with billing, a plan belongs to an account and covers the workspaces that account owns. Each person opens Settings → Billing to view or change their own plan, and, when a billing account is available, to manage cards and invoices."
                </p>
                <h2>"Deleting it"</h2>
                <p>
                    "Its owner deletes a workspace under its Settings, by typing delete followed by its name to confirm. Deletion removes its invitations and audit log, and its other members lose access; a read-only workspace can still be deleted. Your default workspace has no such button: it ends when you delete your account, as every workspace you own does. See "
                    <a href=(links::doc(cx, "account"))>"Your account"</a>
                    " for those confirmation steps."
                </p>
            }
            "members" => {
                <h1 class="text-2xl">"Members and roles"</h1>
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
                                "Everything, including deleting it, but for the workspace made with their account, which goes only with the account. Exactly one per workspace: the person who founded it."
                            </td>
                        </tr>
                        <tr>
                            <td>"Admin"</td>
                            <td>
                                "Runs the workspace: invitations, roles, the audit log, and reviewing what members propose for the team. Can rename the workspace, but cannot delete it."
                            </td>
                        </tr>
                        <tr>
                            <td>"Member"</td>
                            <td>
                                "Sees its members, but not its audit log, Usage, open invitations, Settings or what others propose for the team. Can leave."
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
                    "On the Members page, an owner or admin chooses Invite member and, in the panel that opens, invites someone as an admin or a member. Give a plain email address, without a name or angle brackets, and Telmoni mails them the link (when mail is set up), and the invitation also waits under their Settings → Notifications once they sign in with that address. Leave it blank to share the link yourself. Anyone signed in who has an open invitation link can use it, including a link sent by email. Joining opens to them what their role allows (the table above). A confirmation replaces the invitation form and shows the link once, and says whether the mail went, didn't, or may not have; choose Done to return to Members. The link works once, for a week; open invitations are listed under Pending invitations, and can be revoked. A week after an invitation expires or is accepted, it is deleted, with the address it was sent to."
                </p>
                <p>
                    "Each sender can create 20 invitations in a rolling hour. Across all senders, an address can receive three invitations in 24 hours; capitals, a +tag (name+tag@example.com) and the dots in a Gmail address count as the same address. Revoking an invitation or deleting a sender's account does not reset these limits; a failed email attempt still counts. If you submit your form again within 24 hours, it counts once and sends at most one invitation. Each sender's forms are independent."
                </p>
                <h2>"Changing roles, and leaving"</h2>
                <p>
                    "An owner or admin changes the role of, and removes, anyone but the owner and themselves. A read-only workspace can still lower an admin to member. Anyone but the owner can leave. Removing and leaving ask first. Open invitations created by someone who leaves, is removed, or loses their admin role are revoked. Revoking an invitation never removes someone who already accepted it; remove their membership instead."
                </p>
            }
            "audit-log" => {
                <h1 class="text-2xl">"Audit log"</h1>
                <p>
                    "Owners and admins read what was done in their workspace, by whom and when, on its Audit log page. Members do not. Each line names the person as they were at the time, so it reads the same after a rename or a departure."
                </p>
                <h2>"What is recorded"</h2>
                <p>
                    "Names are chosen by users. The actor ID shown with each name identifies the account; it is also included in CSV exports. A declined invitation is recorded under the address it was sent to, with no actor ID: someone who never joined is not named. When an account is deleted, its ID is removed from retained events and its recorded name remains."
                </p>
                <ul>
                    <li>
                        "The workspace: created, owner membership created, renamed."
                    </li>
                    <li>
                        "Members: invited, joined, role changed, removed, left, deleted their account; invitations revoked or declined."
                    </li>
                    <li>
                        "What machines share: a memory written, changed or retired, by its ID and version, never its words; a proposal for the team accepted or declined, by its memory's ID and versions, never its words; an evaluation record shared, by its ID."
                    </li>
                </ul>
                <h2>"Exporting it"</h2>
                <p>
                    "The page shows up to 500 events, newest first. Export CSV downloads every event of the workspace, in the same order. Deleting a workspace deletes its audit log."
                </p>
                <h2>"When your plan leaves it out"</h2>
                <p>
                    "A deployment can restrict who may read the audit log, for example by plan. The Audit log page explains any plan restriction. The plan is the owner's, who can open Billing from there when billing is enabled. Events continue to be recorded while reading is restricted."
                </p>
            }
            "account" => {
                <h1 class="text-2xl">"Your account"</h1>
                <p>
                    "Settings, in the account menu, holds what is yours rather than a workspace's."
                </p>
                <h2>"Account"</h2>
                <p>
                    "Choose your display name and your home workspace, the one a sign-in opens in. A display name needs at least one visible character. Clearing the name uses your provider's name. If the provider supplies no name with visible content, your email is shown. To update the email shown here, change it with your identity provider and sign in again."
                </p>
                <h2>"Notifications"</h2>
                <p>
                    "Invitations sent to your address, and changes to your role in a workspace. Role changes show the previous and new role until you dismiss them. The bell counts what is waiting and refreshes while the page is open."
                </p>
                <h2>"Preferences"</h2>
                <p>
                    "Theme (system, light or dark) and corners (rounded or sharp), also under Appearance in the account menu and on the public pages; single-letter keyboard shortcuts on or off; and whether times show in your own time zone or in UTC. They are kept in this browser."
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
                                " then a letter"
                            </td>
                            <td>
                                "A row of the sidebar: its letter is shown beside it under the pointer"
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
                    "Every browser you are signed in on, with the one you are using marked, and the Telmoni CLI wherever you signed it in ("
                    <a href=(links::doc(cx, "cli"))>"CLI"</a>
                    "), in a table: each one's device, location, when it signed in and how long ago it was active. A CLI's row names its machine as Machines does, with the start of its ID. Activity is recorded at most once a minute and displayed in minutes, hours or days. The location is a rough place name that the proxy in front of this site reports for the network a session signed in through, kept as it was then; a dash (—) means no location was available. Sign out, in a session's … menu, ends it; on the one you are using, it signs this browser out. Sign out of all devices ends every Telmoni session, this browser's too, and signs you out. Ending a session also refuses any CLI sign-in you approved that has not happened yet. Local sessions end immediately. Providers that support remote revocation are contacted afterwards; if that fails, a notice asks you to sign out at the provider too."
                </p>
                <p>
                    "Connected MCP clients lists each client you let into one of your workspaces ("
                    <a href=(links::doc(cx, "mcp"))>"MCP clients"</a>
                    "): its name, as the client gave it, the workspace, and when it connected and was last used. Revoke, in its … menu, ends its access. Signing out of all devices leaves these connections in place."
                </p>
                <p>
                    "Deleting your account permanently deletes every workspace you own, your default one included, and removes your memberships elsewhere. In Privacy, type "
                    (DELETION_WORD)
                    " followed by each workspace's name, one box per workspace. Match the capitalization shown. Leading, trailing and repeated whitespace are ignored. If you own none, type "
                    (DELETION_WORD)
                    ". If you gain another workspace after opening the page, reload it to confirm the new name. Where this server sends mail and your provider verified your email address, Email me a code first: it mails a 6-digit code that works for 15 minutes, and Delete account asks for it. You can send a new code a minute after the last; ten wrong codes in a day stop the tries until the day is out. A deployment can require the code for every account, and then an account without a verified address cannot be deleted from the page. Where billing is enabled, it can refuse deletion and show the reason before your account or workspaces are removed. After deletion, your browser goes through provider logout if supported."
                </p>
            }
            "self-hosting" => {
                <h1 class="text-2xl">"Self-hosting"</h1>
                <p>
                    "The telmoni-server executable uses Postgres 17 or later with pgvector. The core migration installs the vector extension even when the docs assistant is disabled. If an upgrade, restore or custom grant gave PUBLIC the CREATE privilege on the public schema, run REVOKE CREATE ON SCHEMA public FROM PUBLIC."
                </p>
                <p>
                    "Applying the schema is its own step. Run "
                    <code>"telmoni-server migrate"</code>
                    " before the first start and before starting a new version: it signs in as the tables' owner, applies the migrations and exits, and running it again changes nothing. It needs only DATABASE_URL and the logging settings. The server itself never migrates and never signs in as the owner: it refuses to start on a database that does not hold its version's schema, and says to migrate."
                </p>
                <p>
                    "Both read their settings from the environment, where an optional .env in the working directory fills in any left unset. The docs assistant's settings are on the "
                    <a href=(links::doc(cx, "assistant"))>"Assistant"</a>
                    " page, the logging settings under Logs below, and the others here:"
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
                                " for runtime queries under row-level security, in the same database the migration ran on. Give the runtime login no table ownership, superuser, BYPASSRLS or membership in the migration owner role: the server checks at start-up and refuses one that has any."
                            </td>
                        </tr>
                        <tr>
                            <td><code>"APP_DATABASE_MAX_CONNECTIONS"</code></td>
                            <td>
                                "The most connections the core's application pool opens on each server, 1 to 1000; "
                                (telmoni_server::APP_CONNECTIONS)
                                " if unset. A deployment can open additional pools."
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
                                "Set all four values to enable sign-in. Leaving all four unset disables sign-in. A partial configuration stops startup. The provider must support discovery and return email and email_verified=true in the ID token. The discovery document, signing key set and token response must each fit within 1 MiB. Use HTTPS for the issuer, provider endpoints and redirect. Local development may use loopback HTTP. Register "
                                <code>"{PUBLIC_URL}/auth/callback"</code>
                                " with the provider. Startup checks the redirect's scheme, host and port against the site's public address. Signing out ends only Telmoni's session."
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
                                " lets in only people who have signed in before or hold an invitation to their address; "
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
                                "Set this to the HTTPS address people visit through the proxy or tunnel. Telmoni uses it for invitation links, the sitemap and secure cookies. Required unless "
                                <code>"HOST"</code>
                                " is a loopback address, when it defaults to the address served."
                            </td>
                        </tr>
                        <tr>
                            <td><code>"TRUSTED_PROXY_HOPS"</code></td>
                            <td>
                                "How many addresses the proxies in front of Telmoni add to "
                                <code>"X-Forwarded-For"</code>
                                ", usually one for each proxy, from 0 (the default) to 99. A positive count assumes every request passed through that chain. Restrict the HTTP listener to those proxies and have the edge replace client-supplied forwarding headers. At zero, visitors behind one proxy share its sign-in allowance. All servers using the same database share the limits. In a rolling minute a network can start 60 browser sign-ins or sign-ups combined, return 30 sign-in codes and start 60 CLI sign-ins. An IPv6 /64 counts as one network. The counters store times and a bucket number. They never store the address. Different networks can share a bucket."
                            </td>
                        </tr>
                        <tr>
                            <td><code>"LOCATION_HEADERS"</code></td>
                            <td>
                                "Up to five request headers, separated by commas, most specific first, in which the proxies in front put a place name for where a request comes from; Privacy shows them, joined, as where a session signed in. Read only when "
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
                                "SMTP mail for self-hosted invitations and account deletion codes ("
                                <code>"smtp://host:587?tls=required"</code>
                                ", "
                                <code>"smtps://user:pass@host"</code>
                                "). The host is a name or an IPv4 address. A username requires a password. Omit both for anonymous mail. Remote SMTP requires encryption. Only loopback allows plaintext. A send has ten seconds; one that takes longer is shown as possibly not delivered. MAIL_FROM, read only with SMTP_URL, is the sender: a mailbox such as Telmoni <noreply@example.com>, and Telmoni <noreply@localhost> when unset. A value that is not a mailbox stops startup. Without a mail transport, invitations are links to pass on."
                            </td>
                        </tr>
                    </tbody>
                </table>
                <p>
                    "Libraries read a few variables of their own. HTTPS_PROXY or ALL_PROXY selects a proxy for HTTPS assistant endpoints and HTTPS issuers. NO_PROXY lists exceptions. Lowercase spellings are recognized. Setting REQUEST_METHOD disables this proxy lookup. A loopback HTTP issuer or assistant endpoint uses a direct connection. Postgres's PG variables (PGSSLMODE and the like) fill in what the database URLs leave out. TOKIO_WORKER_THREADS sets how many threads serve requests. RUST_LIB_BACKTRACE or RUST_BACKTRACE controls panic backtraces. Telmoni ignores the RUST_LOG filter."
                </p>
                <p>
                    "Invitation URLs contain a bearer token. Keep invitation paths, authentication callback queries, and cookie and authorization headers out of proxy logs. At the HTTPS proxy, set Cache-Control to no-store, Referrer-Policy to no-referrer, and Content-Security-Policy to frame-ancestors 'none' on every /invite/ response, including errors returned before the application handles the request."
                </p>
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
                    "A component is where a line comes from: "
                    <code>"telmoni_web::request_log"</code>
                    " for each request, "
                    <code>"telmoni_auth"</code>
                    " for accounts and workspaces, "
                    <code>"telmoni_security"</code>
                    " for sign-ins and their refusals, sessions, roles, invitations taken, members leaving or removed, and workspaces and accounts deleted, "
                    <code>"sqlx::query"</code>
                    " for each SQL statement (at DEBUG). Unknown TELMONI_LOG_ settings produce a startup warning. Invalid values for the supported logging settings stop startup."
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
                    "Logs redact the values of fields named like a password, token, secret, cookie, API key, session id or email address; anything shaped like a key, a bearer token, a signed token, an email address, or a URL's credentials, query, fragment or token-like path segment; and line breaks and control characters, which are escaped. A request is logged by its route, never its path or query. Each response carries an "
                    <code>"x-request-id"</code>
                    ", and every line logged while serving it carries the same "
                    <code>"request_id"</code>
                    " (a cross-site form refused before routing gets neither)."
                </p>
                <p>
                    "Sensitive fields are redacted even when they hold numbers or flags; integer token counts remain visible. Panics and process failures use the same redaction and fall back to standard error when filtered out. Redaction is a safety net: never deliberately log credentials or personal data."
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
            _ => {

            }
        }
    })
}
