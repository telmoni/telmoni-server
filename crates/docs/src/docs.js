// The site's behaviour, inlined into every page's head. Static and trusted:
// nothing here is built from data. Each feature looks for its own controls.
(() => {
  const root = document.documentElement;

  // A tab can outlive a sign-in or sign-out in another tab.
  let statusRequest;
  const refreshSiteLinks = async () => {
    const links = document.querySelector("[data-sign-in-status]");
    if (!links || document.hidden) return;
    statusRequest?.abort();
    statusRequest = new AbortController();
    let signedIn = false;
    try {
      const response = await fetch(links.dataset.signInStatus, {
        credentials: "include",
        redirect: "error",
        referrerPolicy: "no-referrer",
        signal: statusRequest.signal,
      });
      signedIn = response.ok && (await response.json()) === true;
    } catch (error) {
      if (error.name === "AbortError") return;
    }
    for (const link of document.querySelectorAll("[data-signed-in]")) {
      link.hidden = link.dataset.signedIn !== String(signedIn);
    }
  };
  document.addEventListener("visibilitychange", refreshSiteLinks);
  window.addEventListener("pageshow", refreshSiteLinks);

  // ── the look ────────────────────────────────────────────────────────────
  // Read the console's appearance cookies in the head, before the first paint.
  const show = (field, value) => {
    if (field === "theme") {
      root.classList.toggle("light", value === "light");
      root.classList.toggle("dark", value === "dark");
    } else if (field === "corners") {
      root.classList.toggle("theme-sharp", value === "sharp");
    }
    for (const button of document.querySelectorAll(`[data-preference="${field}"] button`)) {
      button.setAttribute("aria-pressed", String(button.value === value));
    }
  };
  const refreshAppearance = () => {
    let saved;
    try {
      saved = document.cookie.split(/;\s*/);
    } catch {
      return;
    }
    const read = (prefix) => saved.findLast((c) => c.startsWith(prefix))?.slice(prefix.length);
    const theme = read("telmoni_theme=");
    const corners = read("telmoni_corners=");
    show("theme", theme === "light" || theme === "dark" ? theme : "system");
    show("corners", corners === "sharp" ? "sharp" : "rounded");
  };
  refreshAppearance();
  window.addEventListener("pageshow", (e) => {
    if (e.persisted) refreshAppearance();
  });
  window.addEventListener("focus", refreshAppearance);
  // Going back shows the page, not the phone menu it was left from.
  window.addEventListener("pagehide", () => {
    document.querySelector(".site-menu")?.removeAttribute("open");
  });
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) refreshAppearance();
  });
  document.addEventListener("click", (e) => {
    const choice = e.target.closest("[data-preference] button");
    if (!choice) return;
    const field = choice.closest("[data-preference]").dataset.preference;
    // Control transitions are off (`data-switching`) until the new style is
    // computed, so every colour changes in the one frame and none lags.
    root.dataset.switching = "";
    show(field, choice.value);
    getComputedStyle(root).opacity;
    delete root.dataset.switching;
    try {
      // Match the console's cookie scope for a console on an HTTPS subdomain.
      const status = document.querySelector("[data-sign-in-status]")?.dataset.signInStatus;
      const secure = location.protocol === "https:";
      let cookie = `telmoni_${field}=${choice.value}; Path=/; Max-Age=31536000; SameSite=Lax`;
      if (secure) cookie += "; Secure";
      if (secure && status?.startsWith("https://") &&
          new URL(status).hostname.endsWith("." + location.hostname)) {
        cookie += `; Domain=${location.hostname}`;
      }
      document.cookie = cookie;
    } catch {
      // Storage refused (a private window, say): the choice lasts for this page.
    }
  });

  // The static guides navigate by whole pages. Keep the rail choice in this tab.
  try {
    if (sessionStorage.getItem("docs-collapsed") === "true") root.dataset.docsCollapsed = "";
  } catch {
    // The sidebar still works when browser storage is unavailable.
  }

  // ── the docs' tools ─────────────────────────────────────────────────────
  const guidePrompt = "What are the key points of this Telmoni guide? Summarize them briefly and use the guide to answer my follow-up questions.";

  // Start the clipboard write during the gesture, even when the page's text
  // is still loading.
  const copyDoc = (link, prompt = "") => {
    const content = fetch(link.href).then(async (response) => {
      if (!response.ok) throw new Error("Could not load the page");
      const text = await response.text();
      return prompt ? prompt + "\n\n" + text : text;
    });
    if (typeof ClipboardItem !== "undefined" && navigator.clipboard.write) {
      const blob = content.then((text) => new Blob([text], { type: "text/plain" }));
      return navigator.clipboard.write([new ClipboardItem({ "text/plain": blob })]);
    }
    return content.then((text) => navigator.clipboard.writeText(text));
  };

  // Keep focus here until the clipboard write succeeds. A slow download
  // can outlast the browser's allowance for opening a new tab on a click.
  const setupPasteChat = (menu, link, hint) => {
    let ready = false;
    const reset = () => {
      ready = false;
      hint.textContent = "Paste and send the copied prompt";
    };
    reset();
    menu.addEventListener("beforetoggle", reset);
    link.addEventListener("click", async (event) => {
      if (event.defaultPrevented) return;
      if (ready) {
        menu.hidePopover();
        return;
      }
      event.preventDefault();
      if (link.hasAttribute("aria-busy")) return;
      link.setAttribute("aria-busy", "true");
      hint.textContent = "Copying the prompt and guide…";
      try {
        await copyDoc(menu.querySelector("[data-doc-text]"), guidePrompt);
      } catch {
        hint.textContent = "Copy failed. Click to open without the guide.";
        ready = true;
        return;
      } finally {
        link.removeAttribute("aria-busy");
      }
      if (!menu.matches(":popover-open")) return;
      ready = true;
      hint.textContent = "Prompt copied. Click to open the chat.";
      if (navigator.userActivation?.isActive) link.click();
    });
  };

  const setupGuideChats = (menu) => {
    for (const link of menu.querySelectorAll("[data-doc-chat]")) {
      if (link.dataset.docChat === "link") {
        link.addEventListener("click", () => menu.hidePopover());
      } else if (navigator.clipboard) {
        setupPasteChat(menu, link, link.querySelector("[data-chat-hint]"));
      }
    }
  };

  // A copy link opens its file when there is no clipboard, or a modifier
  // asks for the link itself.
  document.addEventListener("click", async (event) => {
    const link = event.target.closest("a[data-doc-copy]");
    if (!link || event.defaultPrevented || event.metaKey || event.ctrlKey || event.shiftKey ||
        event.altKey || !navigator.clipboard) return;
    event.preventDefault();
    const tools = link.closest("[data-doc-tools]");
    const status = tools.querySelector("[data-doc-copy-status]");
    status.textContent = "";
    try {
      await copyDoc(link);
      status.textContent = "Page copied.";
      const primary = tools.querySelector(".doc-split a");
      primary.dataset.copied = "";
      link.closest("[popover]")?.hidePopover();
      setTimeout(() => delete primary.dataset.copied, 2000);
    } catch {
      if (link.isConnected) location.assign(link.href);
    }
  });

  // ── scroll fades ────────────────────────────────────────────────────────
  const scrollEdges = () => {
    for (const scroller of document.querySelectorAll(".scroll-fade")) {
      scroller.toggleAttribute("data-scroll-before", scroller.scrollTop > 1);
      scroller.toggleAttribute("data-scroll-after", scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop > 1);
    }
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

  const setupDocsSidebar = (sidebar) => {
    // As in the console, a mouse can move from Appearance into its submenu.
    // Touch and keyboard use the native popover button.
    const appearance = sidebar.querySelector('[popovertarget="appearance-menu"]');
    const submenu = document.getElementById("appearance-menu");
    appearance.hidden = false;
    submenu.addEventListener("toggle", (event) => {
      if (event.newState === "open") appearance.scrollIntoView({ block: "nearest" });
    });
    let leaving;
    for (const element of [appearance, submenu]) {
      element.addEventListener("pointerenter", (event) => {
        if (event.pointerType !== "mouse") return;
        clearTimeout(leaving);
        if (element === appearance && !submenu.matches(":popover-open")) {
          submenu.showPopover({ source: appearance });
        }
      });
      element.addEventListener("pointerleave", (event) => {
        if (event.pointerType !== "mouse") return;
        leaving = setTimeout(() => {
          if (submenu.matches(":popover-open")) submenu.hidePopover();
        }, 300);
      });
    }

    const toggle = document.getElementById("docs-toggle");
    const revealGuide = () => {
      sidebar.querySelector('[aria-current="page"]')?.scrollIntoView({ block: "nearest" });
    };
    const updateToggle = () => {
      const collapsed = root.hasAttribute("data-docs-collapsed");
      toggle.setAttribute("aria-expanded", String(!collapsed));
      toggle.title = collapsed ? "Expand navigation" : "Collapse navigation";
      toggle.setAttribute("aria-label", toggle.title);
      revealGuide();
      scheduleScrollEdges();
    };
    toggle.disabled = false;
    updateToggle();
    toggle.addEventListener("click", () => {
      const collapsed = root.toggleAttribute("data-docs-collapsed");
      updateToggle();
      try {
        sessionStorage.setItem("docs-collapsed", String(collapsed));
      } catch {
        // The choice lasts for this page.
      }
    });
    sidebar.addEventListener("toggle", revealGuide);
    matchMedia("(min-width: 48rem)").addEventListener("change", () => {
      for (const menu of sidebar.querySelectorAll(".docs-menu:popover-open")) menu.hidePopover();
      sidebar.hidePopover();
      revealGuide();
    });
  };

  const start = () => {
    refreshAppearance();
    for (const element of document.querySelectorAll("[data-preference]")) {
      element.hidden = false;
    }
    const sidebar = document.getElementById("docs-sidebar");
    if (sidebar) setupDocsSidebar(sidebar);
    const copy = document.getElementById("docs-copy");
    if (copy) setupGuideChats(copy);
    scheduleScrollEdges();
  };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start);
  else start();
})();
