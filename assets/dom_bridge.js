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
    "[role='combobox']",
    "[role='option']",
    "[role='listbox']",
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
    if (style.display === "none" || style.visibility === "hidden") {
      return false;
    }
    const rect = el.getBoundingClientRect();
    if (parseFloat(style.opacity) > 0 && rect.width > 0 && rect.height > 0) {
      return true;
    }
    // Modern UI libraries visually hide native radio/checkbox inputs behind styled labels.
    if (el instanceof HTMLInputElement && (el.type === "radio" || el.type === "checkbox")) {
      const target = (el.labels && el.labels[0]) || el.parentElement;
      if (target && target !== el) {
        const tStyle = window.getComputedStyle(target);
        const tRect = target.getBoundingClientRect();
        return tStyle.display !== "none" && tStyle.visibility !== "hidden" && parseFloat(tStyle.opacity) > 0 && tRect.width > 0 && tRect.height > 0;
      }
    }
    return false;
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

    // Clear previous refs globally so scoped snapshots never collide with earlier refs.
    document.querySelectorAll("[data-rbm-ref]").forEach((el) => el.removeAttribute("data-rbm-ref"));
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
        const role = el.getAttribute("role");
        let line = `${ref} ${tag}`;
        if (type) line += `[${type}]`;
        else if (role) line += `[role=${role}]`;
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
        if (el.hasAttribute("aria-expanded")) line += ` [expanded=${el.getAttribute("aria-expanded")}]`;
        if (el.hasAttribute("aria-selected")) line += ` [selected=${el.getAttribute("aria-selected")}]`;
        if (el.hasAttribute("aria-checked")) line += ` [checked=${el.getAttribute("aria-checked")}]`;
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
    if (document.contentType === "application/pdf") {
      return {
        url: location.href,
        title: document.title || "PDF Document",
        isPdf: true,
        text: "[PDF document rendered in WebView2 PDF viewer — DOM text is unavailable. Use browser_screenshot (tip: navigate with ?v=2#page=N&zoom=50 to jump to a specific page).]",
        length: 0,
        truncated: false
      };
    }
    const maxChars = Math.min(Math.max(Number(args.maxChars) || 12000, 200), 60000);
    const root = args.selector ? document.querySelector(String(args.selector)) : document.body;
    if (!root) {
      throw new Error(`Scope selector "${args.selector}" not found.`);
    }
    const raw = root.isContentEditable
      ? extractContentEditableText(root)
      : (typeof root.innerText === "string" ? root.innerText : (root.textContent || ""));
    const normalized = root.isContentEditable
      ? raw
      : raw.replace(/\r\n/g, "\n").replace(/\n{3,}/g, "\n\n").trim();
    const truncated = normalized.length > maxChars;
    return {
      url: location.href,
      title: document.title,
      text: truncated ? normalized.slice(0, maxChars) : normalized,
      length: normalized.length,
      truncated
    };
  }

  function detectOverlayScope() {
    for (const sel of ["[role='listbox']", "[role='dialog']", "dialog[open]"]) {
      const matches = Array.from(document.querySelectorAll(sel));
      for (let i = matches.length - 1; i >= 0; i--) {
        if (isVisible(matches[i])) return sel;
      }
    }
    return undefined;
  }

  function maybeAutoSnapshot(args, result) {
    if (!args || args.autoSnapshot !== true) return result;
    const scope = args.snapshotScope ? String(args.snapshotScope) : detectOverlayScope();
    const maxElements = args.snapshotMaxElements ? Number(args.snapshotMaxElements) : 60;
    try {
      result.snapshot = doSnapshot({ compact: true, maxElements, selector: scope });
    } catch (e) {
      result.snapshotError = e && e.message ? e.message : String(e);
    }
    return result;
  }

  function doClick(args) {
    const el = resolveTarget(args);
    const doubleClick = args.doubleClick === true;
    let rect = el.getBoundingClientRect();
    let clickTarget = el;
    if ((rect.width === 0 || rect.height === 0) && el instanceof HTMLInputElement && (el.type === "radio" || el.type === "checkbox")) {
      const labelEl = (el.labels && el.labels[0]) || el.parentElement;
      if (labelEl) {
        clickTarget = labelEl;
        rect = labelEl.getBoundingClientRect();
      }
    }
    clickTarget.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    el.focus?.();
    rect = clickTarget.getBoundingClientRect();
    const cx = rect.left + rect.width / 2;
    const cy = rect.top + rect.height / 2;
    const fireClickCycle = (detail) => {
      for (const evType of ["pointerdown", "mousedown", "pointerup", "mouseup"]) {
        clickTarget.dispatchEvent(new MouseEvent(evType, { bubbles: true, cancelable: true, clientX: cx, clientY: cy, detail, view: window }));
      }
      el.click();
    };
    fireClickCycle(1);
    if (doubleClick) {
      fireClickCycle(2);
      el.dispatchEvent(new MouseEvent("dblclick", { bubbles: true, cancelable: true, clientX: cx, clientY: cy, detail: 2, view: window }));
    }
    return maybeAutoSnapshot(args, {
      clicked: true,
      doubleClick,
      tag: el.tagName.toLowerCase(),
      label: cleanText(el.getAttribute("aria-label") || el.innerText || el.value, 80),
      url: location.href
    });
  }

  function normalizeLineEndings(str) {
    return String(str ?? "").replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  }

  const BLOCK_TAGS = new Set(["P", "DIV", "LI", "BLOCKQUOTE", "H1", "H2", "H3", "H4", "H5", "H6", "PRE"]);

  function extractInlineText(node) {
    let out = "";
    const children = Array.from(node.childNodes || []);
    for (let i = 0; i < children.length; i++) {
      const child = children[i];
      if (child.nodeType === Node.TEXT_NODE) {
        out += child.nodeValue || "";
      } else if (child.nodeType === Node.ELEMENT_NODE) {
        if (child.tagName === "BR") {
          // Ignore a single trailing sentinel <br> inside a block element
          const isLast = i === children.length - 1;
          if (!isLast) {
            out += "\n";
          }
        } else {
          out += extractInlineText(child);
        }
      }
    }
    return out;
  }

  function extractContentEditableText(el) {
    const strippedText = (el.textContent || "").replace(/\u200B/g, "");
    if (strippedText.length === 0) {
      return "";
    }
    const children = Array.from(el.childNodes || []);
    const hasBlocks = children.some(
      (c) => c.nodeType === Node.ELEMENT_NODE && BLOCK_TAGS.has(c.tagName)
    );
    if (hasBlocks) {
      const lines = [];
      for (const child of children) {
        if (child.nodeType === Node.ELEMENT_NODE && BLOCK_TAGS.has(child.tagName)) {
          lines.push(extractInlineText(child));
        } else if (child.nodeType === Node.TEXT_NODE) {
          const t = child.nodeValue || "";
          if (t.trim().length > 0) lines.push(t);
        } else if (child.nodeType === Node.ELEMENT_NODE && child.tagName === "BR") {
          lines.push("");
        }
      }
      return normalizeLineEndings(lines.join("\n")).replace(/\u200B/g, "");
    }
    return normalizeLineEndings(extractInlineText(el)).replace(/\u200B/g, "");
  }

  function readEditableValue(el) {
    if (el.isContentEditable) {
      return extractContentEditableText(el);
    }
    return normalizeLineEndings(el.value ?? "");
  }

  function normalizeRenderedForCompare(actual, expected) {
    let rendered = actual;
    // Rich editors / Chromium often keep one trailing sentinel '\n' from a trailing <br>
    if (!expected.endsWith("\n") && rendered.endsWith("\n") && rendered.slice(0, -1) === expected) {
      rendered = rendered.slice(0, -1);
    }
    return rendered;
  }

  function setSelectionInside(el, collapseToEnd) {
    const sel = window.getSelection();
    if (!sel) return false;
    const range = document.createRange();
    range.selectNodeContents(el);
    if (collapseToEnd) {
      range.collapse(false);
    }
    sel.removeAllRanges();
    sel.addRange(range);
    return true;
  }

  function dispatchPlainTextPaste(el, text) {
    try {
      const dt = new DataTransfer();
      dt.setData("text/plain", text);
      const ev = new ClipboardEvent("paste", {
        bubbles: true,
        cancelable: true,
        clipboardData: dt
      });
      const notCancelled = el.dispatchEvent(ev);
      return !notCancelled || ev.defaultPrevented;
    } catch (_) {
      return false;
    }
  }

  function waitForReconciliation() {
    return new Promise((resolve) => {
      requestAnimationFrame(() => {
        requestAnimationFrame(() => {
          setTimeout(resolve, 60);
        });
      });
    });
  }

  async function doType(args) {
    let el = resolveTarget(args);
    const text = normalizeLineEndings(args.text ?? "");
    const clear = args.clear !== false;
    let tag = el.tagName.toLowerCase();

    if (!el.isContentEditable && tag !== "input" && tag !== "textarea") {
      const inner = el.querySelector("[contenteditable='true'], [contenteditable=''], textarea, input:not([type='hidden'])");
      if (inner && isVisible(inner)) {
        el = inner;
        tag = el.tagName.toLowerCase();
      }
    }

    const isPassword = tag === "input" && (el.type || "").toLowerCase() === "password";

    if (!el.isContentEditable && tag !== "input" && tag !== "textarea") {
      throw new Error(`Target element <${tag}> is not an editable input, textarea, or contenteditable element.`);
    }
    if (!isVisible(el)) {
      throw new Error("Target editable element is not visible. Submission blocked.");
    }

    el.scrollIntoView({ block: "center", behavior: "instant" });
    el.focus();

    const beforeValue = readEditableValue(el);
    const cleanBefore = (beforeValue.endsWith("\n") && el.isContentEditable && !beforeValue.endsWith("\n\n"))
      ? beforeValue.slice(0, -1)
      : beforeValue;
    const expectedValue = clear ? text : cleanBefore + text;

    if (el.isContentEditable) {
      const insertViaFallbacks = (collapseToEnd) => {
        setSelectionInside(el, collapseToEnd);
        const pasteHandled = dispatchPlainTextPaste(el, text);
        const afterPaste = normalizeRenderedForCompare(readEditableValue(el), expectedValue);
        if (!pasteHandled || afterPaste !== expectedValue) {
          setSelectionInside(el, collapseToEnd);
          document.execCommand("insertText", false, text);
        }
        const afterExec = normalizeRenderedForCompare(readEditableValue(el), expectedValue);
        if (afterExec !== expectedValue) {
          // Last-resort fallback for editors that reject both synthetic paste and execCommand
          setSelectionInside(el, collapseToEnd);
          const bi = new InputEvent("beforeinput", {
            bubbles: true,
            cancelable: true,
            inputType: "insertText",
            data: text
          });
          const notCancelled = el.dispatchEvent(bi);
          if (notCancelled && !bi.defaultPrevented) {
            if (clear) {
              el.textContent = text;
            } else {
              el.textContent = cleanBefore + text;
            }
          }
          el.dispatchEvent(new InputEvent("input", {
            bubbles: true,
            inputType: "insertText",
            data: text
          }));
        }
      };

      if (clear) {
        setSelectionInside(el, false);
        if (text.length === 0) {
          const delEv = new InputEvent("beforeinput", {
            bubbles: true,
            cancelable: true,
            inputType: "deleteContentBackward"
          });
          const notCancelled = el.dispatchEvent(delEv);
          if (notCancelled && !delEv.defaultPrevented) {
            document.execCommand("delete", false);
          }
        } else {
          insertViaFallbacks(false);
        }
      } else {
        setSelectionInside(el, true);
        if (text.length > 0) {
          insertViaFallbacks(true);
        }
      }
    } else {
      const next = clear ? text : String(el.value || "") + text;
      setNativeValue(el, next);
      el.dispatchEvent(new InputEvent("input", { bubbles: true, data: text, inputType: "insertText" }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    }

    // Wait two animation frames + brief settle for React/Lexical reconciliation on rich-text editors
    if (el.isContentEditable) {
      await waitForReconciliation();
    }

    // Re-resolve if the editor replaced the DOM node during reconciliation
    if (!el.isConnected) {
      try {
        el = resolveTarget(args);
      } catch (_) {
        throw new Error("Target editor node was detached during reconciliation and could not be re-resolved. Submission blocked.");
      }
    }

    const rawActual = readEditableValue(el);
    const actual = normalizeRenderedForCompare(rawActual, expectedValue);

    if (actual !== expectedValue) {
      const expLines = expectedValue.length === 0 ? 0 : expectedValue.split("\n").length;
      const actLines = actual.length === 0 ? 0 : actual.split("\n").length;
      throw new Error(
        `Typed text did not persist after editor reconciliation (expected length=${expectedValue.length} lines=${expLines}, rendered length=${actual.length} lines=${actLines}). Submission blocked.`
      );
    }

    if (args.submit) {
      el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", keyCode: 13, bubbles: true, cancelable: true }));
      el.dispatchEvent(new KeyboardEvent("keyup", { key: "Enter", code: "Enter", keyCode: 13, bubbles: true }));
      if (el.form && typeof el.form.requestSubmit === "function") {
        el.form.requestSubmit();
      }
    }

    return maybeAutoSnapshot(args, {
      typed: true,
      verified: true,
      masked: isPassword,
      valueLength: actual.length
    });
  }

  async function doFillForm(args) {
    const fields = Array.isArray(args.fields) ? args.fields : [];
    const filled = [];
    for (const f of fields) {
      const res = await doType({ ref: f.ref, selector: f.selector, text: f.value ?? "", clear: f.clear !== false, submit: false });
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
    return maybeAutoSnapshot(args, { selectedValue: el.value });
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
    return observeUntil(() => {
      const ok = (!selector || document.querySelector(selector)) &&
        (!text || document.body?.innerText.includes(text));
      return ok && {matched:true};
    }, timeoutMs);
  }

  function observeUntil(probe, ms) {
    const start = performance.now();
    return new Promise((resolve, reject) => {
      const observer = new MutationObserver(check);
      const timeout = setTimeout(() => finish(null, new Error("Timed out waiting for condition")), ms);
      // Catch CSS-only changes that do not produce a mutation.
      const fallback = setInterval(check, 500);
      function finish(value, error) {
        observer.disconnect();
        clearTimeout(timeout);
        clearInterval(fallback);
        if (error) reject(error);
        else resolve({...value, elapsedMs: Math.round(performance.now() - start)});
      }
      function check() {
        try {
          const value = probe();
          if (value) finish(value);
        } catch (e) { finish(null, e); }
      }
      observer.observe(document, {childList:true, subtree:true, attributes:true, characterData:true});
      check();
    });
  }

  const composer = '[role=main] [contenteditable=true][role=textbox]';
  const singleVisible = (root, css) => {
    const found = Array.from(root.querySelectorAll(css)).filter(isVisible);
    return found.length === 1 ? found[0] : null;
  };
  let prepared = null;
  const submitted = new Set();

  function chat(args) {
    if (location.origin !== RBM_CHAT_ORIGIN || location.pathname.replace(/\/$/, "") !== "/t/" + args.threadId)
      throw new Error("Wrong Messenger origin or conversation");
    const box = singleVisible(document, composer);
    if (!box || box.getAttribute("aria-disabled") === "true") return null;
    const root = box.closest("[role=main]");
    const account = singleVisible(document, '[role=navigation] [aria-label$=" Settings, help and more"]');
    if (!account) return null;
    const sender = account.getAttribute("aria-label").replace(/ Settings, help and more$/, "");
    if (sender !== args.sender || box.getAttribute("aria-label") !== "Write to " + args.recipient)
      throw new Error("Sender or recipient mismatch");
    const header = Array.from(root.querySelectorAll("a[href]")).find(a =>
      isVisible(a) && (a.getAttribute("aria-label") || a.innerText).trim() === args.recipient &&
      a.href.replace(/\/$/, "") === "https://www.facebook.com/" + args.threadId);
    if (!header) return null;
    const send = singleVisible(root, '[role=button][aria-label="Press enter to send"]:not([aria-disabled=true]):not([disabled])');
    // Capture all conversation text preceding the editor, including unlabelled replies.
    const range = document.createRange();
    range.setStart(root, 0);
    range.setEndBefore(box);
    return {root, box, send, value:readEditableValue(box), history:range.toString()};
  }

  async function messenger(action, args) {
    const timeout = Math.min(args.timeoutMs || 10000, 18000);
    if (action === "messenger_get_state") {
      return observeUntil(() => {
        const c = chat(args);
        return c && {ready:true, sender:args.sender, recipient:args.recipient, threadId:args.threadId,
          hasDraft:!!c.value, sendEnabled:!!c.send};
      }, timeout);
    }
    const c = chat(args);
    if (!c || !args.text?.trim()) throw new Error("Chat unavailable or text empty");
    const key = JSON.stringify([args.threadId, args.sender, args.recipient, args.text]);
    if (action === "messenger_prepare_message") {
      if (c.value || document.querySelector(composer) !== c.box)
        throw new Error("Existing draft or ambiguous editor");
      prepared = null;
      await doType({selector:composer, text:args.text, clear:true, submit:false});
      const after = chat(args);
      if (!after || after.box !== c.box || normalizeRenderedForCompare(after.value,args.text) !== args.text ||
          after.history !== c.history) throw new Error("Chat changed during preparation");
      prepared = {key, history:c.history, box:c.box};
      return {verified:true, sendEnabled:!!after.send, length:args.text.length};
    }
    if (args.approved !== true || !args.pendingToken || submitted.has(args.pendingToken) ||
        prepared?.key !== key || prepared.box !== c.box || !c.send ||
        normalizeRenderedForCompare(c.value,args.text) !== args.text || c.history !== prepared.history)
      throw new Error("Approval, pending token, conversation or draft changed. Send blocked.");

    const rows = root => Array.from(root.querySelectorAll('[aria-label*="Message sent "][aria-label*=" by You:"]'));
    const existing = new Set(rows(c.root));
    const norm = text => text.replace(/\s+/g, " ").trim();
    if (norm(c.history).includes(norm(args.text)))
      throw new Error("Potential duplicate in visible history. Review before sending.");
    prepared = null;
    submitted.add(args.pendingToken);
    c.send.click();
    try {
      return await observeUntil(() => {
        const current = chat(args);
        if (!current || current.value) return null;
        for (const row of rows(current.root)) {
          if (existing.has(row) || !isVisible(row)) continue;
          const time = row.getAttribute("aria-label").match(/Message sent (.+?) by You:/);
          const bubble = row.closest('[role=row]') || row;
          const content = Array.from(bubble.querySelectorAll('[dir=auto]')).concat(row);
          const body = el => {
            if (!el.querySelector("img[alt]")) return el.innerText;
            const copy = el.cloneNode(true);
            for (const img of copy.querySelectorAll("img[alt]")) img.replaceWith(img.alt);
            for (const br of copy.querySelectorAll("br")) br.replaceWith(" ");
            return copy.textContent;
          };
          if (time && content.some(el => norm(body(el)) === norm(args.text))) {
            return {status:"sent", sentAt:time[1], threadId:args.threadId};
          }
        }
        return null;
      }, timeout);
    } catch (_) {
      return {status:"unknown", reconcile:true, retry:false};
    }
  }

  async function runSingle(action, args) {
    switch (action) {
      case "messenger_get_state":
      case "messenger_prepare_message":
      case "messenger_send_verified": return messenger(action, args);
      case "snapshot": return doSnapshot(args || {});
      case "read_page": return doReadPage(args || {});
      case "click": return doClick(args || {});
      case "type": return await doType(args || {});
      case "fill_form": return await doFillForm(args || {});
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
      if (action.startsWith("messenger_")) throw new Error("Use a standalone Messenger tool");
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
