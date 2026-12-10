//! Just enough of the Chrome DevTools protocol to drive pages: launch a
//! headless Chrome, open isolated pages (each its own cookie jar), navigate,
//! evaluate script, type. What the pages report (uncaught exceptions,
//! `console.error`, failed loads) is kept per page, so a run
//! can insist there was none.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, Stream, StreamExt};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    sync::{mpsc, oneshot},
};
use tokio_tungstenite::tungstenite::{self, Message};

/// Ctrl, in `press_with`'s bitmask of modifiers.
pub const CTRL: u8 = 2;

/// How long `wait_for` waits.
const WAIT: Duration = Duration::from_secs(15);

/// Script refusing what a person could not press, an element `e` that is
/// missing, not shown or disabled, by saying which.
const PRESSABLE: &str = "if (!e) return 'matches nothing'; \
    if (!e.checkVisibility({ visibilityProperty: true, opacityProperty: true })) return 'is not shown'; \
    if (e.matches(':disabled') || e.closest('[inert]')) return 'is disabled';";

/// Calls waiting for Chrome's reply, by id: `None` once its connection is
/// gone, so no call waits for a reply that cannot come.
type Pending = Arc<Mutex<Option<HashMap<u64, oneshot::Sender<Result<Value>>>>>>;

pub struct Browser {
    _child: Child,
    _profile: TempDir,
    out: mpsc::UnboundedSender<String>,
    pending: Pending,
    next_id: AtomicU64,
    pages: Arc<Mutex<Pages>>,
    /// What `new_page` opened since `close_pages`, to picture and to close.
    opened: Mutex<Opened>,
}

#[derive(Default)]
struct Opened {
    contexts: Vec<String>,
    sessions: Vec<String>,
}

/// What the pages showed and reported, by DevTools session.
#[derive(Default)]
struct Pages {
    shown: HashMap<String, Shown>,
    problems: Vec<Problem>,
}

/// Chrome's loader identifies a document across HTTP redirects.
#[derive(Default)]
struct Shown {
    has_page: bool,
    loader: String,
    expected_missing: HashSet<String>,
    loaded: HashSet<String>,
    documents: HashMap<String, (String, u64)>,
}

impl Shown {
    fn found(&mut self) -> Result<bool> {
        let (request, status) = self
            .documents
            .get(&self.loader)
            .context("no response for the current main document")?;
        match status {
            200 => Ok(true),
            404 => {
                self.expected_missing.insert(request.clone());
                Ok(false)
            }
            status => bail!("unexpected HTTP status {status} reading the page"),
        }
    }
}

/// Something a page reported, and where the page was.
struct Problem {
    session: String,
    message: &'static str,
    request: Option<String>,
}

impl Pages {
    fn record(&mut self, session: &str, method: &str, params: &Value) {
        let shown = self.shown.entry(session.to_owned()).or_default();
        let (message, request) = match method {
            "Page.frameNavigated" if params["frame"]["parentId"].is_null() => {
                shown.has_page = params["frame"]["url"]
                    .as_str()
                    .is_some_and(|url| !url.is_empty() && url != "about:blank");
                if let Some(loader) = params["frame"]["loaderId"].as_str() {
                    loader.clone_into(&mut shown.loader);
                }
                return;
            }
            "Page.lifecycleEvent" if params["name"] == "load" => {
                if let Some(loader) = params["loaderId"].as_str() {
                    shown.loaded.insert(loader.to_owned());
                }
                return;
            }
            "Network.responseReceived" if params["type"] == "Document" => {
                if let (Some(loader), Some(request), Some(status)) = (
                    params["loaderId"].as_str(),
                    params["requestId"].as_str(),
                    params["response"]["status"].as_u64(),
                ) {
                    shown
                        .documents
                        .insert(loader.to_owned(), (request.to_owned(), status));
                }
                return;
            }
            "Runtime.exceptionThrown" => (script_error(&params["exceptionDetails"]), None),
            "Runtime.consoleAPICalled" if params["type"] == "error" => ("console.error", None),
            "Log.entryAdded" if params["entry"]["level"] == "error" => {
                let entry = &params["entry"];
                if entry["source"] == "network" {
                    (
                        "network load failed",
                        entry["networkRequestId"].as_str().map(str::to_owned),
                    )
                } else {
                    ("browser reported an error", None)
                }
            }
            _ => return,
        };
        self.problems.push(Problem {
            session: session.to_owned(),
            message,
            request,
        });
    }

