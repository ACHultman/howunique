// The claim under test: once the page has loaded, nothing leaves the tab.
// Every request the browser makes is recorded, at the browser and at the
// server. Dropping a file must add none.
import { test, expect } from "@playwright/test";
import { serve } from "./server.js";

// The page is one document. That is the only request it is entitled to.
const STATIC = [""];

// Synthetic, with markers that would be easy to spot in a request.
const MARK = "ZQXJ-CANARY";
const CSV = ["name,age,postcode,diagnosis"]
  .concat(Array.from({ length: 400 }, (_, i) => `${MARK}-${i},${20 + (i % 60)},V${i % 9}A ${i % 7}B${i % 5},${["flu", "asthma", "eczema"][i % 3]}`))
  .join("\n");

let site;
test.beforeAll(async () => { site = await serve(); });
test.afterAll(async () => { await site.close(); });

async function open(page) {
  // `requests` holds every request that was not refused by the policy before
  // it left the browser. Chromium announces a request and then fails it with
  // ERR_BLOCKED_BY_CSP when the policy stops it; those go in `refused`.
  const requests = [];
  const refused = [];
  const violations = [];
  page.on("request", (r) => requests.push(r.url()));
  page.on("requestfailed", (r) => {
    const why = r.failure()?.errorText || "";
    if (/BLOCKED_BY_CSP|csp/i.test(why)) {
      const i = requests.lastIndexOf(r.url());
      if (i >= 0) requests.splice(i, 1);
      refused.push(r.url());
    }
  });
  page.on("response", (r) => requests.push("response:" + r.url()));
  page.on("websocket", (w) => requests.push("ws:" + w.url()));
  await page.exposeFunction("__violation", (v) => violations.push(v));
  await page.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (e) => window.__violation(`${e.effectiveDirective} ${e.blockedURI}`));
  });
  await page.goto(site.url);
  await expect(page.locator("#version")).toContainText("howunique 0.");
  // Responses to the page's own static files are expected; drop the markers.
  for (let i = requests.length - 1; i >= 0; i--) if (requests[i].startsWith("response:")) requests.splice(i, 1);
  return { requests, refused, violations };
}

test("the policy has no connect-src and denies by default", async ({ page }) => {
  await open(page);
  const csp = await page.locator('meta[http-equiv="Content-Security-Policy"]').getAttribute("content");
  expect(csp).toContain("default-src 'none'");
  expect(csp).not.toContain("connect-src");
  expect(csp).not.toContain("unsafe-inline");
  expect(csp).not.toMatch(/https?:|\*/);
  expect(csp).not.toContain("'self'");
  expect(csp).toMatch(/script-src 'sha256-[A-Za-z0-9+/=]+' 'wasm-unsafe-eval';/);
  expect(csp).toMatch(/style-src 'sha256-[A-Za-z0-9+/=]+';/);
  expect(csp).toContain("form-action 'none'");
});

test("loading the page requests the document and nothing else", async ({ page }) => {
  const { requests, violations } = await open(page);
  const allowed = STATIC.map((p) => site.url + p);
  for (const r of requests) expect(allowed).toContain(r);
  expect(violations).toEqual([]);
});

test("dropping a file makes no request at all", async ({ page }) => {
  const { requests, violations } = await open(page);
  const before = requests.length;
  const serverBefore = site.seen.length;

  await page.locator("#file").setInputFiles({ name: "people.csv", mimeType: "text/csv", buffer: Buffer.from(CSV) });
  await expect(page.locator("#headline-number")).toContainText("of rows are unique");
  await expect(page.locator("#status")).toContainText("400 rows measured");
  // The name column is flagged and the report carries no cell values.
  await expect(page.locator("#report")).toContainText("Identifying on their own");
  expect(await page.locator("#report").innerText()).not.toContain(MARK);

  // Exercise every control that does work.
  await page.locator("#fraction").selectOption("0.1");
  await page.locator("#rerun").click();
  await expect(page.locator("#report")).toContainText("Read as a 10.0% sample");
  await page.locator("#run-fix").click();
  await expect(page.locator("#fix-result")).toBeVisible();
  await page.waitForTimeout(500);

  expect(requests.slice(before)).toEqual([]);
  expect(site.seen.slice(serverBefore)).toEqual([]);
  expect(violations).toEqual([]);
});

test("a real drag and drop works and makes no request", async ({ page }) => {
  const { requests } = await open(page);
  const before = requests.length;
  const dt = await page.evaluateHandle((csv) => {
    const d = new DataTransfer();
    d.items.add(new File([csv], "dropped.csv", { type: "text/csv" }));
    return d;
  }, CSV);
  await page.dispatchEvent("#drop", "drop", { dataTransfer: dt });
  await expect(page.locator("#status")).toContainText("dropped.csv: 400 rows measured");
  expect(requests.slice(before)).toEqual([]);
});

