# Telmoni architecture

One Rust process serves the website, console, sign-in and the public HTTP API. Topcoat renders pages on the server; assets ship beside the binary. PostgreSQL holds accounts, sessions and, per workspace, members, invitations, API keys, the audit log and assistant conversations. The workspace assistant, when enabled, runs in the same process. There is no product in it yet: it is the part of an app that comes before one.

## One router

The `telmoni-server` package provides the [`telmoni-server` binary](crates/server/src/main.rs) and the [`telmoni_server` library](crates/server/src/lib.rs). The binary calls `telmoni_server::main` with `Parts::from_env`; other deployments pass their own parts. The [router factory](crates/server/src/router.rs) builds one listener's app for production and the in-process tests, with one application address, request log and `Auth` service.

| Crate | Owns |
| --- | --- |
| [telmoni-console](crates/console/src/lib.rs) | Browser routes and layouts, sign-in, device approval, OAuth consent, session cookies, the assistant window, static assets |
| [telmoni-api](crates/api/src/lib.rs) | [Public routes](crates/api/src/v1.rs), [handlers and payload types](crates/api/src/handlers), [request parsing and authentication](crates/api/src/request.rs) and [JSON responses and errors](crates/api/src/response.rs) |
| [telmoni-mcp](crates/mcp/src/lib.rs) | The MCP endpoint and tools, resource and authorization metadata, client registration, token exchange |

The console's [module router](crates/console/src/app.rs) discovers routes from the linked crates, including a deployment's own pages. The application address supplies verification and OAuth URLs. The console links to the MCP guide on the deployment’s external site or, when serving the website locally, at `/docs/mcp`. With neither site configured, it omits the link.

## Accounts and workspaces

A person signs in to an account. While workspace sign-ups are open (the newest `signup` row in `feature_flags` is on, or there is none; `AUTH_DISABLE_SIGNUP` closes account sign-ups), the server makes them a default workspace, and they can found more. Others join by invitation. The founder stays owner; `/workspaces/{id}` survives renames. The owner can delete an additional workspace; the default one goes with the account. [Workspace service](crates/auth/src/service.rs)

Membership is the only way in. Members read the member list. Owners and admins manage access, see invitations, and read the audit log when the deployment allows (**Manage**). Devices, also under **Manage**, shows each person their own signed-in devices. [Roles](crates/types/src/role.rs) · [Workspace pages](crates/console/src/app/_console/workspaces/workspace/_sections)

## Request boundaries

| Entry point | Authorization |
| --- | --- |
| Browser console | The sign-in provider verifies identity; the server tracks the attempt, sets a browser session and acts as that person. [Sign-in](crates/console/src/app/auth) · [Sessions](crates/console/src/guard.rs) |
| Public API, `/v1` | The one public API, for the CLI, the SDKs and any other client. `POST /v1/auth/browser-sign-ins` (no credential, nothing stored) names the page, `/device/browser`, where a signed-in person lets a client on their own computer sign in. Approving redirects to that client’s port on `127.0.0.1`, never any other address, with a code good once, for two minutes, and only with the verifier of its PKCE challenge. For a client elsewhere, `POST /v1/auth/device-codes` (no credential) issues a device code and user code for ten minutes. A signed-in person approves or denies at `/device`; an approval lapses if not collected within two minutes. `POST /v1/auth/token` trades an approved code, once, for a 90-day session bearer. Codes and bearers are stored as hashes. `GET /v1/auth/session` reads the identity. `DELETE /v1/auth/session` ends that session and returns 204 even if it already ended. Listing, creating and deleting workspaces and managing API keys require a live session. A deletion names the workspace by its ID and leaves confirming to the client. `GET /v1/workspaces/{workspace}` takes a workspace API key instead. Each session registers one device (`DeviceId` on its `sessions` row, optional name), which expires and signs out with it; last seen is marked at most once a minute. A write rechecks the session in its own transaction (`app.hold_device`), so a sign-out committed first refuses it. [Session and workspace routes](crates/api/src/v1.rs) · [Device page](crates/console/src/app/_console/device.rs) · [Browser approval](crates/console/src/app/_console/device/browser.rs) |
| MCP, `/mcp/{workspace}`, and `/oauth` | Stateless streamable HTTP, bearer = an MCP access token for that workspace only. Answers only this site's `Host`; like every route, refuses a browser's cross-site posts before routing, and sends no CORS headers. Rechecks token and membership per request. A 401 points to `/.well-known/oauth-protected-resource/mcp/{workspace}` (RFC 9728), which names this site's authorization server (RFC 8414). Clients register at `POST /oauth/register` (RFC 7591), public, with 1–5 redirects (HTTPS, loopback HTTP or an app scheme). A member approves on `/oauth/authorize`, which refuses frames and unknown clients or addresses. Approval issues a five-minute code bound to client, address, PKCE S256, workspace and browser session (`app.issue_mcp_code`). `POST /oauth/token` trades it once for a one-hour `tma_` token and a rotating `tmr_` refresh token within a 90-day grant; `resource` (RFC 8707) must name the grant's workspace. Hashes only; only `SECURITY DEFINER` functions read them. Grants hang off the membership, so leaving ends them. People revoke grants under Settings → Privacy; signing out of browsers leaves them. Unused registrations lapse after a day. [Endpoint](crates/mcp/src/endpoint.rs) · [OAuth](crates/mcp/src/oauth.rs) · [Consent](crates/console/src/app/_console/oauth/authorize.rs) · [Metadata](crates/mcp/src/metadata.rs) |
| [MCP tools](crates/mcp/src/tools.rs) | `get_workspace` reads the connected workspace’s ID and name and the member’s role. In the member's scoped transaction, `app.audit_mcp` locks the grant and records tool, actor and client; one event per successful call, committed with it. A deployment can refuse calls (`Entitlements::mcp_call_restriction`). |
| Public pages | With the website enabled, the self-hosted home page at `/` links directly to `/auth/sign-in`. The `/auth/sign-up` route and its links exist only when `Auth::offers_sign_up` is true at startup: the provider has a sign-up screen (OIDC discovery lists the `create` prompt) and account sign-ups are open. For someone signed in, Console takes the place of Sign in, and Sign out the place of Sign up: this server renders its own pages that way, and a separate public site's script asks `GET /auth/status`. The console entry at `/auth` opens the workspace, starts sign-in or displays a sign-out notice. The router serves the manifest, icons and robots.txt. `Parts::pages` supplies a deployment's external site links and assistant articles, and for pages of its own a settings row, public links, a stylesheet and the services their routes read (`with_settings_link`, `with_stylesheet`, `with_service`). Both `with_footer_link` and `with_navigation_link` add a link to every public footer. The latter also places it beside Docs in the home page header and mobile menu. `telmoni_server::ui` shares the console's controls and public page layout, whose `header` option puts that same header over the page it links to. robots.txt opens the footer links served here to search engines and nothing else. The published site takes its own footer links from `FOOTER_LINKS`. A restricted workspace's banner, and an audit log the deployment leaves out, link that settings page too, for the owner alone. [Routes](crates/console/src/app.rs) · [Pages](crates/console/src/pages.rs) |

