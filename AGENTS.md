# Telmoni

The open core, a chassis with no product yet: accounts, workspaces, members, devices, API keys, an audit log and a workspace assistant on Postgres with row-level security, served by a server-rendered Topcoat app. Deployments add sign-in, mail and entitlements through `telmoni_server::Parts`. Read [ARCHITECTURE.md](ARCHITECTURE.md) before changing behavior.

## Commands
- Gate: `cargo xtask check` (fmt, `topcoat fmt --check`, clippy `-D warnings`, tests, cargo-deny). Say what ran; quote failures verbatim. UI-only changes skip it: run focused checks.
- One test: `cargo test -p telmoni-auth --test console <name>` (or `service`, `members`, `rls`); a page: `cargo test -p telmoni-router-tests --test routes <name>`. Needs `cargo xtask db`.
- Format: `cargo fmt && topcoat fmt crates/console/src crates/docs/src`
- Run: `cargo xtask dev` at http://127.0.0.1:3000 as `ada@example.com` or `grace@example.com`, password `password`; mail at http://127.0.0.1:8025.
- Database: `cargo xtask db`, `db stop`, `db shell`. `db reset` and `db wipe` empty it: ask first.
- Browser suite: `cargo xtask e2e` (`E2E_ONLY=a,b`, `E2E_EXTRA=a,b`) empties the dev database: ask first.
- A built CLI against this server: `cargo xtask check-cli <bin>`.

## Rules
- Never read, print or recreate `.env`. To change one key, `cp -p .env /tmp/telmoni/`, then change that key by name.
- Ask first: dependency changes (`Cargo.toml`, `Cargo.lock`, lockfile refreshes), anything outside this machine (identity provider, mail, DNS, secrets), the browser suite, a database reset or wipe.
- Change no other repository unless the user says so for this task, subagents included. Report what a change breaks downstream (`../telmoni-cloud`) and for clients of `/v1`.
- One agent edits this repository and its downstreams at a time. One Cargo command at a time.
- This file changes only with an approved exact diff, except *Lessons*: add a line when the user corrects you, and say so. That binds subagents and hooks.
- Build only what is asked, in the files that hold it; propose more with its cost. Never weaken a test.
- Report Topcoat bugs or gaps to the user; never write them into a file or an agent's memory.

## Conventions
- Pre-launch: change schemas, routes and types straight to their ideal state, no shims. The one migration is `crates/auth/migrations/20261112000000_initial.sql` until 0.1.0: edit tables where they are created, and finish every migration edit before asking for `db wipe`.
- No `unsafe` anywhere. `Unescaped::new_unchecked` is for the static `console.js` and `docs.js` only.
- Tenancy is row-level security: every query runs as `telmoni_app` in `Auth::scoped` (or `scoped_on`). Never the owner's pool (`DATABASE_URL` is for migrations), `BYPASSRLS`, or a membership check in Rust. Cross-tenant steps are `SECURITY DEFINER` functions in `app.*`, granted by name.
- Membership is the only way into a workspace. Permissions are `Action` (`crates/types/src/role.rs`): the server enforces `can(role, action)`, pages hide controls by the same question, and a forbidden page is a 404.
- A workspace write records its audit event in the same transaction. `AuditAction`, the migration's CHECK and `crates/console/src/audit.rs` change together.
- More than two cases is an enum with a CHECK; ids are newtypes, never `String`.
- Store only token hashes; show a secret once. Machine routes never take a browser session; `/v1` takes only a CLI session. `/v1` is the one public API, for the CLI and the SDKs alike: never add a second.
- A deployment may restrict writes, never: reads, account deletion, deleting the workspace or one's own assistant conversations, leaving, removing access, revoking or declining an invitation, or lowering an admin to member. The restricted tests pin this.
- A new `Entitlements` question defaults to yes (`crates/auth/src/seam.rs`); each deployment answers it in the same change. The workspace cap (`Entitlements::limits`) counts the account's first workspace, made yet or not.
- Name no deployment's business: no code, comment or test names a deployment, its vendors, plans or prices; test doubles use neutral words.
- Settings come only from the environment via `telmoni_server::setting`, each listed in `.env.example`. The sign-up switch is the newest `signup` row in `feature_flags`, written only by the tables' owner. The server never migrates; `telmoni-server migrate` does.
- Sign-in is the provider's, never a Telmoni password. OIDC needs HTTPS (loopback HTTP locally) and never follows discovery redirects.
- Links are `href!` in `links.rs`. Forms work without JavaScript; DOM code lives in `console.js`, never a `raw!`. Creating something opens the side panel (`?create=…`).
- Logging is `tracing` via `telmoni-log`; no `println!`, `eprintln!` or `dbg!` outside tests, xtask, build scripts and the browser suite. Never log secrets or PII (tokens, codes, cookies, emails, names, paths, IPs, form text): log ids. Log a failure once, where it is known; security events use `target: "telmoni_security"`.
- App behavior changes update `README.md` and the guide in `crates/docs/src/app/docs/article.rs` (listed in `docs.rs`) together. The server build generates the bundled guides.
- Comments say why in a line or two; history goes in the commit. Scratch goes in `/tmp/telmoni/`. No guard script or lint for a problem that isn't happening.

