# Telmoni docs and public website

Run `cargo xtask docs dev` from the [workspace root](../..). It serves the home page and guides with live reload. The preview and static exporter run without a database or a running console.

## Routes and editing

| Public route | Source |
| --- | --- |
| `/` | [Home page and FAQ](src/app/splash.rs) |
| `/docs`, `/docs/{slug}` | [Navigation and titles](src/app/docs.rs) and [articles](src/app/docs/article.rs) |
| `/docs/export/{slug}.txt`, `/docs/export/{slug}.md` | [Article downloads](src/app/docs/corpus.rs) |
| `/llms.txt`, `/llms-full.txt`, `/sitemap.xml`, `/robots.txt` | [Public indexes and crawler rules](src/app.rs) |

Register a new guide in `PAGES` and add its path to `GUIDES` in the [docs tests](tests/docs.rs). The sidebar, overview, sitemap, downloads and assistant text all derive from that same list. Keep the terminal app's guides first and the server's in the last group: the server is optional. Only the standalone router lists the hosted service guide. Before publishing, check that `CONSOLE_URL` points to the hosted console and that it offers sign-up. Both [server mounts](src/embedded.rs), including the development preview, and the assistant text every server bundles omit this guide. Preview it with `cargo xtask docs dev`. A terminal guide describes the `telmoni` program in [its own repository](https://github.com/telmoni/telmoni), so check each command against that program's `--help` and its `/help` in a thread. The [text renderer](src/app/docs/corpus.rs) uses the article HTML for both text and Markdown.

The [self-hosted router](src/embedded.rs) serves the home page at `/`, guides, downloads, the sitemap and both llms files. `DISABLE_WEBSITE=true` turns them all off, as the Docker image, the Helm chart and `.env.example` do. Sign in goes straight to `/auth/sign-in` on the console, and Sign up to `/auth/sign-up` where the server offers it. The console owns its robots.txt and favicon. Keep the overview and `/docs/mcp` in the index. The console uses those addresses for its help links. The [server build](../server/build.rs) generates the assistant text from the public articles, so changes to guides also need the server tests.

## Browser behavior

[Links](src/links.rs) use Topcoat’s `href!` for internal routes. The server renders the pages and download links so they work without JavaScript. The [inline script](src/docs.js) applies the shared `telmoni_theme` and `telmoni_corners` cookies before paint and adds the guide copy tools, search and scroll fades. The rail's Search lists every guide without the script. With it, ⌘K or Ctrl K opens search. A field narrows the results by title, section and summary, then by the text of `/llms-full.txt`, fetched when search first opens. If that request fails, reopening search retries it. For someone signed in, Console takes the place of Sign in, and Sign out the place of Sign up where there is one. The integrated site renders them that way. The standalone site's script swaps them after asking the console’s `GET /auth/status`, on load and when the tab becomes visible.

Keep [colors and spacing](style/main.css) aligned with the [console](../console/style/main.css). This crate owns the [brand](src/components/brand.rs), [fonts](src/components/fonts.rs), [shared icons](src/components/shared_icons.rs) and the home page's [header](src/components/header.rs) for both apps. Their [asset build](../build_assets.rs) pins the icon sets.

## Preview and export

Set the following values in the shell when you want to override the defaults. The preview and exporter read public URLs from the process environment.

| Setting | Default | Used by |
| --- | --- | --- |
| `HOST` | `127.0.0.1` | Preview listener |
| `PORT` | `3000` | Preview listener |
| `SITE_URL` | `https://telmoni.com` | Canonical URLs, sitemap, downloads and assistant export |
| `CONSOLE_URL` | `https://cloud.telmoni.com` | Console and sign-in links |
| `FOOTER_LINKS` | None | Your own links in the footer, for example `Terms=https://example.com/terms,Status=https://status.example.com` |

For the two URLs, use HTTP or HTTPS origins without credentials or a path. A footer link takes a full address. Choose one development command. With `cargo xtask dev` and `DISABLE_WEBSITE=false` in `.env`, the website at `/` and console at `/auth` share one listener. With `cargo xtask docs dev`, the website runs alone with the homepage at `/`. Both default to port 3000.

Run `cargo xtask docs check` before publishing. The [exporter](src/export.rs) follows internal links, verifies responses and copies the current assets. Run `cargo xtask docs build` to export to an empty or absent `dist/` at the workspace root.

The [Pages workflow](../../.github/workflows/pages.yml) runs only when manually dispatched on `main`. It uses the same defaults unless the repository defines `SITE_URL`, `CONSOLE_URL` or `FOOTER_LINKS` as Actions variables. The export uses root-relative links. Configure the Pages custom domain to serve it at the root of `SITE_URL`. Check `/docs`, its downloads and `/_topcoat/` assets on that domain after publishing.

Rebuilding the [server](../server) updates its versioned guides and assistant text. The bundled export always uses the default public origins. Bundled citations link to local guides when the server hosts them and to the public site when the website is disabled. A custom assistant file keeps the URLs supplied by the operator.

## Twelve-Factor practices

| Factors | How they apply |
| --- | --- |
| I–II. Codebase and dependencies | The server workspace pins the Rust toolchain and dependencies. [CI](../../.github/workflows/ci.yml) and Pages read the Topcoat CLI version from the same lockfile. |
| III–IV. Configuration and backing services | [Settings](src/settings.rs) validates the two origins and the footer links. Only the browser needs the console for sign-in status. Rendering and export need no database or credentials. |
| V and X. Build, release, run and parity | Preview and export share a router. The manual workflow tests the docs and builds a release, then a separate job deploys the exported files. Pages serves the static files directly. |
| VI–IX. Processes, ports, concurrency and shutdown | [Preview processes](src/main.rs) are stateless. Run several on different ports. Topcoat drains requests on Ctrl+C or Unix SIGTERM. |
| XI–XII. Logs and one-off work | The preview and exporter write progress to stdout and errors to stderr. `telmoni-docs export <dir>` uses the preview binary, assets and public settings for a single run. |
