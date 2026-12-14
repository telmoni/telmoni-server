# Telmoni — Agent Guidelines

The open core of Telmoni, all Rust: accounts and their workspaces, members and roles, invitations, an audit log and a docs assistant, over Postgres with row-level security; sign-in through any OpenID Connect provider and the CLI's device flow. The web app is Topcoat: server-rendered, no wasm, no Node. A deployment adds its own sign-in, mail, entitlements and billing through `telmoni_server::Parts`.

**A workspace holds its agents' work.** The rail's *Agents* pages: Memory (each person's own memories) and Evaluations (every member's evaluation records) are built; Clients and Guard say they hold nothing until each is built. *Manage* holds the pages that run the workspace.

## Commands
| What | Command |
|---|---|
| One test | `cargo test -p telmoni-auth --test console <name>` (or `service`, `members`, `rls`); a page: `cargo test -p telmoni-web-tests --test routes <name>` |
| Format | `cargo fmt && topcoat fmt crates/web/src` |
| Before reporting done | `cargo xtask check` (about five minutes): fmt, `topcoat fmt --check`, clippy `-D warnings`, every test but the ignored one, which `check-cli` runs, and cargo-deny when it is installed |
| Run it | `cargo xtask dev`: http://127.0.0.1:3000 as `ada@example.com` or `grace@example.com`, password `password`; mail at http://127.0.0.1:8025 |
| Database | `cargo xtask db` (start and migrate), `db stop`, `db shell`; `db reset` and `db wipe` empty it: ask first |
| Browser suite | `cargo xtask e2e` (`E2E_ONLY=a,b` or `E2E_EXTRA=a,b`, scenarios in `crates/e2e/src/main.rs`): empties the dev database, so ask first |
| A built CLI | `cargo xtask check-cli <bin>` |

- Tests need the services up (`cargo xtask db`); each makes its own database, so none touches dev data. Fixtures: `telmoni_auth::test_support`, the top of `routes.rs`; `telmoni_log::test_support` has `Capture`, which proves what is never logged, and `rerun`/`passed` for a test that needs a process of its own.
- One Cargo command at a time.
- Dex's one redirect URI is `http://127.0.0.1:3000/auth/callback`: another `PORT` breaks local sign-in.
- A `cargo xtask` task that starts the services copies `.env.example` to `.env` when it is missing: check `.env` is there first, and ask if it is not.

## Ask First, Never
- Never read, print or recreate `.env`: it may hold real secrets. To change one key, `cp -p .env /tmp/telmoni/`, then change that key by name.
- Ask first: a dependency change (any `Cargo.toml` or `Cargo.lock` edit, lockfile refreshes included), anything outside this machine (an identity provider, mail, DNS, secrets), the browser suite, a database reset or wipe.
- Change nothing in another repository unless the user says so for this task, subagents included; reading is fine. Report what a change here breaks downstream, the CLI (`../telmoni`) included.
- Commit only when asked. No branches, worktrees, pushes or pull requests.
- This file changes only with the user's approval: propose the exact diff and wait for a yes. *Lessons* is the exception: add a line when the user corrects you, and say so. That binds subagents and hooks too.
- No agent signatures anywhere: no `Co-authored-by` or "Generated with" lines, agent or model names, badges or links, in commits, code, comments, tests or docs.
- One agent at a time edits this repo and the repositories downstream of it.

## How We Work
- **Pre-launch:** nothing has shipped. Change schemas, routes and types straight to their ideal state: no migration paths, shims or compatibility layers; a route changes in place at `v1` until a release ships.
- **Build only what is asked:** the smallest change, in the files that already hold it. No feature, option, abstraction, crate or file for a need not here yet, and no refactor beyond the task: propose it with its cost and wait.
- **Never weaken a test** or leave the tree broken. Search for what exists before writing a second copy.
- **Migrations, until 0.1.0:** one file, `crates/auth/migrations/20261112000000_initial.sql`. Edit the table where it is created, never add a file. A dev database then needs `cargo xtask db wipe` (ask first), so make every migration edit of a change before asking.
- **The docs say what is built:** a change to what the app does updates its page in `crates/web/src/app/docs/` (the list is `docs.rs`) in the same change.
- **Comments say why, never what:** a doc comment in a line or two; history and rejected designs go in the commit message.
- **Scratch** goes in `/tmp/telmoni/`. Keep the repo slim: no guard script, lint gate or task for a problem that is not happening.
- **Decided:** no password sign-in of Telmoni's own; sign-in is the provider's.