    /// Only a missing document the scenario checked is an expected failure.
    fn take(&mut self, sessions: &[String]) -> Vec<String> {
        std::mem::take(&mut self.problems)
            .into_iter()
            .filter(|problem| {
                !problem.request.as_ref().is_some_and(|request| {
                    self.shown
                        .get(&problem.session)
                        .is_some_and(|shown| shown.expected_missing.contains(request))
                })
            })
            .map(
                |problem| match sessions.iter().position(|s| s == &problem.session) {
                    Some(i) => format!("page {}: {}", i + 1, problem.message),
                    None => problem.message.to_owned(),
                },
            )
            .collect()
    }
}

/// A throwaway Chrome profile directory, removed when dropped.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Only the OS can tell whether a candidate on PATH can actually execute.
fn start_chrome(profile: &Path) -> Result<Child> {
    let start = |binary: &Path| {
        Command::new(binary)
            .args([
                "--headless=new",
                "--no-sandbox",
                "--disable-gpu",
                "--no-first-run",
                "--window-size=1280,800",
                "--remote-debugging-port=0",
            ])
            .arg(format!("--user-data-dir={}", profile.display()))
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
    };
    if let Some(path) = std::env::var_os("CHROME") {
        return start(Path::new(&path)).context("starting the configured Chrome");
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    for name in [
        "google-chrome-stable",
        "google-chrome",
        "chromium",
        "chromium-browser",
        "chrome",
    ] {
        for dir in std::env::split_paths(&path) {
            match start(&dir.join(name)) {
                Ok(child) => return Ok(child),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e).context("starting Chrome"),
            }
        }
    }
    bail!("no executable Chrome or Chromium found; install one or set CHROME")
}

