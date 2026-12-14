import fs from "node:fs";
import path from "node:path";
import readline from "node:readline";
import { chromium } from "playwright";

let browser = null;
let context = null;
let page = null;
let evidenceDir = null;
let allowedOrigins = [];

let pendingTelemetry = {
  visited_urls: [],
  blocked_origins: [],
  http_errors: [],
  console_errors: [],
};
let pendingBodyReads = [];

function resetTelemetry() {
  pendingTelemetry = {
    visited_urls: [],
    blocked_origins: [],
    http_errors: [],
    console_errors: [],
  };
  pendingBodyReads = [];
}

async function drainTelemetry() {
  if (pendingBodyReads.length > 0) {
    const reads = pendingBodyReads.splice(0, pendingBodyReads.length);
    await Promise.allSettled(reads);
  }
  const drained = pendingTelemetry;
  pendingTelemetry = {
    visited_urls: [],
    blocked_origins: [],
    http_errors: [],
    console_errors: [],
  };
  return drained;
}

function ensurePage() {
  if (!page) {
    throw new Error("No active browser session. Call start_session first.");
  }
  return page;
}

function sanitizeLabel(label) {
  const cleaned = String(label || "capture")
    .trim()
    .replace(/[^a-zA-Z0-9_-]+/g, "_")
    .replace(/^_+|_+$/g, "");
  return cleaned.length > 0 ? cleaned.slice(0, 64) : "capture";
}

function resolveTargetLocator(p, target) {
  const raw = String(target ?? "").trim();
  if (!raw) {
    throw new Error("Target selector cannot be empty");
  }
  if (raw.startsWith("@")) {
    const idx = raw.slice(1).trim();
    return p.locator(`[data-rp-idx="${idx}"]`).first();
  }
  if (/^\d+$/.test(raw)) {
    return p.locator(`[data-rp-idx="${raw}"]`).first();
  }
  if (raw.startsWith("label:")) {
    return p.getByLabel(raw.slice("label:".length).trim()).first();
  }
  if (raw.startsWith("text:")) {
    return p.getByText(raw.slice("text:".length).trim()).first();
  }
  if (
    raw.startsWith("#") ||
    raw.startsWith(".") ||
    raw.startsWith("[") ||
    raw.startsWith("/") ||
    raw.includes(">") ||
    raw.includes("=") ||
    raw.includes(":")
  ) {
    return p.locator(raw).first();
  }
  const escaped = raw.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
  return p
    .locator(`[name="${escaped}"]`)
    .or(p.getByLabel(raw))
    .or(p.getByRole("button", { name: raw }))
    .or(p.getByText(raw))
    .first();
}

