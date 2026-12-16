(() => {
  if (window.__rustBrowserMcp) return;

  const INTERACTIVE_SELECTOR = [
    "a[href]",
    "button",
    "input",
    "textarea",
    "select",
    "[role='button']",
    "[role='link']",
    "[role='tab']",
    "[role='menuitem']",
    "[role='checkbox']",
    "[role='radio']",
    "[role='switch']",
    "[contenteditable='true']",
    "[contenteditable='']"
  ].join(",");

  let refCounter = 0;

  function postIpc(msg) {
    if (window.ipc && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(JSON.stringify(msg));
    }
  }

  function isVisible(el) {
    if (!el || !(el instanceof Element)) return false;
    const style = window.getComputedStyle(el);
    if (style.display === "none" || style.visibility === "hidden" || parseFloat(style.opacity) === 0) {
      return false;
    }
    const rect = el.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  }

  function cleanText(str, maxLen) {
    const cleaned = String(str || "").replace(/\s+/g, " ").trim();
    if (maxLen && cleaned.length > maxLen) return cleaned.slice(0, maxLen) + "…";
    return cleaned;
  }

  function resolveTarget(args) {
    if (args.ref) {
      const byRef = document.querySelector(`[data-rbm-ref="${CSS.escape(String(args.ref))}"]`);
      if (byRef) return byRef;
      throw new Error(`Element ref "${args.ref}" not found. Run browser_snapshot again.`);
    }
    if (args.selector) {
      const bySel = document.querySelector(String(args.selector));
      if (bySel) return bySel;
      throw new Error(`Element matching selector "${args.selector}" not found.`);
    }
    throw new Error("Either ref or selector is required.");
  }

  function setNativeValue(el, value) {
    const proto = el instanceof HTMLTextAreaElement
      ? HTMLTextAreaElement.prototype
      : el instanceof HTMLInputElement
      ? HTMLInputElement.prototype
      : null;
    const descriptor = proto && Object.getOwnPropertyDescriptor(proto, "value");
    if (descriptor && typeof descriptor.set === "function") {
      descriptor.set.call(el, value);
    } else {
      el.value = value;
    }
  }

  function doSnapshot(args) {
    const compact = args.compact !== false;
    const maxElements = Math.min(Math.max(Number(args.maxElements) || 120, 10), 500);
    const root = args.selector ? document.querySelector(String(args.selector)) : document.body;
    if (!root) {
      throw new Error(`Snapshot scope selector "${args.selector}" not found.`);
    }

    refCounter = 0;
    const nodes = Array.from(root.querySelectorAll(INTERACTIVE_SELECTOR));
    const elements = [];

    for (const el of nodes) {
      if (elements.length >= maxElements) break;
      if (!isVisible(el)) continue;

      refCounter += 1;
      const ref = `e${refCounter}`;
      el.setAttribute("data-rbm-ref", ref);

      const tag = el.tagName.toLowerCase();
      const type = tag === "input" ? (el.getAttribute("type") || "text").toLowerCase() : undefined;
      const isPassword = type === "password";
      const label = cleanText(
        el.getAttribute("aria-label") ||
        el.getAttribute("placeholder") ||
        el.getAttribute("title") ||
        (el.labels && el.labels[0] ? el.labels[0].innerText : "") ||
        el.innerText ||
        el.textContent,
        100
      );

      if (compact) {
        let line = `${ref} ${tag}`;
        if (type) line += `[${type}]`;
        if (label) line += ` "${label}"`;
        if (tag === "a" && el.getAttribute("href")) {
          line += ` -> ${cleanText(el.getAttribute("href"), 140)}`;
        }
        if (tag === "input" || tag === "textarea" || tag === "select") {
          if (isPassword) {
            line += ` [masked len=${(el.value || "").length}]`;
          } else if (type === "checkbox" || type === "radio") {
            line += el.checked ? " [checked]" : " [unchecked]";
          } else if (el.value) {
            line += ` val="${cleanText(el.value, 80)}"`;
          }
        }
        if (el.disabled) line += " [disabled]";
        elements.push(line);
      } else {
        const rect = el.getBoundingClientRect();
        const item = {
          ref,
          tag,
          type,
          role: el.getAttribute("role") || undefined,
          id: el.id || undefined,
          name: el.getAttribute("name") || undefined,
          label,
          href: tag === "a" ? el.href : undefined,
          disabled: !!el.disabled,
          rect: {
            x: Math.round(rect.x),
            y: Math.round(rect.y),
            w: Math.round(rect.width),
            h: Math.round(rect.height)
          }
        };
        if (isPassword) {
          item.masked = true;
          item.valueLength = (el.value || "").length;
        } else if (type === "checkbox" || type === "radio") {
          item.checked = !!el.checked;
        } else if ("value" in el && el.value) {
          item.value = cleanText(el.value, 120);
        }
        elements.push(item);
      }
    }

    if (compact) {
      return {
        url: location.href,
        title: document.title,
        scope: args.selector || "body",
        count: elements.length,
        truncated: nodes.length > elements.length,
        tree: elements.join("\n")
      };
    }

    return {
      url: location.href,
      title: document.title,
      scope: args.selector || "body",
      count: elements.length,
      truncated: nodes.length > elements.length,
      elements
    };
  }

  function doReadPage(args) {
    const maxChars = Math.min(Math.max(Number(args.maxChars) || 12000, 200), 60000);
    const root = args.selector ? document.querySelector(String(args.selector)) : document.body;
    if (!root) {
      throw new Error(`Scope selector "${args.selector}" not found.`);
    }
    const raw = root.innerText || root.textContent || "";
    const normalized = raw.replace(/\r\n/g, "\n").replace(/\n{3,}/g, "\n\n").trim();
    const truncated = normalized.length > maxChars;
    return {
      url: location.href,
      title: document.title,
      text: truncated ? normalized.slice(0, maxChars) : normalized,
      length: normalized.length,
      truncated
    };
  }

  function doClick(args) {
    const el = resolveTarget(args);
    el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    el.focus?.();
    const rect = el.getBoundingClientRect();
    const cx = rect.left + rect.width / 2;
    const cy = rect.top + rect.height / 2;
    for (const evType of ["pointerdown", "mousedown", "pointerup", "mouseup"]) {
      el.dispatchEvent(new MouseEvent(evType, { bubbles: true, cancelable: true, clientX: cx, clientY: cy, view: window }));
    }
    el.click();
    return {
      clicked: true,
      tag: el.tagName.toLowerCase(),
      label: cleanText(el.getAttribute("aria-label") || el.innerText || el.value, 80),
      url: location.href
    };
  }

  function doType(args) {
    const el = resolveTarget(args);
    const text = String(args.text ?? "");
    const clear = args.clear !== false;
    el.scrollIntoView({ block: "center", behavior: "instant" });
    el.focus();

    if (el.isContentEditable) {
      if (clear) el.textContent = "";
      el.textContent = clear ? text : (el.textContent || "") + text;
      el.dispatchEvent(new InputEvent("input", { bubbles: true, data: text, inputType: "insertText" }));
    } else {
      const next = clear ? text : String(el.value || "") + text;
      setNativeValue(el, next);
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    }

    if (args.submit) {
      el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", keyCode: 13, bubbles: true, cancelable: true }));
      el.dispatchEvent(new KeyboardEvent("keyup", { key: "Enter", code: "Enter", keyCode: 13, bubbles: true }));
      if (el.form && typeof el.form.requestSubmit === "function") {
        el.form.requestSubmit();
      }
    }

    const isPassword = el.tagName.toLowerCase() === "input" && (el.type || "").toLowerCase() === "password";
    return {
      typed: true,
      masked: isPassword,
      valueLength: text.length
    };
  }

  function doFillForm(args) {
    const fields = Array.isArray(args.fields) ? args.fields : [];
    const filled = [];
    for (const f of fields) {
      const res = doType({ ref: f.ref, selector: f.selector, text: f.value ?? "", clear: f.clear !== false, submit: false });
      filled.push({ ref: f.ref || null, selector: f.selector || null, ...res });
    }
    let submitted = false;
    if (args.submitRef || args.submitSelector) {
      doClick({ ref: args.submitRef, selector: args.submitSelector });
      submitted = true;
    }
    return { filledCount: filled.length, submitted, fields: filled };
  }

  function doSelect(args) {
    const el = resolveTarget(args);
    if (el.tagName.toLowerCase() !== "select") {
      throw new Error("Target element is not a <select>.");
    }
    let matched = false;
    for (const opt of Array.from(el.options)) {
      if ((args.value !== undefined && opt.value === String(args.value)) ||
          (args.label !== undefined && cleanText(opt.textContent) === cleanText(args.label))) {
        el.value = opt.value;
        matched = true;
        break;
      }
    }
    if (!matched) {
      throw new Error("Matching <option> not found.");
    }
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
    return { selectedValue: el.value };
  }

  function doHover(args) {
    const el = resolveTarget(args);
    el.scrollIntoView({ block: "center", behavior: "instant" });
    const rect = el.getBoundingClientRect();
    const opts = { bubbles: true, cancelable: true, clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2, view: window };
    el.dispatchEvent(new MouseEvent("pointerover", opts));
    el.dispatchEvent(new MouseEvent("mouseover", opts));
    el.dispatchEvent(new MouseEvent("mouseenter", opts));
    return { hovered: true };
  }

  function doScroll(args) {
    const target = args.selector ? document.querySelector(String(args.selector)) : window;
    if (!target) throw new Error(`Scroll container "${args.selector}" not found.`);
    const dx = Number(args.deltaX) || 0;
    const dy = Number(args.deltaY) || (args.direction === "up" ? -500 : args.direction === "down" ? 500 : 0);
    if (target === window) {
      window.scrollBy({ left: dx, top: dy, behavior: "instant" });
      return { scrollX: Math.round(window.scrollX), scrollY: Math.round(window.scrollY) };
    } else {
      target.scrollBy({ left: dx, top: dy, behavior: "instant" });
      return { scrollLeft: Math.round(target.scrollLeft), scrollTop: Math.round(target.scrollTop) };
    }
  }

  function doPressKey(args) {
    const key = String(args.key || "");
    if (!key) throw new Error("key is required.");
    const el = (args.ref || args.selector) ? resolveTarget(args) : (document.activeElement || document.body);
    const opts = {
      key,
      bubbles: true,
      cancelable: true,
      ctrlKey: !!args.ctrlKey,
      shiftKey: !!args.shiftKey,
      altKey: !!args.altKey,
      metaKey: !!args.metaKey
    };
    el.dispatchEvent(new KeyboardEvent("keydown", opts));
    el.dispatchEvent(new KeyboardEvent("keypress", opts));
    el.dispatchEvent(new KeyboardEvent("keyup", opts));
    return { pressed: key };
  }

  function doWaitFor(args) {
    const timeoutMs = Math.min(Math.max(Number(args.timeoutMs) || 5000, 100), 20000);
    if (args.delayMs) {
      const ms = Math.min(Math.max(Number(args.delayMs), 50), 10000);
      return new Promise((resolve) => setTimeout(() => resolve({ waitedMs: ms }), ms));
    }
    const selector = args.selector ? String(args.selector) : null;
    const text = args.text ? String(args.text) : null;
    const start = Date.now();
    return new Promise((resolve, reject) => {
      function check() {
        const selOk = !selector || !!document.querySelector(selector);
        const textOk = !text || (document.body && (document.body.innerText || "").includes(text));
        if (selOk && textOk) {
          resolve({ matched: true, elapsedMs: Date.now() - start });
          return;
        }
        if (Date.now() - start >= timeoutMs) {
          reject(new Error(`Timed out after ${timeoutMs}ms waiting for ${selector || text || "condition"}.`));
          return;
        }
        setTimeout(check, 100);
      }
      check();
    });
  }

  async function runSingle(action, args) {
    switch (action) {
      case "snapshot": return doSnapshot(args || {});
      case "read_page": return doReadPage(args || {});
      case "click": return doClick(args || {});
      case "type": return doType(args || {});
      case "fill_form": return doFillForm(args || {});
      case "select": return doSelect(args || {});
      case "hover": return doHover(args || {});
      case "scroll": return doScroll(args || {});
      case "press_key": return doPressKey(args || {});
      case "wait_for": return await doWaitFor(args || {});
      default: throw new Error(`Unknown DOM action: ${action}`);
    }
  }

  async function doBatch(args) {
    const steps = Array.isArray(args.steps) ? args.steps : [];
    const compactOutput = args.compactOutput !== false;
    const out = [];
    for (let i = 0; i < steps.length; i++) {
      const s = steps[i];
      const action = String(s.action || "").replace(/^browser_/, "");
      const res = await runSingle(action, s);
      if (compactOutput) {
        if (i + 1 === steps.length || action === "snapshot" || action === "read_page") {
          out.push({ action, result: res });
        } else {
          out.push({ action, ok: true });
        }
      } else {
        out.push({ action, result: res });
      }
    }
    return { steps: out };
  }

  async function dispatch(requestId, action, args) {
    try {
      const result = action === "batch" ? await doBatch(args || {}) : await runSingle(action, args || {});
      postIpc({ type: "dom_result", requestId, ok: true, result });
    } catch (err) {
      postIpc({ type: "dom_result", requestId, ok: false, error: err && err.message ? err.message : String(err) });
    }
  }

  const HUD_HOST_ID = "__rbm_login_hud__";

  function detectAuthWall() {
    try {
      const href = location.href || "";
      const path = (location.pathname || "").toLowerCase();
      const host = (location.hostname || "").toLowerCase();

      // 1. CAPTCHA / anti-bot challenge
      const captchaEl = document.querySelector(
        "iframe[src*='recaptcha'], iframe[src*='hcaptcha'], iframe[src*='turnstile'], .g-recaptcha, .h-captcha, .cf-turnstile, [data-sitekey]"
      );
      if (captchaEl && isVisible(captchaEl)) {
        return { authRequired: true, kind: "captcha", url: href, title: document.title || "" };
      }

      // 2. 2FA / OTP verification
      const otpInput = document.querySelector(
        "input[autocomplete='one-time-code'], input[name*='otp' i], input[name*='2fa' i], input[name*='totp' i], input[id*='approvals_code' i]"
      );
      const is2faUrl = /\/(checkpoint|two[-_]?factor|2fa|mfa|verify|challenge)\b/i.test(path);
      if ((otpInput && isVisible(otpInput)) || (is2faUrl && document.querySelector("input[type='text'], input[type='tel'], input[type='number']"))) {
        return { authRequired: true, kind: "2fa", url: href, title: document.title || "" };
      }

      // 3. Password login form
      const pwInputs = Array.from(document.querySelectorAll("input[type='password'], input[autocomplete='current-password']")).filter(isVisible);
      const isSettingsPage = /\/(settings|account|profile|preferences|change[-_]?password|security)\b/i.test(path);
      const isAuthHost =
        host === "accounts.google.com" ||
        host === "login.microsoftonline.com" ||
        host === "login.live.com" ||
        host === "appleid.apple.com" ||
        host === "auth0.com" ||
        host.endsWith(".auth0.com");
      const isAuthPath = /\/(login|signin|sign-in|log-in|auth|oauth|sso|session)\b/i.test(path);

      if (pwInputs.length > 0 && (!isSettingsPage || isAuthPath || isAuthHost)) {
        return { authRequired: true, kind: "login", url: href, title: document.title || "" };
      }

      // 4. Multi-step OAuth / email-first login screens (e.g. Google/Microsoft/SSO)
      if (isAuthHost || isAuthPath) {
        const idInput = document.querySelector(
          "input[type='email'], input[name='email' i], input[name='username' i], input[name='identifier' i], input[autocomplete='username']"
        );
        if (idInput && isVisible(idInput)) {
          return { authRequired: true, kind: "login", url: href, title: document.title || "" };
        }
      }
    } catch (_) {}
    return { authRequired: false };
  }

  function hideLoginHud() {
    const existing = document.getElementById(HUD_HOST_ID);
    if (existing) existing.remove();
  }

  function showLoginHud(opts) {
    hideLoginHud();
    const kind = (opts && opts.kind) || "login";
    const reason = (opts && opts.reason) || (
      kind === "2fa"
        ? "2FA / verification required — complete below"
        : kind === "captcha"
        ? "Human verification required — complete below"
        : "Login required — sign in below"
    );

    const host = document.createElement("div");
    host.id = HUD_HOST_ID;
    host.style.cssText = "position:fixed;inset:0;z-index:2147483647;pointer-events:none;";
    const shadow = host.attachShadow({ mode: "closed" });

    const style = document.createElement("style");
    style.textContent =
      ".frame{position:fixed;inset:0;pointer-events:none;box-shadow:inset 0 0 0 3px rgba(245,158,11,0.9),inset 0 0 18px 2px rgba(245,158,11,0.22);}" +
      ".wrap{position:fixed;top:12px;inset-inline:12px;display:flex;justify-content:center;pointer-events:none;}" +
      ".pill{display:inline-flex;align-items:center;gap:10px;padding:7px 12px 7px 14px;border-radius:999px;" +
      "background:rgba(20,22,32,0.96);border:1px solid rgba(245,158,11,0.8);box-shadow:0 6px 20px rgba(0,0,0,0.35);" +
      "color:#f8fafc;font:600 12.5px/1.3 'Segoe UI',system-ui,sans-serif;pointer-events:auto;}" +
      ".dot{width:9px;height:9px;border-radius:50%;background:#fbbf24;box-shadow:0 0 0 3px rgba(251,191,36,0.25);flex-shrink:0;}" +
      ".msg{max-width:360px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}" +
      ".btn{border-radius:999px;padding:4px 11px;font:650 11.5px/1.2 'Segoe UI',system-ui,sans-serif;cursor:pointer;}" +
      ".done{border:1px solid rgba(52,211,153,0.8);background:rgba(6,95,70,0.85);color:#d1fae5;}" +
      ".done:hover{background:rgba(4,120,87,0.95);}" +
      ".stop{border:1px solid rgba(244,63,94,0.65);background:rgba(136,19,55,0.6);color:#fecdd3;}" +
      ".stop:hover{background:rgba(159,18,57,0.8);}";

    const frame = document.createElement("div");
    frame.className = "frame";

    const wrap = document.createElement("div");
    wrap.className = "wrap";

    const pill = document.createElement("div");
    pill.className = "pill";

    const dot = document.createElement("span");
    dot.className = "dot";

    const msg = document.createElement("span");
    msg.className = "msg";
    msg.textContent = reason;

    const doneBtn = document.createElement("button");
    doneBtn.type = "button";
    doneBtn.className = "btn done";
    doneBtn.textContent = "Done · Resume AI";
    doneBtn.addEventListener("click", () => {
      hideLoginHud();
      postIpc({ type: "hud_resume" });
    });

    const stopBtn = document.createElement("button");
    stopBtn.type = "button";
    stopBtn.className = "btn stop";
    stopBtn.textContent = "Stop AI";
    stopBtn.addEventListener("click", () => {
      hideLoginHud();
      postIpc({ type: "hud_stop" });
    });

    pill.append(dot, msg, doneBtn, stopBtn);
    wrap.appendChild(pill);
    shadow.append(style, frame, wrap);
    (document.documentElement || document.body).appendChild(host);
  }

  let authReportedForUrl = "";
  function checkAndReportAuth() {
    const res = detectAuthWall();
    if (res.authRequired && authReportedForUrl !== res.url) {
      authReportedForUrl = res.url;
      postIpc({
        type: "auth_required",
        kind: res.kind,
        url: res.url,
        title: res.title
      });
    }
  }

  function notifyDomReady() {
    postIpc({ type: "dom_ready", url: location.href });
    checkAndReportAuth();
    // Re-check once after SPA hydration for React/JS login forms
    setTimeout(checkAndReportAuth, 450);
  }
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", notifyDomReady, { once: true });
  } else {
    notifyDomReady();
  }

  Object.defineProperty(window, "__rustBrowserMcp", {
    value: Object.freeze({ dispatch, showLoginHud, hideLoginHud, detectAuthWall }),
    writable: false,
    configurable: false
  });
})();