Topcoat discovers the [public routes](crates/api/src/v1.rs) when the router is built. Each entry names a [resource module](crates/api/src/handlers) and its handler. Each module groups the operations for one OpenAPI tag and keeps their payload types beside them. Handler names use a verb and object in `snake_case`. OpenAPI uses the same names in `lowerCamelCase`.

## Tenancy and writes

`Auth::scoped` opens a transaction as `telmoni_app` with a transaction-local `app.person_id` (empty without an actor). Row-level security decides what it reads and writes. Cross-tenant steps, such as admitting an identity or accepting an invitation, are granted `SECURITY DEFINER` functions in `app`. [Scoped transactions](crates/auth/src/service.rs) · [Policies](crates/auth/migrations/20261112000000_initial.sql)

Two global tables operate outside row-level security. The application can read the sign-up switch in `feature_flags`, which only the owner writes. It has no direct access to `invitation_usage`. The invitation functions enforce sender and recipient limits across workspaces. [Access tests](crates/auth/tests/rls.rs)

A rename: console and service share `can(role, action)`; the service checks `Action::UpdateWorkspace` and the write restriction, and the update commits with its audit event.

Sign-in limits are shared through PostgreSQL: the source network is hashed with an installation salt into a bucket, each step locks its bucket for the rolling minute, and the transaction ends before any provider call.

Assistant admission checks for a replay, then reserves a slot under a transaction lock covering slot and daily allowance; turn, slot and usage receipt commit together. A worker frees its slot on finish, stop or deletion; a lost worker's slot expires at its deadline.

## Deployments