async function extractSnapshot(p) {
  const url = p.url();
  const title = await p.title();
  const extracted = await p.evaluate(() => {
    const modalSelectors = [
      '[role="dialog"]',
      '[aria-modal="true"]',
      ".MuiDialog-root",
      ".modal.show",
    ];
    let activeModal = null;
    for (const sel of modalSelectors) {
      const el = document.querySelector(sel);
      if (el && el.offsetParent !== null) {
        const heading = el.querySelector("h1, h2, h3, [role='heading']");
        activeModal = (heading?.textContent || el.textContent || "Modal")
          .trim()
          .slice(0, 120);
        break;
      }
    }

    const alertSelectors = [
      '[role="alert"]',
      '[role="status"]',
      ".MuiAlert-root",
      ".alert",
    ];
    const alerts = [];
    for (const sel of alertSelectors) {
      for (const el of document.querySelectorAll(sel)) {
        const txt = (el.textContent || "").trim().replace(/\s+/g, " ");
        if (txt && !alerts.includes(txt)) {
          alerts.push(txt.slice(0, 200));
        }
      }
    }

    // Clear previous temporary index tags
    for (const old of document.querySelectorAll("[data-rp-idx]")) {
      old.removeAttribute("data-rp-idx");
    }

    const candidates = document.querySelectorAll(
      'a[href], button, input, select, textarea, [role="button"], [role="link"], [role="checkbox"], [role="switch"], [role="tab"], [role="combobox"]'
    );

    const elements = [];
    let idx = 0;
    for (const el of candidates) {
      const hidden =
        typeof el.checkVisibility === "function"
          ? !el.checkVisibility()
          : el.offsetParent === null && el.tagName !== "BODY";
      if (hidden || el.getAttribute("aria-hidden") === "true") {
        continue;
      }

      const tag = el.tagName.toLowerCase();
      const role =
        el.getAttribute("role") ||
        (tag === "a"
          ? "link"
          : tag === "button"
            ? "button"
            : tag === "select"
              ? "combobox"
              : tag === "textarea"
                ? "textbox"
                : tag === "input"
                  ? el.getAttribute("type") || "textbox"
                  : tag);

      let label =
        el.getAttribute("aria-label") ||
        el.getAttribute("placeholder") ||
        "";
      if (!label && el.id) {
        const assoc = document.querySelector(`label[for="${CSS.escape(el.id)}"]`);
        if (assoc) {
          label = assoc.textContent || "";
        }
      }
      if (!label) {
        const parentLabel = el.closest("label");
        if (parentLabel) {
          label = parentLabel.textContent || "";
        }
      }
      if (!label) {
        label = el.textContent || el.getAttribute("name") || el.id || role;
      }

      label = label.trim().replace(/\s+/g, " ").slice(0, 120);
      const name = el.getAttribute("name");
      const value =
        "value" in el && typeof el.value === "string" && el.value.length > 0
          ? el.getAttribute("type") === "password"
            ? "***"
            : el.value.slice(0, 120)
          : null;
      const disabled = Boolean(
        el.disabled || el.getAttribute("aria-disabled") === "true"
      );
      const required = Boolean(
        el.required || el.getAttribute("aria-required") === "true"
      );

      el.setAttribute("data-rp-idx", String(idx));
      elements.push({
        index: idx,
        role,
        label,
        name: name || null,
        value,
        disabled,
        required,
      });
      idx += 1;
      if (idx >= 250) break;
    }

    return { activeModal, alerts, elements };
  });

  return {
    url,
    title,
    active_modal: extracted.activeModal,
    alerts: extracted.alerts,
    elements: extracted.elements,
  };
}

async function handleStartSession(params) {
  await handleCloseSession();
  resetTelemetry();

  const headless = params?.headless ?? true;
  const actionTimeoutMs = Number(params?.action_timeout_ms ?? 5000);
  evidenceDir = path.resolve(params?.evidence_dir || "./evidence");
  fs.mkdirSync(evidenceDir, { recursive: true });
  allowedOrigins = Array.isArray(params?.allowed_origins)
    ? params.allowed_origins.map((o) => String(o).replace(/\/+$/, ""))
    : [];

  browser = await chromium.launch({ headless });

  const contextOptions = {};
  if (params?.record_video) {
    const videoDir = path.join(evidenceDir, "videos");
    fs.mkdirSync(videoDir, { recursive: true });
    contextOptions.recordVideo = { dir: videoDir };
  }

  context = await browser.newContext(contextOptions);

  if (allowedOrigins.length > 0) {
    await context.route("**/*", async (route) => {
      try {
        const reqUrl = new URL(route.request().url());
        const origin = reqUrl.origin;
        if (
          reqUrl.protocol === "http:" ||
          reqUrl.protocol === "https:"
        ) {
          if (!allowedOrigins.includes(origin)) {
            pendingTelemetry.blocked_origins.push(origin);
            await route.abort("blockedbyclient");
            return;
          }
        }
      } catch {
        // Non-URL schemes (data:, about:, blob:) pass through
      }
      await route.continue();
    });
  }

  page = await context.newPage();
  page.setDefaultTimeout(actionTimeoutMs);
  page.setDefaultNavigationTimeout(20000);

  page.on("framenavigated", (frame) => {
    if (frame === page.mainFrame()) {
      const u = frame.url();
      if (u && !u.startsWith("about:")) {
        pendingTelemetry.visited_urls.push(u);
      }
    }
  });

  page.on("response", (response) => {
    const status = response.status();
    if (status >= 400) {
      const req = response.request();
      const entry = {
        method: req.method(),
        url: response.url(),
        status,
        response_snippet: null,
        timestamp: new Date().toISOString(),
      };
      pendingTelemetry.http_errors.push(entry);

      const readPromise = response
        .text()
        .then((body) => {
          if (body) {
            entry.response_snippet = body.slice(0, 500);
          }
        })
        .catch(() => {});
      pendingBodyReads.push(readPromise);
    }
  });

  page.on("requestfailed", (request) => {
    const failure = request.failure()?.errorText || "requestfailed";
    pendingTelemetry.http_errors.push({
      method: request.method(),
      url: request.url(),
      status: 0,
      response_snippet: failure.slice(0, 500),
      timestamp: new Date().toISOString(),
    });
  });

  page.on("console", (msg) => {
    if (msg.type() === "error") {
      pendingTelemetry.console_errors.push(msg.text().slice(0, 1000));
    }
  });

  page.on("pageerror", (err) => {
    pendingTelemetry.console_errors.push(
      String(err?.message || err).slice(0, 1000)
    );
  });

  return { started: true, evidence_dir: evidenceDir };
}