impl Browser {
    pub async fn launch() -> Result<Self> {
        let profile = std::env::temp_dir().join(format!("telmoni-e2e-{}", std::process::id()));
        let mut child = start_chrome(&profile)?;

        // Chrome prints the DevTools address on stderr once it is ready.
        let mut lines = BufReader::new(child.stderr.take().expect("piped")).lines();
        let ws_url = tokio::time::timeout(Duration::from_secs(20), async {
            while let Some(line) = lines.next_line().await? {
                if let Some(url) = line.strip_prefix("DevTools listening on ") {
                    return Ok(url.trim().to_owned());
                }
            }
            Err(anyhow!("Chrome exited before it was ready"))
        })
        .await
        .context("waiting for Chrome")??;
        // Keep draining stderr so Chrome never blocks on a full pipe.
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });

        let (socket, _) = tokio_tungstenite::connect_async(&ws_url)
            .await
            .context("connecting to Chrome")?;
        let (mut sink, stream) = socket.split();
        let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Some(text) = out_rx.recv().await {
                if sink.send(Message::text(text)).await.is_err() {
                    break;
                }
            }
        });

        let pending: Pending = Arc::new(Mutex::new(Some(HashMap::new())));
        let pages: Arc<Mutex<Pages>> = Arc::default();
        tokio::spawn(read(stream, pending.clone(), pages.clone()));

        Ok(Self {
            _child: child,
            _profile: TempDir(profile),
            out,
            pending,
            next_id: AtomicU64::new(0),
            pages,
            opened: Mutex::default(),
        })
    }

    async fn call(&self, session: Option<&str>, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap()
            .as_mut()
            .context("Chrome connection closed")?
            .insert(id, tx);
        let mut message = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = session {
            message["sessionId"] = json!(session);
        }
        self.out
            .send(message.to_string())
            .map_err(|_| anyhow!("Chrome connection closed"))?;
        tokio::time::timeout(Duration::from_secs(30), rx)
            .await
            .with_context(|| format!("{method} timed out"))?
            .map_err(|_| anyhow!("Chrome connection closed"))?
    }

    /// A new page in its own browser context: its own cookies and storage, so
    /// two pages are two different people. `close_pages` closes it.
    pub async fn new_page(&self) -> Result<Page<'_>> {
        let context = self
            .call(
                None,
                "Target.createBrowserContext",
                json!({"disposeOnDetach": true}),
            )
            .await?;
        let context = context["browserContextId"]
            .as_str()
            .context("no browser context id")?
            .to_owned();
        self.opened.lock().unwrap().contexts.push(context.clone());
        let target = self
            .call(
                None,
                "Target.createTarget",
                json!({ "url": "about:blank", "browserContextId": context }),
            )
            .await?;
        let attached = self
            .call(
                None,
                "Target.attachToTarget",
                json!({ "targetId": target["targetId"], "flatten": true }),
            )
            .await?;
        let session = attached["sessionId"]
            .as_str()
            .context("no session id")?
            .to_owned();
        self.opened.lock().unwrap().sessions.push(session.clone());
        let page = Page {
            browser: self,
            session,
        };
        for domain in ["Page", "Runtime", "Network", "Log"] {
            page.call(&format!("{domain}.enable"), json!({})).await?;
        }
        page.call("Page.setLifecycleEventsEnabled", json!({ "enabled": true }))
            .await?;
        Ok(page)
    }

    /// Save a picture of each page opened since `close_pages` that has shown
    /// something, as `target/e2e/<name>.png`, then `<name>-2.png`…, and say
    /// what was saved, by page number.
    pub async fn screenshots(&self, name: &str) -> Vec<String> {
        let sessions = self.opened.lock().unwrap().sessions.clone();
        let mut lines = Vec::new();
        let mut saved = 0;
        for (index, session) in sessions.into_iter().enumerate() {
            let visited = self
                .pages
                .lock()
                .unwrap()
                .shown
                .get(&session)
                .is_some_and(|shown| shown.has_page);
            if !visited {
                continue;
            }
            let path = match saved {
                0 => format!("target/e2e/{name}.png"),
                n => format!("target/e2e/{name}-{}.png", n + 1),
            };
            match self.capture(&session, &path).await {
                Ok(()) => {
                    saved += 1;
                    lines.push(format!("page {} screenshot: {path}", index + 1));
                }
                Err(e) => lines.push(format!("page {} screenshot failed: {e:#}", index + 1)),
            }
        }
        lines
    }

    pub fn page_problems(&self) -> Vec<String> {
        let opened = self.opened.lock().unwrap();
        self.pages.lock().unwrap().take(&opened.sessions)
    }

    /// Closing a context also closes targets that failed before attachment.
    pub async fn close_pages(&self) -> Vec<String> {
        let opened = std::mem::take(&mut *self.opened.lock().unwrap());
        let mut problems = Vec::new();
        for context in opened.contexts {
            let closed = self
                .call(
                    None,
                    "Target.disposeBrowserContext",
                    json!({ "browserContextId": context }),
                )
                .await;
            if let Err(e) = closed {
                problems.push(format!("a page did not close: {e:#}"));
            }
        }
        let mut pages = self.pages.lock().unwrap();
        problems.extend(pages.take(&opened.sessions));
        for session in &opened.sessions {
            pages.shown.remove(session);
        }
        problems
    }

    async fn capture(&self, session: &str, path: &str) -> Result<()> {
        let shot = self
            .call(
                Some(session),
                "Page.captureScreenshot",
                json!({ "format": "png" }),
            )
            .await?;
        let png = STANDARD.decode(shot["data"].as_str().context("no picture in the reply")?)?;
        if let Some(dir) = Path::new(path).parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        std::fs::write(path, png).with_context(|| format!("writing {path}"))
    }
}

/// Hand each reply to its call and keep what the pages report; once the
/// connection ends, fail every call still waiting.
async fn read(
    mut stream: impl Stream<Item = Result<Message, tungstenite::Error>> + Unpin,
    pending: Pending,
    pages: Arc<Mutex<Pages>>,
) {
    while let Some(Ok(message)) = stream.next().await {
        if message.is_close() {
            break;
        }
        let Ok(text) = message.to_text() else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        if let Some(id) = value["id"].as_u64() {
            let reply = pending
                .lock()
                .unwrap()
                .as_mut()
                .and_then(|calls| calls.remove(&id));
            if let Some(reply) = reply {
                let result = match value.get("error") {
                    Some(error) => Err(anyhow!(
                        "DevTools error {}",
                        error["code"].as_i64().unwrap_or_default()
                    )),
                    None => Ok(value["result"].clone()),
                };
                let _ = reply.send(result);
            }
        } else if let (Some(session), Some(method)) =
            (value["sessionId"].as_str(), value["method"].as_str())
        {
            pages
                .lock()
                .unwrap()
                .record(session, method, &value["params"]);
        }
    }
    let waiting = pending.lock().unwrap().take();
    for (_, reply) in waiting.into_iter().flatten() {
        let _ = reply.send(Err(anyhow!("Chrome connection closed")));
    }
}

pub struct Page<'b> {
    browser: &'b Browser,
    session: String,
}