A deployment supplies `Parts`: sign-in, mail and entitlements. With mail, deleting an account with a verified address takes a mailed 6-digit code, stored salted and hashed; `Parts::deletion_code_required` demands it of every account. Entitlements set the workspace cap (checked on founding, counting the account's first workspace, made yet or not), write restriction and audit access. `Entitlements::account_deleting` is asked inside an account's deletion, before anything of theirs is touched: a refusal keeps the account, and locks taken on its connection last until the commit. `Entitlements::admit_deletion` is asked first, before the deletion takes a connection, and what it gives is held until the deletion ends: a deployment that waits on a provider there bounds how many wait at once. Restricted workspaces keep the exits AGENTS.md lists. [Assembly](crates/server/src/lib.rs) · [Contracts](crates/auth/src/seam.rs)

Self-hosted uses `NoLimits`, with optional OIDC (discovered at startup, verified email required) and SMTP; invitations can also be shared by link. PostgreSQL needs pgvector, for the assistant's guide search. [Self-hosting](README.md#self-host)

The [pre-release cutover](dev/chassis-upgrade.md) moves retained rows to a fresh schema. The prior build's audit vocabulary and stored Assistant citations differ. Its answers may include workspace content that must stay out of new chat requests.

1. **Migrate.** `telmoni-server migrate` with the owner's `DATABASE_URL` applies the core schema, then the deployment's, and exits. The Helm chart runs it as a pre-install/upgrade Job. [Chart](deploy/charts/telmoni/README.md)
2. **Serve.** Connects with `APP_DATABASE_URL`, checks migration versions and checksums (core, then deployment), and refuses a login that is superuser, `BYPASSRLS` or in the owner's role. [Startup](crates/server/src/startup.rs) · [Checks](crates/auth/src/store.rs)

## Website and guides

The [docs crate](crates/docs/README.md) owns the home page, guide content and static export. Its own router resolves page links and renders the layout. The self-hosted [assembly](crates/server/src/lib.rs) mounts the [website](crates/docs/src/embedded.rs) at `/` and `/docs`, including downloads, the sitemap and both llms files, unless `DISABLE_WEBSITE` is true, as the Docker image, the Helm chart and `.env.example` set it. Only the requested path, whether the reader is signed in and the deployment's footer links enter the site router. The look at the session stops after a second, so these pages open without the database. The console owns `/auth`, the manifest and the crawler policy. With the website off, or at an address of its own, the console is at `/`.

[The server build](crates/server/build.rs) renders `/llms-full.txt` at the canonical public origin into Cargo's output directory. Only the standalone router includes the hosted service guide. Both website mounts and the bundled text omit it. Search uses the current site's guide list and fetches that site's `/llms-full.txt` on first use. The binary includes it as `telmoni_server::BUNDLED_DOCS`. No listener, external site, database or release export is needed to generate the text. The docs preview and export keep their asset catalog in `target/docs` so they cannot overwrite the console bundle.

## Workspace assistant

The Assistant button in every console page opens a window over it (⌘J or Ctrl J). It answers from the guides and the conversation so far. It knows the workspace's name and the asker's role, and changes nothing.

It reads nothing else of the workspace: no members, invitations or audit events. The session and membership are rechecked right before the model is called. An answer stores the sources it cites by number.

The assistant is off while `AGENT_MODEL_PROVIDER` is unset or blank. Saved conversations stay readable and still expire. When enabled, it searches the guides by text and embedding and answers with the operator's model. Citations point to this server's guides where it serves them and to the public site otherwise. A custom `AGENT_DOCS_FILE` is read once at startup and keeps its own citation URLs. Its text stays out of the guide routes. Conversations belong to their author in a workspace; progress lives in PostgreSQL so an answer outlives its request, and shutdown stops active answers. [Sources](crates/console/src/pages.rs) · [Retrieval](crates/agent/src/docs.rs) · [Lifecycle](crates/agent/src/lib.rs)

## API contract

The [OpenAPI contract](crates/api/openapi.json) describes the public operations. CI compares it with the explicit route inventory, checks request examples and validates actual router exchanges against its schema vocabulary. Deployments run the same inventory against their mounted routes. Workspace listings use membership order and an opaque `next` UUID unique to that membership. Leaving and rejoining invalidates the old anchor. The JSON error code identifies the action to take, with protocol-specific errors during device polling.

## Workspace API keys

A workspace can have several API keys. Owners and admins (`Action::ManageApiKeys`) manage them under Manage → API keys or with a device-approved session at [`/v1/workspaces/{workspace}/api-keys`](crates/api/src/v1.rs). GET lists keys, POST issues one and DELETE on `/{key}` revokes it. The secret has a distinct prefix and appears once. The app role cannot read the hash. Revocation also reserves an unseen ID against a late issuance. Keys depend on the granting membership. Departure, demotion and account deletion revoke each live key. `app.revoke_member_keys` audits each revocation in that transaction. Removing the membership clears the issuer and retains the spent key IDs. Rotating a key requires a new ID. Restrictions block issuing while preserving reads and revocation.

A request with a key calls `app.open_credential` with the token hash, which locks the active key and its membership and names the one workspace it opens. `GET /v1/workspaces/{workspace}` is the only route that takes one today: build a product's routes for applications the same way. [Credentials](crates/auth/src/service/credentials.rs)

## Logging

[Request logging](crates/server/src/request_log.rs) keeps one request ID across form rewrites; operational logs are `tracing` events with IDs; audit events are database rows with their own policies. [Logging](crates/log/src/lib.rs) · [Audit actions](crates/types/src/audit.rs)

## Development and verification

`cargo xtask dev` serves the same paths as the self-hosted release under Topcoat with live reload. Only deployments with a website at an address of its own use `/website` for a development preview. Run `cargo xtask docs dev` to work on the website alone.

Service tests cover workspace operations, database tests row visibility, grants and locking, and router tests sessions, permissions and pages over in-process HTTP. `cargo xtask check` is the gate; `cargo xtask e2e` empties the dev database and needs approval. A deployment runs that browser suite with scenarios of its own through `telmoni_e2e::run`. [Auth tests](crates/auth/tests) · [RLS tests](crates/auth/tests/rls.rs) · [Router tests](crates/router-tests/tests/routes.rs) · [Browser suite](crates/e2e/src/lib.rs)