async function handleCloseSession() {
  let videoPath = null;
  const p = page;
  page = null;

  if (p) {
    try {
      const video = p.video();
      await p.close();
      if (video) {
        videoPath = await video.path();
      }
    } catch (err) {
      process.stderr.write(`close page warning: ${err.message}\n`);
    }
  }
  if (context) {
    try {
      await context.close();
    } catch (err) {
      process.stderr.write(`close context warning: ${err.message}\n`);
    }
    context = null;
  }
  if (browser) {
    try {
      await browser.close();
    } catch (err) {
      process.stderr.write(`close browser warning: ${err.message}\n`);
    }
    browser = null;
  }

  const telemetry = await drainTelemetry();
  return { closed: true, video_path: videoPath, telemetry };
}

async function dispatch(method, params) {
  switch (method) {
    case "start_session":
      return handleStartSession(params);
    case "close_session":
      return handleCloseSession();
    case "navigate": {
      const p = ensurePage();
      await p.goto(String(params.url), { waitUntil: "domcontentloaded" });
      const snapshot = await extractSnapshot(p);
      const telemetry = await drainTelemetry();
      return { snapshot, telemetry };
    }
    case "snapshot": {
      const p = ensurePage();
      const snapshot = await extractSnapshot(p);
      const telemetry = await drainTelemetry();
      return { snapshot, telemetry };
    }
    case "click": {
      const p = ensurePage();
      const loc = resolveTargetLocator(p, params.target);
      await loc.click();
      await p.waitForLoadState("domcontentloaded").catch(() => {});
      const snapshot = await extractSnapshot(p);
      const telemetry = await drainTelemetry();
      return { snapshot, telemetry };
    }
    case "fill": {
      const p = ensurePage();
      const loc = resolveTargetLocator(p, params.target);
      await loc.fill(String(params.value ?? ""));
      if (params?.skip_snapshot === true) {
        const telemetry = await drainTelemetry();
        return { ok: true, telemetry };
      }
      const snapshot = await extractSnapshot(p);
      const telemetry = await drainTelemetry();
      return { snapshot, telemetry };
    }
    case "select": {
      const p = ensurePage();
      const loc = resolveTargetLocator(p, params.target);
      await loc.selectOption(String(params.option ?? ""));
      if (params?.skip_snapshot === true) {
        const telemetry = await drainTelemetry();
        return { ok: true, telemetry };
      }
      const snapshot = await extractSnapshot(p);
      const telemetry = await drainTelemetry();
      return { snapshot, telemetry };
    }
    case "press": {
      const p = ensurePage();
      await p.keyboard.press(String(params.key));
      if (params?.skip_snapshot === true) {
        const telemetry = await drainTelemetry();
        return { ok: true, telemetry };
      }
      const snapshot = await extractSnapshot(p);
      const telemetry = await drainTelemetry();
      return { snapshot, telemetry };
    }
    case "wait_for": {
      const p = ensurePage();
      const cond = String(params.condition ?? "").trim();
      const timeout = Number(params.timeout_ms ?? 10000);
      if (cond === "networkidle") {
        await p.waitForLoadState("networkidle", { timeout });
      } else if (cond === "load") {
        await p.waitForLoadState("load", { timeout });
      } else if (cond.startsWith("text:")) {
        await p
          .getByText(cond.slice("text:".length).trim())
          .first()
          .waitFor({ state: "visible", timeout });
      } else if (cond.startsWith("selector:")) {
        await p
          .locator(cond.slice("selector:".length).trim())
          .first()
          .waitFor({ state: "visible", timeout });
      } else if (cond.length > 0) {
        await p.locator(cond).first().waitFor({ state: "visible", timeout });
      }
      const telemetry = await drainTelemetry();
      return { ok: true, telemetry };
    }
    case "reload": {
      const p = ensurePage();
      await p.reload({ waitUntil: "domcontentloaded" });
      const snapshot = await extractSnapshot(p);
      const telemetry = await drainTelemetry();
      return { snapshot, telemetry };
    }
    case "screenshot": {
      const p = ensurePage();
      const dir = evidenceDir || path.resolve("./evidence");
      fs.mkdirSync(dir, { recursive: true });
      const stamp = new Date().toISOString().replace(/[:.]/g, "-");
      const fileName = `${stamp}-${sanitizeLabel(params?.label)}.png`;
      const filePath = path.join(dir, fileName);
      await p.screenshot({ path: filePath, fullPage: Boolean(params?.full_page ?? false) });
      const telemetry = await drainTelemetry();
      return { file_path: filePath, telemetry };
    }
    case "capture_viewport_jpeg": {
      const p = ensurePage();
      const quality = Math.min(100, Math.max(20, Number(params?.quality ?? 60)));
      const buf = await p.screenshot({ type: "jpeg", quality, fullPage: false });
      const telemetry = await drainTelemetry();
      return { image_base64: buf.toString("base64"), mime_type: "image/jpeg", telemetry };
    }
    case "click_at": {
      const p = ensurePage();
      const x = Number(params?.x);
      const y = Number(params?.y);
      if (!Number.isFinite(x) || !Number.isFinite(y)) {
        throw new Error("click_at requires finite numeric x and y coordinates");
      }
      await p.mouse.click(x, y);
      await p.waitForLoadState("domcontentloaded").catch(() => {});
      const snapshot = await extractSnapshot(p);
      const telemetry = await drainTelemetry();
      return { snapshot, telemetry };
    }
    default:
      throw new Error(`Unknown RPC method: ${method}`);
  }
}

const rl = readline.createInterface({
  input: process.stdin,
  crlfDelay: Infinity,
});

function writeResponse(payload) {
  process.stdout.write(`${JSON.stringify(payload)}\n`);
}

let queue = Promise.resolve();

rl.on("line", (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;

  queue = queue.then(async () => {
    let req;
    try {
      req = JSON.parse(trimmed);
    } catch (err) {
      writeResponse({
        jsonrpc: "2.0",
        id: null,
        error: { code: -32700, message: `Parse error: ${err.message}` },
      });
      return;
    }

    try {
      const result = await dispatch(req.method, req.params || {});
      writeResponse({ jsonrpc: "2.0", id: req.id ?? null, result });
    } catch (err) {
      writeResponse({
        jsonrpc: "2.0",
        id: req.id ?? null,
        error: { code: -32000, message: err?.message || String(err) },
      });
    }
  });
});

rl.on("close", async () => {
  await queue;
  await handleCloseSession();
  process.exit(0);
});
