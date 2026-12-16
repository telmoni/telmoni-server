# Telmoni Server

The open core: accounts, workspaces and a docs assistant on Postgres with row-level security, served by a Topcoat web app (server-rendered, no wasm, no Node). A deployment adds its sign-in, mail, entitlements and billing through `telmoni_server::Parts`. Read [ARCHITECTURE.md](ARCHITECTURE.md) before changing behavior.

## Commands
- Before reporting done: `cargo xtask check` (fmt, `topcoat fmt --check`, clippy `-D warnings`, the tests, cargo-deny when installed). Say what ran; quote a failure verbatim.
- One test: `cargo test -p telmoni-auth --test console <name>` (or `service`, `members`, `rls`); a page: `cargo test -p telmoni-web-tests --test routes <name>`. Tests need `cargo xtask db`, and each makes its own database.
- Format: `cargo fmt && topcoat fmt crates/web/src`
- Run: `cargo xtask dev` at http://127.0.0.1:3000, as `ada@example.com` or `grace@example.com` with password `password`; mail at http://127.0.0.1:8025.
- Database: `cargo xtask db` (start and migrate), `db stop`, `db shell`. `db reset` and `db wipe` empty it: ask first.
- Browser suite: `cargo xtask e2e` (`E2E_ONLY=a,b`, `E2E_EXTRA=a,b`) empties the dev database: ask first.
- A built CLI against this server: `cargo xtask check-cli <bin>`.

## Rules
- Never read, print or recreate `.env`. To change one key, `cp -p .env /tmp/telmoni/`, then change that key by name.
- Ask first: a dependency change (any `Cargo.toml` or `Cargo.lock` edit, lockfile refreshes included), anything outside this machine (an identity provider, mail, DNS, secrets), the browser suite, a database reset or wipe.
- Change nothing in another repository unless the user says so for this task, subagents included. Report what a change here breaks downstream, the CLI (`../telmoni`) included.
- One agent at a time edits this repository and those downstream of it. One Cargo command at a time.
- This file changes only with an approved exact diff, except *Lessons*: add a line when the user corrects you, and say so. That binds subagents and hooks.
- Build only what is asked, in the files that already hold it; propose more with its cost and wait. Never weaken a test.
- Report a Topcoat bug or gap to the user; never write it into a file or an agent's memory.

## Conventions
- Pre-launch: change schemas, routes and types straight to their ideal state, with no migration path, shim or alias. Until 0.1.0 the one migration is `crates/auth/migrations/20261112000000_initial.sql`: edit a table where it is created, and make every migration edit of a change before asking for `db wipe`.
- No `unsafe`, xtask and tests included. `Unescaped::new_unchecked` is for the static `console.js` only.
- Row-level security is the tenancy: every query runs as `telmoni_app` in `Auth::scoped`, or `scoped_on` over a deployment's pool. Never the owner's pool (`DATABASE_URL`, migrations only), `BYPASSRLS`, or a membership check in Rust instead of a policy. A cross-tenant step is a `SECURITY DEFINER` function in `app.*`, granted by name.
- Membership is the only way into a workspace. Permissions are `Action` (`crates/types/src/role.rs`): the server enforces `can(role, action)`, a page that hides a control asks the same, and a page the person may not open is a 404.
- A workspace write records its audit event in the same transaction. `AuditAction`, the migration's CHECK and `crates/web/src/audit.rs` change together.
- More than two cases is an enum with a CHECK in the migration; ids are their newtypes, never `String`.
- Store only a token's hash and show a secret once. Machine routes never take a browser session, and `/cli/v1` takes only a CLI session.
- A deployment may restrict writes, never reads, billing, account deletion, deleting the workspace or one's own assistant conversations, leaving, removing access, revoking or declining an invitation, or lowering an admin to member. The restricted tests pin this.
- A new `Entitlements` question defaults to yes (`crates/auth/src/seam.rs`), so each deployment answers it in the same change. The workspace cap is `Entitlements::limits`; it counts the account's first workspace, made yet or not.
- Name no deployment's business: no code, comment or test names a downstream deployment, its vendors, plans or prices, and test doubles use neutral words.
- Settings come only from the environment, through `telmoni_server::setting`, each listed in `.env.example`. The sign-up switch is the newest `signup` row in `feature_flags`, which only the tables' owner writes. The server never migrates; `telmoni-server migrate` does.
- Sign-in is the provider's, never a password of Telmoni's own. OIDC endpoints need HTTPS (loopback HTTP locally) and never follow discovery redirects.
- Every link is `href!` in `links.rs`. Forms work without JavaScript; DOM code goes in `console.js`, never a `raw!` into the runtime. Creating something opens the side panel (`?create=…`).
- Styling: tokens in `crates/web/style/main.css`, each colour once with `light-dark()`. Hold the sharp-corner and dark themes, update `dev/dex-theme` with a token, and inset card dividers by the content's gutter.
- Logging is `tracing` through `telmoni-log`: no `println!`, `eprintln!` or `dbg!` outside tests, xtask, build scripts and the browser suite. No secret or PII in a log or an error (tokens, codes, cookies, emails, names, request paths, IP addresses, form text): log ids. Log a failure once, where it is known; security events go to `target: "telmoni_security"`.
- A change to what the app does updates its docs page (`crates/web/src/app/docs/`, listed in `docs.rs`) and `README.md` in the same change.
- Comments say why, in a line or two; history goes in the commit message. Scratch goes in `/tmp/telmoni/`. No guard script, lint gate or task for a problem that is not happening.

## Gotchas
- Dex's one redirect URI is `http://127.0.0.1:3000/auth/callback`: another `PORT` breaks local sign-in.
- A task that starts the services copies `.env.example` to `.env` when it is missing: check `.env` is there first, and ask if it is not.
- A layout or page title must not fail: their errors skip the error boundary.
- `crates/web-tests` is its own crate: depending on `topcoat-asset` changes the paths Topcoat's macros generate.
- The browser suite finds rows by `data-email`, `data-role`, `data-plan`, `data-current` and `data-workspace`: keep them.

## Git
- Commit only when asked, with `git commit -s` as the developer (git's `user.name` and `user.email`), never an agent. No branches, worktrees, pushes or pull requests.
- Conventional commits (`feat:`, `fix:`, `refactor:`, `docs:`, `chore:`) of 1–5 lines: a subject, then up to three lines on why. No file lists, test output or trailer but the sign-off, and no agent signature anywhere: no `Co-authored-by` or "Generated with" line, agent or model name.

## Lessons
One line a correction, newest last; one that hardens into a rule moves up.
- A small change comes back in minutes: its focused tests, then one full check. Offer more (a browser run, screenshots, a second review) instead of doing it.
- Use published dependencies, and accept duplicate-version warnings rather than maintain an upstream fork.
- Keep ARCHITECTURE.md about the server: it documents the CLI only through the routes the server gives it.
- A rename covers every `.env.example` too, and any value named after what was renamed (Dex's client secret after its container), changing `.env`'s key by name.
- A control the user names after a style change is usually one the change missed: compare it with its neighbours in both themes before answering, and ask if the remark could mean leave it.
