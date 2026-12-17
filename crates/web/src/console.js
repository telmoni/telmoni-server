// The console's page-wide behaviour, inlined into every page's head. Static and
// trusted: nothing here is built from data. Every listener sits on the
// document, so it keeps working as the runtime swaps pages in place, and each
// does nothing on a page without the elements it looks for.
(() => {
  const root = document.documentElement;
  const letterKeys = () => root.dataset.letterKeys !== "off";
  const toggle = (id) => document.getElementById(id)?.togglePopover();

  // ── keys ────────────────────────────────────────────────────────────────
  // ⌘K / Ctrl K search, ⌘J / Ctrl J the assistant, ⌘⇧K / Ctrl ⇧K the account
  // menu, ? the list of keys, `g` then a letter a navigation link (its
  // `data-key`), Escape the assistant (from inside it) or a side panel.
  let gAt = 0;
  document.addEventListener("keydown", (e) => {
    if (document.querySelector("dialog:modal")) return;
    const key = e.key.toLowerCase();
    const chord = e.metaKey || e.ctrlKey;
    if (chord && key === "k") {
      e.preventDefault();
      if (e.shiftKey) {
        toggle("account-menu");
      } else {
        const search = document.getElementById("search");
        if (search) {
          search.togglePopover();
          if (search.matches(":popover-open")) search.querySelector("input")?.focus();
        }
      }
      return;
    }
    if (chord && key === "j" && !e.shiftKey && !e.altKey) {
      const button = document.querySelector("[data-assistant-toggle]");
      if (!button) return;
      e.preventDefault();
      // From search it hands over: the two are the console's ways to ask.
      const search = document.getElementById("search");
      if (search?.matches(":popover-open")) {
        search.hidePopover();
        if (assistantShown()) {
          focusAssistant();
          return;
        }
      }
      button.click();
      return;
    }
    if (e.key === "Escape" && e.target.closest?.("#assistant")) {
      if (!document.querySelector("[popover]:popover-open")) {
        e.preventDefault();
        document.querySelector("[data-assistant-close]")?.click();
        document.querySelector("[data-assistant-toggle]")?.focus();
      }
      return;
    }
    if (e.key === "Escape" && document.querySelector("[data-slot=side-panel]")) {
      if (!document.querySelector("[popover]:popover-open")) {
        e.preventDefault();
        document.getElementById("side-panel-close")?.click();
      }
      return;
    }
    if (chord || e.altKey || e.target.closest("input, textarea, select, [contenteditable]")) return;
    if (!letterKeys()) return;
    if (e.key === "?") {
      toggle("shortcuts");
      return;
    }
    if (key === "g") {
      gAt = Date.now();
      return;
    }
    if (Date.now() - gAt < 1500) {
      gAt = 0;
      const row = document.querySelector(`#console-sidebar a[data-key="${CSS.escape(key)}"]`);
      if (row) {
        e.preventDefault();
        row.click();
      }
    }
  });

  // ── submenus ────────────────────────────────────────────────────────────
  // A row that opens a submenu (`[data-submenu]`, by its `popovertarget`)
  // opens it when a mouse points at it, as a press does; leaving both closes
  // it a moment later, so the pointer can cross the gap. Touch has no hover.
  let leaving = 0;
  const submenu = (el) => {
    const row = el?.closest?.("[data-submenu]");
    const menu = row
      ? document.getElementById(row.getAttribute("popovertarget"))
      : el?.closest?.("[popover]");
    const opener = menu && document.querySelector(`[data-submenu][popovertarget="${menu.id}"]`);
    return opener ? { row: opener, menu } : null;
  };
  document.addEventListener("pointerover", (e) => {
    if (e.pointerType !== "mouse") return;
    const over = submenu(e.target);
    if (!over) return;
    clearTimeout(leaving);
    if (e.target.closest("[data-submenu]") && !over.menu.matches(":popover-open")) {
      over.menu.showPopover({ source: over.row });
    }
  });
  document.addEventListener("pointerout", (e) => {
    if (e.pointerType !== "mouse") return;
    const left = submenu(e.target);
    if (!left || submenu(e.relatedTarget)?.menu === left.menu) return;
    clearTimeout(leaving);
    leaving = setTimeout(() => {
      if (left.menu.matches(":popover-open")) left.menu.hidePopover();
    }, 300);
  });

  // ── clicks ──────────────────────────────────────────────────────────────
  document.addEventListener("click", (e) => {
    // A menu's link followed: the page changes in place, so close the menu.
    const link = e.target.closest("a[href]");
    const menu = link?.closest("[popover]");
    if (menu?.matches(":popover-open")) menu.hidePopover();
    // A theme or corners switch (`form[data-preference]`): the page takes
    // it at once (the root class each segment names, `data-root-class`), and
    // every switch for it on the page shows it. Saving it is the switch's
    // own work (a procedure; a plain form without JavaScript).
    const choice = e.target.closest("form[data-preference] button[name]");
    if (choice) {
      const { name: field, value } = choice;
      // Control transitions are off (`data-switching`) until the new style
      // is computed, so every colour changes in the one frame and none lags.
      root.dataset.switching = "";
      for (const b of document.querySelectorAll(`form[data-preference="${field}"] button`)) {
        if (b.dataset.rootClass) root.classList.remove(b.dataset.rootClass);
        b.setAttribute("aria-pressed", String(b.value === value));
      }
      if (choice.dataset.rootClass) root.classList.add(choice.dataset.rootClass);
      getComputedStyle(root).opacity;
      delete root.dataset.switching;
    }
    // A copy button: its `data-copy` to the clipboard, and say so.
    const copy = e.target.closest("[data-copy]");
    if (copy) {
      const feedback = (message, duration = 5000) => {
        const said = copy.querySelector("[data-copied]");
        if (!said) return;
        said.textContent = message;
        said.hidden = false;
        setTimeout(() => (said.hidden = true), duration);
      };
      if (!navigator.clipboard) {
        feedback("Copy unavailable. Select the text and copy it manually.");
      } else {
        navigator.clipboard.writeText(copy.dataset.copy).then(
          () => feedback("Copied", 1500),
          () => feedback("Copy failed. Select the text and copy it manually."),
        );
      }
    }
  });

  // Start the clipboard write during the gesture, even when the article is still loading.
  const copyDoc = (link, question = "") => {
    const content = fetch(link.href).then(async (response) => {
      if (!response.ok) throw new Error("Could not load the page");
      const page = await response.text();
      return question ? question + "\n\n" + page : page;
    });
    if (typeof ClipboardItem !== "undefined" && navigator.clipboard.write) {
      const blob = content.then((text) => new Blob([text], { type: "text/plain" }));
      return navigator.clipboard.write([new ClipboardItem({ "text/plain": blob })]);
    }
    return content.then((text) => navigator.clipboard.writeText(text));
  };

  document.addEventListener("click", async (event) => {
    const link = event.target.closest("a[data-doc-copy]");
    if (!link || event.defaultPrevented || event.metaKey || event.ctrlKey || event.shiftKey ||
        event.altKey || !navigator.clipboard) return;
    event.preventDefault();
    const status = link.closest("[data-doc-tools]").querySelector("[data-doc-copy-status]");
    status.textContent = "";
    try {
      await copyDoc(link);
      status.textContent = "Page copied.";
    } catch {
      if (link.isConnected) location.assign(link.href);
    }
  });

  const manualQuestions = new WeakSet();
  document.addEventListener("submit", async (event) => {
    const form = event.target.closest("form[data-doc-question]");
    const button = event.submitter;
    if (!form || !button || manualQuestions.has(form) || !navigator.clipboard) return;
    event.preventDefault();
    const input = form.elements.question;
    const question = input.value.trim();
    if (!question) {
      input.value = "";
      input.reportValidity();
      return;
    }
    try {
      await copyDoc(form.closest("[data-doc-tools]").querySelector("[data-doc-text]"), question);
    } catch {
      if (form.isConnected) {
        manualQuestions.add(form);
        form.requestSubmit(button);
        manualQuestions.delete(form);
      }
      return;
    }
    if (form.isConnected) {
      const chat = document.createElement("a");
      chat.href = button.dataset.chatUrl;
      chat.rel = "noreferrer";
      chat.click();
    }
  });

  // The invitation link selects itself, ready to copy.
  document.addEventListener("focusin", (e) => {
    if (e.target.matches?.("[data-invite-link]")) e.target.select();
  });

  // ── search ──────────────────────────────────────────────────────────────
  // Filter the results as one types; Enter opens the first left showing.
  const results = () => [...document.querySelectorAll("#search-results a")];
  document.addEventListener("input", (e) => {
    if (e.target.id !== "search-input") return;
    const words = e.target.value.toLowerCase().split(/\s+/).filter(Boolean);
    let shown = 0;
    for (const a of results()) {
      a.hidden = !words.every((w) => a.dataset.search.includes(w));
      if (!a.hidden) shown += 1;
    }
    const none = document.getElementById("search-none");
    if (none) none.hidden = shown > 0;
    scheduleScrollEdges();
  });
  document.addEventListener("keydown", (e) => {
    if (e.target.id !== "search-input" || e.key !== "Enter") return;
    const first = results().find((a) => !a.hidden);
    if (first) {
      e.preventDefault();
      first.click();
    }
  });

  // ── assistant ───────────────────────────────────────────────────────────
  // The window over the page (`components/assistant_window.rs`) is the runtime's to open and
  // fill. Here: Enter to send, the focus as it opens, a conversation kept at
  // its end as it grows, and moving and sizing it. Where it floats outlives
  // the page (localStorage) and is drawn by a constructed stylesheet: the
  // runtime's page swaps reset every attribute, inline styles included, to
  // the server's, and never touch this.
  const assistant = () => document.getElementById("assistant");
  const assistantShown = () => assistant()?.hidden === false;
  const focusAssistant = () =>
    requestAnimationFrame(() => {
      if (!assistantShown()) return;
      const field = document.querySelector("#assistant [data-assistant-input]:not(:disabled)");
      (field ?? document.getElementById("assistant-window"))?.focus();
    });
  document.addEventListener("click", (e) => {
    if (e.target.closest("[data-assistant-toggle]")) focusAssistant();
    if (e.target.closest("#assistant a")) pinned = true;
  });

  // Enter sends, Shift+Enter breaks the line, and Enter that confirms an
  // input method's candidate does neither (Safari says so with keyCode 229).
  document.addEventListener("keydown", (e) => {
    if (e.key !== "Enter" || e.shiftKey || e.isComposing || e.keyCode === 229) return;
    if (!e.target.matches?.("[data-assistant-input]")) return;
    e.preventDefault();
    const send = e.target.form?.querySelector("[data-assistant-send]:not(:disabled)");
    if (send && e.target.value.trim()) e.target.form.requestSubmit(send);
  });

  // Kept at its end as it grows, unless scrolled up from there.
  let pinned = true;
  document.addEventListener(
    "scroll",
    (e) => {
      const el = e.target;
      if (el instanceof Element && el.matches("#assistant [data-assistant-scroll]")) {
        pinned = el.scrollHeight - el.scrollTop - el.clientHeight < 32;
      }
    },
    true,
  );
  document.addEventListener(
    "submit",
    (e) => {
      if (e.target.closest?.("#assistant")) pinned = true;
    },
    true,
  );
  const follow = () => {
    const log = document.querySelector("#assistant [data-assistant-log]");
    const scroller = log?.closest("[data-assistant-scroll]");
    if (scroller && pinned) scroller.scrollTop = scroller.scrollHeight;
    // Opened before its body arrived: the field takes the focus once it can.
    if (document.activeElement?.id === "assistant-window") {
      document.querySelector("#assistant [data-assistant-input]:not(:disabled)")?.focus();
    }
  };

  // Floating: kept wholly on screen, no smaller than its title bar and
  // composer need; a screen too small to float on gets it whole. The two
  // media queries are main.css's, written there the same.
  const STORE = "telmoni-assistant-window";
  const MIN = { width: 360, height: 420 };
  const FLOATS = "(min-width: 640px) and (min-height: 480px)";
  const WHOLE = "(max-width: 639.98px), (max-height: 479.98px)";
  const sheet = new CSSStyleSheet();
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  const clamp = (n, lo, hi) => Math.min(Math.max(n, lo), hi);
  const viewport = () => ({ width: root.clientWidth, height: root.clientHeight });
  const compact = () => !matchMedia(FLOATS).matches;
  const clampRect = (r, v) => {
    const width = clamp(r.width, Math.min(MIN.width, v.width), v.width);
    const height = clamp(r.height, Math.min(MIN.height, v.height), v.height);
    return {
      x: clamp(r.x, 0, v.width - width),
      y: clamp(r.y, 0, v.height - height),
      width,
      height,
    };
  };
  // A window sized from the left keeps its right edge, as a desktop's does,
  // and stops at the minimum rather than sliding.
  const resizeRect = (start, edge, dx, dy, v) => {
    const from = clampRect(start, v);
    const right = from.x + from.width;
    const bottom = from.y + from.height;
    const minWidth = Math.min(MIN.width, v.width);
    const minHeight = Math.min(MIN.height, v.height);
    let { x, y, width, height } = from;
    if (edge.includes("e")) width = clamp(from.width + dx, minWidth, v.width - from.x);
    if (edge.includes("w")) {
      width = clamp(from.width - dx, minWidth, right);
      x = right - width;
    }
    if (edge.includes("s")) height = clamp(from.height + dy, minHeight, v.height - from.y);
    if (edge.includes("n")) {
      height = clamp(from.height - dy, minHeight, bottom);
      y = bottom - height;
    }
    return { x, y, width, height };
  };
  // Storage disabled or full: it keeps its place while the page is open.
  let kept = null;
  try {
    const r = JSON.parse(localStorage.getItem(STORE) ?? "null");
    if (r && [r.x, r.y, r.width, r.height].every(Number.isFinite) && r.width > 0 && r.height > 0) {
      kept = r;
    }
  } catch {}
  let held = null;
  const draw = () => {
    const rules = [];
    const r = held ?? kept;
    if (r) {
      const { x, y, width, height } = clampRect(r, viewport());
      rules.push(
        `@media ${FLOATS} { #assistant:not([data-mode="full"]) { left: ${x}px; top: ${y}px; width: ${width}px; height: ${height}px; } }`,
      );
    }
    // A phone's keyboard covers the bottom of the screen, and the composer
    // with it: the window fills what it leaves.
    const visible = window.visualViewport;
    if (visible) {
      rules.push(
        `@media ${WHOLE} { #assistant#assistant { top: ${visible.offsetTop}px; height: ${visible.height}px; } }`,
      );
    }
    sheet.replaceSync(rules.join("\n"));
  };
  draw();
  window.addEventListener("resize", draw);
  window.visualViewport?.addEventListener("resize", draw);
  window.visualViewport?.addEventListener("scroll", draw);

  // Moved by its title bar, sized by its edges and corners (their
  // `data-assistant-edge`); the title bar's controls keep their presses.
  let gesture = null;
  document.addEventListener("pointerdown", (e) => {
    const win = assistant();
    if (!assistantShown() || win.dataset.mode === "full" || compact() || e.button !== 0) return;
    const edge = e.target.closest?.("[data-assistant-edge]")?.dataset.assistantEdge;
    if (!edge && (!e.target.closest?.("[data-assistant-bar]") || e.target.closest("a, button"))) {
      return;
    }
    const r = win.getBoundingClientRect();
    gesture = {
      kind: edge ?? "move",
      id: e.pointerId,
      x: e.clientX,
      y: e.clientY,
      start: { x: r.left, y: r.top, width: r.width, height: r.height },
    };
    win.dataset.held = "";
    e.target.setPointerCapture?.(e.pointerId);
    e.preventDefault();
  });
  document.addEventListener("pointermove", (e) => {
    if (gesture?.id !== e.pointerId) return;
    const dx = e.clientX - gesture.x;
    const dy = e.clientY - gesture.y;
    const v = viewport();
    const { start } = gesture;
    held =
      gesture.kind === "move"
        ? clampRect({ ...start, x: start.x + dx, y: start.y + dy }, v)
        : resizeRect(start, gesture.kind, dx, dy, v);
    draw();
  });
  // One write a gesture, not one a move.
  const release = (e) => {
    if (gesture?.id !== e.pointerId) return;
    gesture = null;
    assistant()?.removeAttribute("data-held");
    if (held) {
      kept = {
        x: Math.round(held.x),
        y: Math.round(held.y),
        width: Math.round(held.width),
        height: Math.round(held.height),
      };
      try {
        localStorage.setItem(STORE, JSON.stringify(kept));
      } catch {}
    }
    held = null;
    draw();
  };
  document.addEventListener("pointerup", release);
  document.addEventListener("pointercancel", release);
  // A double press on the title bar fills the screen, and back.
  document.addEventListener("dblclick", (e) => {
    if (compact() || !e.target.closest?.("[data-assistant-bar]") || e.target.closest("a, button")) {
      return;
    }
    document.querySelector("[data-assistant-size]")?.click();
  });

  // ── local time ──────────────────────────────────────────────────────────
  // `<time datetime=… data-local>` is written in UTC; with local time on,
  // it is shown in the browser's own zone, on load and as pages swap in.
  // `data-local="date"` shows the local day of that moment.
  const localize = () => {
    if (root.dataset.localTime !== "on") return;
    for (const t of document.querySelectorAll("time[data-local]:not([data-localized])")) {
      const at = new Date(t.dateTime);
      if (Number.isNaN(at.getTime())) continue;
      t.textContent =
        t.dataset.local === "date"
          ? at.toLocaleDateString(undefined, { dateStyle: "medium" })
          : at.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
      t.title = `${t.dateTime.replace("T", " ").replace("Z", "")} UTC`;
      t.dataset.localized = "";
    }
  };
  // Fades appear only at edges with content beyond them (`.scroll-fade` and
  // the docs page), including after swaps, filtering and a menu opening.
  const scrollEdges = () => {
    const edges = (element, scroller) => {
      element.toggleAttribute("data-scroll-before", scroller.scrollTop > 1);
      element.toggleAttribute("data-scroll-after", scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop > 1);
    };
    const shell = document.querySelector(".docs-shell");
    if (shell) edges(shell, document.scrollingElement);
    for (const scroller of document.querySelectorAll(".scroll-fade")) edges(scroller, scroller);
  };
  let scrollFrame;
  const scheduleScrollEdges = () => {
    if (scrollFrame) return;
    scrollFrame = requestAnimationFrame(() => {
      scrollFrame = undefined;
      scrollEdges();
    });
  };
  document.addEventListener("scroll", scheduleScrollEdges, { capture: true, passive: true });
  document.addEventListener("toggle", scheduleScrollEdges, true);
  window.addEventListener("resize", scheduleScrollEdges);
  document.fonts?.ready.then(scheduleScrollEdges);

  // A refused POST keeps its form visible without scripts; restore modality
  // after the page loads or the runtime replaces its contents.
  const enhance = () => {
    scheduleScrollEdges();
    localize();
    follow();
    for (const dialog of document.querySelectorAll("dialog[data-reopen-modal]")) {
      dialog.removeAttribute("data-reopen-modal");
      if (dialog.open) dialog.close();
      document.querySelector(`button[commandfor="${CSS.escape(dialog.id)}"][command="show-modal"]`)?.focus();
      dialog.showModal();
    }
  };
  const start = () => {
    enhance();
    new MutationObserver(enhance).observe(document.body, { childList: true, subtree: true });
  };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start);
  else start();
})();