test("the bundled synthetic data works offline", async ({ page, context }) => {
  const { requests } = await open(page);
  const before = requests.length;
  await context.setOffline(true);
  await page.locator("#demo").click();
  await expect(page.locator("#status")).toContainText("5,000 rows measured");
  await expect(page.locator("#report")).toContainText("record_id");
  await expect(page.locator("#report")).toContainText("Sensitive column: diagnosis");
  expect(requests.slice(before)).toEqual([]);
});

test("the browser refuses every way out", async ({ page }) => {
  const { requests, refused, violations } = await open(page);
  const before = requests.length;
  const serverBefore = site.seen.length;
  const target = site.url + "exfil?d=" + MARK;
  const outcome = await page.evaluate(async (url) => {
    const out = {};
    try { await fetch(url); out.fetch = "sent"; } catch { out.fetch = "blocked"; }
    try { await fetch("https://example.com/", { mode: "no-cors" }); out.fetchCross = "sent"; } catch { out.fetchCross = "blocked"; }
    out.xhr = await new Promise((resolve) => {
      const x = new XMLHttpRequest();
      x.onload = () => resolve("sent");
      x.onerror = () => resolve("blocked");
      try { x.open("GET", url); x.send(); } catch { resolve("blocked"); }
    });
    try { out.beacon = navigator.sendBeacon(url, "x") ? "queued" : "blocked"; } catch { out.beacon = "blocked"; }
    out.ws = await new Promise((resolve) => {
      try {
        const w = new WebSocket(url.replace("http", "ws"));
        w.onopen = () => resolve("sent");
        w.onerror = () => resolve("blocked");
      } catch { resolve("blocked"); }
    });
    out.img = await new Promise((resolve) => {
      const i = new Image();
      i.onload = () => resolve("sent");
      i.onerror = () => resolve("blocked");
      i.src = url;
    });
    out.form = (() => {
      const f = document.createElement("form");
      f.action = url; f.method = "post";
      document.body.append(f);
      try { f.submit(); } catch { /* blocked */ }
      return "attempted";
    })();
    try { new Worker(url); out.worker = "created"; } catch { out.worker = "blocked"; }
    try { await import(url); out.dynamicImport = "loaded"; } catch { out.dynamicImport = "blocked"; }
    const viaElement = (make) => new Promise((resolve) => {
      const el = make();
      el.onload = () => resolve("sent");
      el.onerror = () => resolve("blocked");
      document.head.append(el);
      setTimeout(() => resolve("no event"), 300);
    });
    out.scriptTag = await viaElement(() => Object.assign(document.createElement("script"), { src: url }));
    out.styleLink = await viaElement(() => Object.assign(document.createElement("link"), { rel: "stylesheet", href: url }));
    out.prefetch = await viaElement(() => Object.assign(document.createElement("link"), { rel: "prefetch", href: url }));
    out.frame = await viaElement(() => Object.assign(document.createElement("iframe"), { src: url }));
    out.font = await new FontFace("x", `url(${url})`).load().then(() => "sent", () => "blocked");
    try { eval("1+1"); out.eval = "ran"; } catch { out.eval = "blocked"; }
    return out;
  }, target);
  await page.waitForTimeout(700);

  expect(outcome.fetch).toBe("blocked");
  expect(outcome.fetchCross).toBe("blocked");
  expect(outcome.xhr).toBe("blocked");
  expect(outcome.ws).toBe("blocked");
  expect(outcome.img).toBe("blocked");
  expect(outcome.eval).toBe("blocked");
  expect(outcome.dynamicImport).toBe("blocked");
  expect(outcome.scriptTag).toBe("blocked");
  expect(outcome.styleLink).toBe("blocked");
  expect(outcome.font).toBe("blocked");
  // Whatever the page-side APIs reported, nothing reached the network.
  // No request survived the policy, no response came back, and the server,
  // which logs everything it receives, saw nothing.
  expect(requests.slice(before)).toEqual([]);
  expect(site.seen.slice(serverBefore)).toEqual([]);
  expect(refused.length).toBeGreaterThanOrEqual(1);
  expect(violations.length).toBeGreaterThanOrEqual(8);
  // Still on the page: the form post did not navigate.
  expect(page.url()).toBe(site.url);
});

test("the self-test button reports a refusal", async ({ page }) => {
  await open(page);
  await page.locator("#proof summary").click();
  await page.locator("#selftest").click();
  await expect(page.locator("#selftest-out")).toContainText("Refused by the browser");
});

test("hostile column names are shown as text", async ({ page }) => {
  await open(page);
  const evil = '"<img src=x onerror=window.__pwned=1>","<script>window.__pwned=1</script>",n\n1,2,3\n4,5,6\n7,8,9\n';
  await page.locator("#file").setInputFiles({ name: "evil.csv", mimeType: "text/csv", buffer: Buffer.from(evil) });
  await expect(page.locator("#status")).toContainText("rows measured");
  expect(await page.evaluate(() => window.__pwned)).toBeUndefined();
  expect(await page.locator("#report img, #roles img, #report script").count()).toBe(0);
});