## UI
- Tokens live in `crates/console/style/main.css`, each colour once with `light-dark()`; mirror token changes in `dev/dex-theme` and the site. Check light, dark and sharp corners (sharp is square everywhere).
- Sizes: single-line controls and public actions 32px high, 12px between actions and between fields and Save; public header buttons 44px; headers 60px everywhere, including short screens; console and docs rails 288px.
- Corners: 8px for controls, links, inputs, cards, menus, search, the assistant and the splash terminal; 4px for popup rows and compact details. No pills.
- Gutters: console pages, create panels, the assistant and docs align with the header at every width; cards inset dividers by the content gutter; the splash uses an 84rem frame with 12/40/64px gutters.
- Brand: 24px TM mark and wordmark, 12px apart, in console and docs headers. The mark toggles the rail (showing the toggle on hover or focus, never hiding the mark); the wordmark links to the public home.
- Rail: scrollable without a visible scrollbar, soft shadow and visible right divider (mobile too), edge clickable with a directional cursor and no highlight. Workspace switcher (outlined building) at the top after the header divider, account at the bottom; both span the rail width with matching curves and even gutters and icon spacing, expanded or collapsed. The workspace settings button sits flush right in its row. The account button shows just the name, sized like a rail link; its menu aligns icons and labels with the rail's columns, starts at the button's left edge and may extend past the rail. Soft gray hover, stronger shade for the current page only. Icons one size in header, rail and menus.
- Header: search centered over its results, rail open or collapsed; Search, Assistant, Notifications and Account as icons (account unboxed), Docs in the account menu, the waiting count on the account icon. The Search shortcut works without showing its keys in the rail; shortcut letters center by cap height. The Assistant button's touch target matches its neighbours, with a centered 16px icon.
- Popups and search: one solid background, 2px gaps between rows matching the rail's responsive gap, no dividers, left edges aligned with their buttons, 12px inner gutters; a bottom action fills the width and follows the lower corners. Appearance submenu is half its parent's width, left-aligned when stacked. Searching dims the console, keeps the default cursor over the backdrop and shows input focus without a blue box.
- Public pages: no header, except a page the home page's header links to, which keeps it; each ends with the splash page's footer, Dex's login included. The sign-in page matches the Dex login card; the Dex card centers the wordmark above the form. Theme and corners share one cookie pair across site, sign-in and console; their switches sit 12px apart. The header GitHub link is 20px, 12px from the next button, unchanged on hover. Keep the splash CLI grid as square dots with amber accents, following Light, Dark and System; the selected terminal tab keeps its amber bar.
- Docs: no top bar; rail rows, menus and gutters match the console; guide text sits on the page background and scrolls under its title row, which stays and fades it out like every header; Copy page with its dropdown (copy formats, ChatGPT with web search and the guide's Markdown link, Claude, Gemini; paste-only chats get the question copied first) is the only floating control; the shared footer follows each guide.
- The site preview linked from the console builds once: restart it before judging a site change.

## Gotchas
- Dex's one redirect URI is `http://127.0.0.1:3000/auth/callback`: another `PORT` breaks local sign-in.
- Tasks that start services copy `.env.example` to `.env` if missing: check `.env` first, and ask if it isn't there.
- A layout or page title must not fail: their errors skip the error boundary.
- `crates/router-tests` is its own crate: depending on `topcoat-asset` changes the paths Topcoat's macros generate.
- The browser suite finds rows by `data-email`, `data-role` and `data-workspace`: keep them.

## Git
- Commit only when asked, with `git commit -s` as the developer, never an agent. No branches, worktrees, pushes or pull requests.
- Conventional commits (`feat:`, `fix:`, `refactor:`, `docs:`, `chore:`), 1–5 lines: a subject, then up to three lines of why. No file lists, test output, trailers but the sign-off, or agent signature (`Co-authored-by`, "Generated with", agent or model names).

## Lessons
One line per correction, newest last; one that hardens into a rule moves up.
- A small change comes back in minutes: focused tests, then one full check. Offer extras (browser run, screenshots, review) instead of doing them.
- Use published dependencies; accept duplicate-version warnings over maintaining a fork.
- Keep ARCHITECTURE.md about the server: it covers the CLI only through the routes it uses.
- A rename covers every `.env.example` and any value named after the renamed thing, changing `.env`'s key by name.
- A control the user names after a style change is usually one the change missed: compare it with its neighbours in both themes, and ask if the remark could mean leave it.
- Keep the splash page and guides in `crates/docs`. The hosted deployment adds only its account billing and public pricing pages to the console router.
- For server-only work, put required CLI changes and their verification steps in a review under `scratch/`.
- Keep the development website on the console listener. Run `cargo xtask docs dev` only when working on the website alone.
- Self-hosted servers open the console at `/`: the Docker image, the Helm chart and `.env.example` set `DISABLE_WEBSITE=true`. With `false`, the splash is at `/` and the console at `/auth`.
- This repository is for self-hosters. Payments, plans and prices live only in the hosted deployment's repository: moving them out of here never means deleting them there.
- “The agent” is the console's Assistant window, open to every workspace: keep it. Only the docs pages go without an assistant.
- Offer Sign up, its link and its route, only where the provider has a sign-up screen and account sign-ups are open. Where people are added by hand, Sign in is the only way in.
- Every tab shows the site's icon (`icon.svg`, `favicon.ico`), the sign-in provider's page included, never the padded app icon.
- Signed in, public pages show Console in place of Sign in, and Sign out in place of Sign up: one button where Sign up isn't offered, two where it is.
- Keep the route table in `crates/api/src/v1.rs` and group handler functions with their payload types by OpenAPI resource in `crates/api/src/handlers/`.
- `SECURITY.md`, `CONTRIBUTING.md`, the code of conduct and the issue and pull request templates come from the organisation's `.github` repository, linked from the README: add none here, and check what GitHub resolves before calling one missing.