impl Page<'_> {
    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.browser.call(Some(&self.session), method, params).await
    }

    /// Evaluate `expression` in the page and return its value.
    pub async fn eval(&self, expression: &str) -> Result<Value> {
        let result = self
            .call(
                "Runtime.evaluate",
                json!({ "expression": expression, "awaitPromise": true, "returnByValue": true }),
            )
            .await?;
        if let Some(details) = result.get("exceptionDetails") {
            bail!("{}", script_error(details));
        }
        Ok(result["result"]["value"].clone())
    }

    /// Whether `expression` holds. It must give `true` or `false`: anything
    /// else (a typo's `undefined`) is an error, never a quiet no.
    pub async fn is(&self, expression: &str) -> Result<bool> {
        let value = self.eval(expression).await?;
        value
            .as_bool()
            .context("page script did not return a boolean")
    }

    /// Whether anything matches `selector`, shown or not.
    pub async fn exists(&self, selector: &str) -> Result<bool> {
        self.is(&format!(
            "document.querySelector({}) !== null",
            json!(selector)
        ))
        .await
    }

    /// The string `expression` gives; anything else is an error.
    pub async fn string(&self, expression: &str) -> Result<String> {
        match self.eval(expression).await? {
            Value::String(value) => Ok(value),
            _ => bail!("page script did not return a string"),
        }
    }

    /// Check whether the current main document was found, including after redirects.
    pub fn found(&self) -> Result<bool> {
        self.browser
            .pages
            .lock()
            .unwrap()
            .shown
            .get_mut(&self.session)
            .context("no main document")?
            .found()
    }

    pub async fn path(&self) -> Result<String> {
        self.string("location.pathname").await
    }

    pub async fn text(&self) -> Result<String> {
        self.string("document.body.innerText").await
    }

    /// Wait until the page is loaded and `expression` is `true`.
    pub async fn wait_for(&self, expression: &str, what: &str) -> Result<()> {
        self.wait_until(expression, what, WAIT).await
    }

    /// Wait until the page is loaded and holds an element matching `selector`.
    pub async fn wait_for_element(&self, selector: &str, what: &str) -> Result<()> {
        self.wait_for(
            &format!("document.querySelector({}) !== null", json!(selector)),
            what,
        )
        .await
    }

    /// The same, for as long as `deadline`. A failing script is tried again,
    /// since the page may be between documents; if time runs out, the last
    /// failure is named.
    pub async fn wait_until(&self, expression: &str, what: &str, deadline: Duration) -> Result<()> {
        // A document still arriving may hold only part of itself.
        let expression = format!("document.readyState === 'complete' && ({expression})");
        let mut last = None;
        let wait = async {
            loop {
                match self.is(&expression).await {
                    Ok(true) => return,
                    Ok(false) => {}
                    Err(e) => last = Some(e),
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        };
        if tokio::time::timeout(deadline, wait).await.is_ok() {
            return Ok(());
        }
        match last {
            Some(e) => bail!("timed out waiting for {what}: {e:#}"),
            None => bail!("timed out waiting for {what}"),
        }
    }

    /// An unrelated navigation can finish between issuing the command and
    /// its commit. Only this loader's load event completes the wait.
    pub async fn goto(&self, url: &str) -> Result<()> {
        let navigated = self.call("Page.navigate", json!({ "url": url })).await?;
        if navigated["errorText"].is_string() || navigated["isDownload"] == true {
            bail!("Chrome could not open the requested document");
        }
        let Some(loader) = navigated["loaderId"].as_str() else {
            return self
                .wait_for(
                    &format!(
                        "location.href === new URL({}, document.baseURI).href",
                        json!(url)
                    ),
                    "the same-document navigation",
                )
                .await;
        };
        tokio::time::timeout(WAIT, async {
            loop {
                if self
                    .browser
                    .pages
                    .lock()
                    .unwrap()
                    .shown
                    .get(&self.session)
                    .is_some_and(|s| s.loader == loader && s.loaded.contains(loader))
                {
                    return Ok(());
                }
                if self.browser.pending.lock().unwrap().is_none() {
                    bail!("Chrome connection closed");
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .context("timed out waiting for the requested document to load")?
    }

    /// Run `script`, which gives a string when it could not act, saying why,
    /// and fail with that string, naming `what` and where.
    async fn act(&self, script: &str, what: &str) -> Result<Value> {
        let start = Instant::now();
        loop {
            let value = self.eval(script).await?;
            match value.as_str() {
                // Panels enter from zero opacity just after a navigation.
                Some("is not shown") if start.elapsed() < Duration::from_secs(1) => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Some(problem) => bail!("{what} {problem}"),
                None => return Ok(value),
            }
        }
    }

    /// Type into the first shown element matching `selector`, as a person
    /// would: it must take the focus.
    pub async fn type_into(&self, selector: &str, text: &str) -> Result<()> {
        self.enter(selector, text, false).await
    }

    /// The same, in place of what the field held.
    pub async fn fill(&self, selector: &str, text: &str) -> Result<()> {
        self.enter(selector, text, true).await
    }

    async fn enter(&self, selector: &str, text: &str, replace: bool) -> Result<()> {
        let element = first_matching(selector);
        self.act(
            &format!(
                "(() => {{ const e = {element}; {PRESSABLE} if (e.readOnly) return 'is read-only'; e.focus(); if (document.activeElement !== e) return 'did not take the focus'; if ({replace}) e.value = ''; return null; }})()"
            ),
            "the requested field",
        )
        .await?;
        self.call("Input.insertText", json!({ "text": text }))
            .await?;
        Ok(())
    }

    /// Click the first shown element matching `selector`; one a person could
    /// not press (hidden, disabled) is refused.
    pub async fn click(&self, selector: &str) -> Result<()> {
        let element = first_matching(selector);
        self.click_element(&element, "the requested element").await
    }

    /// Click the first shown button whose text is `label`.
    pub async fn click_button(&self, label: &str) -> Result<()> {
        self.click_button_in("document", label).await
    }

    /// The same, within `scope`, a script giving an element.
    pub async fn click_button_in(&self, scope: &str, label: &str) -> Result<()> {
        let buttons = format!(
            "[...(({scope})?.querySelectorAll('button') ?? [])].filter(b => b.innerText.trim() === {})",
            json!(label)
        );
        self.click_element(
            &first_shown(&buttons),
            &format!("the button labelled {label:?}"),
        )
        .await
    }

    async fn click_element(&self, element: &str, what: &str) -> Result<()> {
        self.act(
            &format!("(() => {{ const e = {element}; {PRESSABLE} e.click(); return null; }})()"),
            what,
        )
        .await?;
        Ok(())
    }

    /// A person's click on the middle of the element: trusted input, so it
    /// opens what a script's `click()` cannot (a select's list).
    pub async fn press_on(&self, selector: &str) -> Result<()> {
        let (x, y) = self.middle(selector).await?;
        for kind in ["mouseMoved", "mousePressed", "mouseReleased"] {
            self.call(
                "Input.dispatchMouseEvent",
                json!({ "type": kind, "x": x, "y": y, "button": "left", "clickCount": 1 }),
            )
            .await?;
        }
        Ok(())
    }

    /// A person's mouse moved onto the middle of the element: trusted input,
    /// so what opens on hover (a submenu) opens.
    pub async fn hover(&self, selector: &str) -> Result<()> {
        let (x, y) = self.middle(selector).await?;
        self.call(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseMoved", "x": x, "y": y }),
        )
        .await?;
        Ok(())
    }

    /// The middle of the first shown element matching `selector`, scrolled
    /// into view; one a person could not press is refused.
    async fn middle(&self, selector: &str) -> Result<(f64, f64)> {
        let element = first_matching(selector);
        let middle = self
            .act(
                &format!(
                    "(() => {{ const e = {element}; {PRESSABLE} e.scrollIntoView({{ block: 'center' }}); const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; }})()"
                ),
                "the requested element",
            )
            .await?;
        let (Some(x), Some(y)) = (middle[0].as_f64(), middle[1].as_f64()) else {
            bail!("the requested element has no middle to press");
        };
        Ok((x, y))
    }

    /// Press and release a key, by its DOM name (`Escape`, `k`), at whatever
    /// has the focus.
    pub async fn press(&self, key: &str) -> Result<()> {
        self.press_with(key, 0).await
    }

    /// The same, holding modifiers: CDP's bitmask, as `CTRL`.
    pub async fn press_with(&self, key: &str, modifiers: u8) -> Result<()> {
        let code = match key.as_bytes() {
            [c] if c.is_ascii_alphabetic() => format!("Key{}", char::from(c.to_ascii_uppercase())),
            [c] if c.is_ascii_digit() => format!("Digit{}", char::from(*c)),
            [_] => String::new(),
            _ => key.to_owned(),
        };
        // Native dialog dismissal needs the virtual key, not just the DOM name.
        let key_code: u8 = match key {
            "Escape" => 27,
            "Enter" => 13,
            _ => 0,
        };
        for kind in ["keyDown", "keyUp"] {
            // Native button activation also needs the keypress generated by Enter's text.
            let text = if kind == "keyDown" && key == "Enter" && modifiers == 0 {
                "\r"
            } else {
                ""
            };
            self.call(
                "Input.dispatchKeyEvent",
                json!({
                    "type": kind, "key": key, "code": code, "modifiers": modifiers,
                    "windowsVirtualKeyCode": key_code, "text": text,
                }),
            )
            .await?;
        }
        Ok(())
    }

    /// Lay the page out at `width` × `height` CSS pixels, as a phone or a
    /// desktop window would.
    pub async fn viewport(&self, width: u32, height: u32) -> Result<()> {
        self.call(
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": width, "height": height, "deviceScaleFactor": 1, "mobile": width < 768 }),
        )
        .await?;
        Ok(())
    }

    /// Save a PNG of the page.
    pub async fn screenshot(&self, path: &str) -> Result<()> {
        self.browser.capture(&self.session, path).await
    }
}

fn first_matching(selector: &str) -> String {
    first_shown(&format!("document.querySelectorAll({})", json!(selector)))
}

/// Script: the first of `elements` (any iterable) that is shown, else the
/// first at all, for the refusal to name.
fn first_shown(elements: &str) -> String {
    format!(
        "(() => {{ const all = [...{elements}]; return all.find(e => e.checkVisibility({{ visibilityProperty: true, opacityProperty: true }})) ?? all[0]; }})()"
    )
}

// Exception descriptions can contain form values and invitation links.
fn script_error(details: &Value) -> &'static str {
    match details["exception"]["className"].as_str() {
        Some("TypeError") => "page script raised TypeError",
        Some("ReferenceError") => "page script raised ReferenceError",
        Some("SyntaxError") => "page script raised SyntaxError",
        _ => "page script raised an exception",
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Pages, Pending, read};

    /// A displayed refusal exempts just its request, even if another request has the same URL.
    #[test]
    fn a_page_answers_for_what_it_loads() {
        let mut pages = Pages::default();
        let sessions = ["s".to_owned()];
        for (loader, request, status, main) in [
            ("first", "a", 404, true),
            ("second", "b", 500, true),
            ("child", "c", 404, false),
            ("unchecked", "f", 404, true),
        ] {
            pages.record("s", "Network.responseReceived", &json!({
                "loaderId": loader, "requestId": request, "type": "Document", "response": {"status": status}
            }));
            let mut frame = json!({"loaderId": loader});
            if !main {
                frame["parentId"] = json!("main");
            }
            pages.record("s", "Page.frameNavigated", &json!({"frame": frame}));
            if loader == "first" {
                assert!(!pages.shown.get_mut("s").unwrap().found().unwrap());
            }
            if loader == "second" {
                assert!(pages.shown.get_mut("s").unwrap().found().is_err());
            }
        }
        for (id, url, expected_missing) in [
            ("a", "/new", true),
            ("b", "/new", false),
            ("c", "/new", false),
            ("d", "/new", false),
            ("e", "/favicon.ico", false),
            ("f", "/new", false),
        ] {
            pages.record(
                "s",
                "Log.entryAdded",
                &json!({"entry": {
                    "level": "error", "source": "network", "networkRequestId": id, "url": url
                }}),
            );
            let problems = pages.take(&sessions);
            if expected_missing {
                assert!(problems.is_empty());
            } else {
                assert_eq!(problems, ["page 1: network load failed"]);
            }
        }
        pages.record(
            "s",
            "Runtime.consoleAPICalled",
            &json!({"type": "error", "args": [{"value": "private marker"}]}),
        );
        assert_eq!(pages.take(&sessions), ["page 1: console.error"]);
        assert!(pages.take(&sessions).is_empty());
    }

    /// A close frame wakes callers even when TCP stays open.
    #[tokio::test]
    async fn a_closed_socket_wakes_calls() {
        let pending: Pending = Default::default();
        let (reply, waiting) = tokio::sync::oneshot::channel();
        *pending.lock().unwrap() = Some([(1, reply)].into());
        use futures_util::{StreamExt, stream};
        let stream = stream::iter([Ok(super::Message::Close(None))]).chain(stream::pending());
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            read(stream, pending.clone(), Default::default()),
        )
        .await
        .unwrap();
        assert!(waiting.await.unwrap().is_err());
        assert!(pending.lock().unwrap().is_none());
    }
}