## Code Rules
- **No `unsafe`** anywhere, xtask and tests included. `Unescaped::new_unchecked` is for the static `console.js` only.
- **Row-level security is the tenancy:** every query runs as `telmoni_app` inside `Auth::scoped`, or `scoped_on` over a deployment's own pool. Never the owner's pool (`DATABASE_URL`, migrations only), `BYPASSRLS`, or a membership check in Rust instead of a policy. A cross-tenant step is a `SECURITY DEFINER` function in `app.*`, granted by name (a test holds the list), so a new one starts closed.
- **Membership is a person's only way into a workspace,** whatever the role.
- **Permissions** are `Action` (`crates/types/src/role.rs`): the server enforces `can(role, action)`, and a page that hides a control asks the same function. A page the person may not open is a 404.
- **Audited writes:** a write to a workspace records its audit event in the same transaction (`store::audit`, or the `app.*` function that records its own). `AuditAction`, the migration's CHECK and `crates/web/src/audit.rs` change together.
- **Wrong states don't compile:** more than two cases is an enum with a CHECK in the migration; ids are their newtypes, never `String`.
- **Credentials:** store only a token's hash and show a secret once. Machine routes never take a browser session; `/cli/v1` takes only a CLI session, which nothing else takes.
- **Restricted workspaces:** a deployment may restrict writes, never reads, billing, account deletion, deleting the workspace, lowering an admin to member, deleting one's own assistant conversations, declining an invitation, or removing access; the restricted tests in `crates/auth/tests/console.rs`, `crates/web-tests/tests/routes.rs` and `crates/agent/src/tests.rs` pin what stays open.
- **A new `Entitlements` question defaults to yes** (`crates/auth/src/seam.rs`), so each deployment answers it in the same change.
- **The workspace cap is `Entitlements::limits`,** enforced by the core and shown on Usage: it counts the workspace made with the account, made yet or not.
- **The core names no deployment's business:** no code, comment or test names a downstream deployment, its vendors, plans or prices; test doubles use neutral words, and a deployment's behaviour comes in through `Parts`.
- **Outside routes** are their lane, then their version: `/webhooks/v1/…`, `/cli/v1/…`.
- **Config only from the environment,** read through `telmoni_server::setting` (the logging settings through `telmoni-log`, which starts first) and listed in `.env.example`, but for the workspace sign-up switch, the newest `signup` row in `feature_flags`, which only the tables' owner writes; the server never migrates (`telmoni-server migrate` does). OIDC endpoints need HTTPS, loopback HTTP only locally; never follow discovery redirects.

## Web
- **A URL is a module** under `crates/web/src/app/` (`_console`, `_sections` are groups, no segment). Every link is `href!` in `links.rs`, never a hand-written path.
- **A layout or page title must not fail:** their errors skip the error boundary.
- **Forms work without JavaScript;** browser code only enhances them. What needs the DOM goes in `console.js`, never a `raw!` reaching into the runtime.
- Whatever creates something (a workspace, an invitation) opens the side panel (`?create=…`), never a form in the page.
- **Styling:** tokens in `crates/web/style/main.css`, each colour once with `light-dark()`; new work holds in the sharp-corner and dark themes; a token change updates `dev/dex-theme`. Card dividers inset by the content's gutter.
- The browser suite finds rows by `data-email`, `data-role`, `data-plan`, `data-current` and `data-workspace`: keep them.
- `crates/web-tests` is its own crate: depending on `topcoat-asset` changes the paths Topcoat's macros generate.
- A Topcoat bug or gap is reported to the user, never written into a notes file, this file or an agent's memory.

## Logging
- Only `tracing`, as `telmoni-log` sets it up; no `println!`, `eprintln!` or `dbg!` outside tests, xtask, build scripts and the browser suite.
- **Never log secrets or PII,** at any level, nor put them in an error: no tokens, codes, cookies, emails, names, request paths, IP addresses or form text. Log ids.
- Values are fields; a line worth acting on has `event = "area.what"`. Log a failure once, where it is known: an `Error` by its `kind()`, a database failure through `telmoni_auth::database_error`. Security events go to `target: "telmoni_security"`.

## Git
- Conventional commits (`feat:`, `fix:`, `refactor:`, `docs:`, `chore:`) of 1–5 lines: a subject, then optionally a blank line and up to three lines on *why*. No file lists, test output or trailers but the sign-off.
- `git commit -s`: signed off by the developer it is for, from git's `user.name` and `user.email`, never an agent.

## Lessons
What a correction taught, one line each, newest last; a lesson that hardens into a rule moves up to its section.

- A small change comes back in minutes: its focused tests, then one full check. Offer anything more (a browser run, screenshots, a second review) instead of doing it.
- Use published dependencies, and accept duplicate-version warnings rather than maintain an upstream fork.
- Keep ARCHITECTURE.md about the server. Document the separately maintained CLI here only through the HTTP routes the server provides for it.
- A rename covers every `.env.example` too, and any value named after what was renamed (Dex's client secret after its container), changing `.env`'s key by name.
- A control the user names after a style change is usually one the change missed: compare it with its neighbours in both themes before answering, and ask if the remark could mean leave it.

## Definition of Done
- [ ] `cargo xtask check` passes, or its failure is reported verbatim; the report names what was run.
- [ ] No `unsafe`, and no secret or PII in a log, an error or a commit.
- [ ] The docs (`crates/web/src/app/docs/`, `README.md`) say what the change does, and nothing in this file has become untrue.
- [ ] Nothing that needs asking happened unasked; anything untested is reported with the command that would test it.
