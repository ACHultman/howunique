// The page's behaviour. The build inlines this file into index.html after
// the WebAssembly module (as base64, in WASM_BASE64) and its glue code (which
// defines wasm_bindgen). No network calls are made here, and the page's
// Content Security Policy would refuse them if there were.
/* global wasm_bindgen, WASM_BASE64 */
"use strict";
const audit_csv = (...a) => wasm_bindgen.audit_csv(...a);
const fix_csv = (...a) => wasm_bindgen.fix_csv(...a);
const demo_csv = (...a) => wasm_bindgen.demo_csv(...a);
const version = () => wasm_bindgen.version();

const $ = (id) => document.getElementById(id);

/** Build an element. Children are nodes or strings; strings become text nodes. */
function h(tag, attrs, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === undefined || v === null || v === false) continue;
    if (k === "class") el.className = v;
    else el.setAttribute(k, v === true ? "" : String(v));
  }
  for (const c of children.flat()) {
    if (c === undefined || c === null || c === false) continue;
    el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return el;
}

const nf = new Intl.NumberFormat("en-US");
const num = (n) => nf.format(Math.round(n));
function pct(x) {
  const p = x * 100;
  if (x <= 0) return "0%";
  if (p < 0.01) return "<0.01%";
  if (x < 1 && p >= 99.995) return ">99.99%";
  if (p < 10 || (p >= 99.95 && x < 1)) return p.toFixed(2) + "%";
  return p.toFixed(1) + "%";
}
const MODEL = { census: "none: file treated as the population", pitman: "Pitman model", zayatz: "Zayatz" };
const cols = (names) => names.flatMap((n, i) => (i ? [" + ", h("code", null, n)] : [h("code", null, n)]));

function table(head, rows) {
  return h("div", { class: "table-wrap" },
    h("table", null,
      h("thead", null, h("tr", null, head.map(([t, cls]) => h("th", { class: cls }, t)))),
      h("tbody", null, rows.map((r) => h("tr", null, r.map((cell, i) => h("td", { class: head[i][1] }, cell)))))));
}

function chips(col) {
  return col.findings.map((f) =>
    h("span", { class: "chip " + f.severity },
      f.kind.replace(/_/g, " ") + (f.share !== null && f.share !== undefined && f.share < 0.995 ? " " + pct(f.share) : "")));
}

let wasmReady;
function ready() {
  if (!wasmReady) {
    wasmReady = (async () => {
      const bin = atob(WASM_BASE64);
      const bytes = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
      await wasm_bindgen({ module_or_path: bytes });
      $("version").textContent = "howunique " + version() + ", compiled to WebAssembly.";
    })();
  }
  return wasmReady;
}

const state = { bytes: null, name: "", roles: new Map(), columns: [] };

function setStatus(text, isError) {
  const s = $("status");
  s.textContent = text;
  s.className = isError ? "err" : "";
}

function options() {
  const qi = [], sensitive = [];
  let anyQi = false;
  for (const [name, role] of state.roles) {
    if (role === "qi") { qi.push(name); anyQi = true; }
    if (role === "sensitive") sensitive.push(name);
  }
  const o = { name: state.name, sensitive, min_k: 5 };
  // An explicit list only once the user has touched the roles; before that
  // the tool chooses.
  if (state.rolesTouched && anyQi) o.qi = qi;
  const f = parseFloat($("fraction").value);
  if (f > 0 && f <= 1) o.sampling_fraction = f;
  return o;
}

function renderRoles(report) {
  const box = $("roles");
  box.replaceChildren();
  const qi = new Set(report.headline.quasi_identifiers);
  const sens = new Set(report.sensitive.map((s) => s.sensitive));
  for (const c of report.columns) {
    if (!state.roles.has(c.name)) {
      state.roles.set(c.name, sens.has(c.name) ? "sensitive" : qi.has(c.name) ? "qi" : "ignore");
    }
    const sel = h("select", { "aria-label": "Role of column " + c.name },
      h("option", { value: "qi" }, "quasi-identifier"),
      h("option", { value: "sensitive" }, "sensitive"),
      h("option", { value: "ignore" }, "leave out"));
    sel.value = state.roles.get(c.name);
    sel.addEventListener("change", () => {
      state.roles.set(c.name, sel.value);
      state.rolesTouched = true;
    });
    box.append(h("div", { class: "role" }, h("code", { title: c.name }, c.name), sel));
  }
  $("controls").hidden = false;
}

function renderReport(r) {
  const out = $("report");
  const hd = r.headline;
  const below5 = (hd.below.find((b) => b.k === 5) || { share: 0 }).share;
  const parts = [];
  parts.push(
    h("p", { class: "big", id: "headline-number" }, pct(hd.unique_share), " ", h("small", null, "of rows are unique")),
    h("p", { class: "lead" },
      `${num(hd.unique_rows)} of ${num(r.rows)} rows share their combination of ${hd.quasi_identifiers.length} quasi-identifier${hd.quasi_identifiers.length === 1 ? "" : "s"} with nobody. `,
      `k = ${hd.min_k}; ${pct(below5)} of rows are in groups smaller than 5.`),
    h("p", { class: "mut" }, "Quasi-identifiers" + (hd.chosen_by === "default" ? " (default choice): " : ": "),
      hd.quasi_identifiers.flatMap((n, i) => (i ? [", ", h("code", null, n)] : [h("code", null, n)]))));

  parts.push(h("h2", null, "Population uniqueness"));
  const p = hd.population;
  if (p.sampling_fraction < 1) {
    parts.push(h("p", null,
      `Read as a ${pct(p.sampling_fraction)} sample of ${num(p.population_size)} people, an estimated `,
      h("strong", null, pct(p.population_unique_share)),
      ` of the population is unique on these columns (${MODEL[p.model]}). About ${pct(p.share_of_sample_uniques_population_unique)} of this file's unique rows are unique in the population too.`));
    const rows = [];
    if (p.pitman) rows.push([`Pitman model (Hoshino 2001), α = ${p.pitman.alpha.toFixed(4)}, θ = ${p.pitman.theta.toFixed(2)}`, num(p.pitman.population_uniques), pct(p.pitman.population_uniques / p.population_size)]);
    if (p.zayatz_population_uniques !== null) rows.push(["Zayatz (1991)", num(p.zayatz_population_uniques), pct(p.zayatz_population_uniques / p.population_size)]);
    parts.push(table([["Estimator"], ["Population uniques", "n"], ["Share", "n"]], rows));
    if (p.skinner_elliot_theta !== null) {
      parts.push(h("p", null, `A unique match on these columns is the right person with probability ${p.skinner_elliot_theta.toFixed(3)}` +
        (p.skinner_elliot_se !== null ? ` ± ${(1.96 * p.skinner_elliot_se).toFixed(3)}` : "") + " (Skinner and Elliot 2002)."));
    }
  } else if (hd.what_if.length) {
    parts.push(h("p", null, "The figure above is the population figure only if this file is everyone. If it is a sample, fewer rows are unique in the population:"),
      table([["If the file is a"], ["Estimated population uniqueness", "n"], ["Estimator"]],
        hd.what_if.map((w) => [pct(w.sampling_fraction) + " sample", pct(w.population_unique_share), MODEL[w.model]])));
  } else {
    parts.push(h("p", null, "The file was treated as the whole population."));
  }

  parts.push(h("h2", null, "Identifying on their own"));
  if (r.direct_identifiers.length) {
    parts.push(table([["Column"], ["Why"]],
      r.direct_identifiers.map((name) => {
        const c = r.columns.find((x) => x.name === name);
        return [h("code", null, name), c ? chips(c) : ""];
      })),
      h("p", { class: "mut" }, "These were left out of the quasi-identifier set. Remove or replace them first."));
  } else {
    parts.push(h("p", null, "No column was flagged by pattern, name or cardinality."));
  }

  if (r.search) {
    const s = r.search;
    parts.push(h("h2", null, `Smallest sets that make at least ${pct(s.threshold)} of rows unique`));
    if (s.minimal.length) {
      parts.push(table([["Columns"], ["Unique", "n"], ["k", "n"], ["In groups <5", "n"]],
        s.minimal.slice(0, 20).map((c) => [cols(c.names), pct(c.unique_share), c.min_k, pct(c.share_below_5)])));
    } else {
      parts.push(h("p", null, `None with up to ${s.max_size} columns.`));
    }
    parts.push(h("p", { class: "mut" },
      `Searched ${s.candidates} columns up to size ${s.max_size}: ${num(s.evaluated)} sets counted exactly, ${num(s.skipped_superset)} skipped as supersets of a result, ${num(s.skipped_by_bound)} by a cardinality bound.` +
      (s.complete ? "" : " The evaluation cap stopped the search early.")));
  }

  parts.push(h("h2", null, "Group sizes on the quasi-identifiers"));
  const bars = h("div", { class: "bars" });
  for (const b of hd.class_sizes) {
    if (!b.rows) continue;
    const fill = h("div", { class: "fill" });
    fill.style.width = Math.max(0.5, Math.min(100, b.share * 100)).toFixed(2) + "%";
    bars.append(h("div", { class: "bar-row" }, h("span", null, b.label), h("div", { class: "track" }, fill),
      h("span", { class: "mut" }, `${pct(b.share)} · ${num(b.rows)} rows`)));
  }
  parts.push(bars);

  for (const d of r.sensitive) {
    parts.push(h("h2", null, "Sensitive column: ", h("code", null, d.sensitive)),
      table([["Measure"], ["Value", "n"], ["Meaning"]], [
        ["Distinct l-diversity", d.distinct_l, "Fewest distinct values in any group"],
        ["Entropy l-diversity", d.entropy_l.toFixed(2), "exp of the lowest group entropy"],
        ["Rows in single-value groups", pct(d.homogeneous_row_share), "Their value is disclosed to anyone who can place them in the group"],
        ["t-closeness", d.t_max.toFixed(3), `Largest distance between a group's distribution and the table's (${d.distance} ground distance)`],
      ]));
  }

  parts.push(h("h2", null, "Columns"),
    table([["Name"], ["Type"], ["Distinct", "n"], ["Missing", "n"], ["Unique", "n"], ["Entropy (bits)", "n"], ["Flags"]],
      r.columns.map((c) => [h("code", null, c.name), c.type, num(c.distinct), num(c.missing), pct(c.unique_share), c.entropy_bits.toFixed(1), chips(c)])),
    h("p", { class: "mut" }, `Telling ${num(r.rows)} rows apart takes ${Math.log2(Math.max(2, r.rows)).toFixed(1)} bits.`));

  if (r.notes.length) parts.push(h("h2", null, "Notes"), h("ul", null, r.notes.map((n) => h("li", null, n))));
  parts.push(h("details", null, h("summary", null, "The same report as the terminal prints it"), h("pre", { id: "text-report" }, r.text)));
  out.replaceChildren(...parts);
  out.hidden = false;
  $("fix").hidden = false;
  $("fix-out").replaceChildren();
}

function renderFix(f) {
  const out = $("fix-out");
  const parts = [];
  parts.push(h("p", null, `Now: k = ${f.before.min_k}, ${pct(f.before.unique_share)} of rows unique, ${pct(f.before.share_below_target)} in groups smaller than ${f.target_k}.`));
  if (f.plan) {
    const p = f.plan;
    const rows = p.changes.map((c) => [h("code", null, c.column), c.change, c.ncp.toFixed(3)]);
    if (p.suppressed_rows > 0) rows.push(["(rows)", `suppress ${num(p.suppressed_rows)} rows (${pct(p.suppressed_share)}) still in small groups`, ""]);
    parts.push(
      h("p", null, h("strong", { id: "fix-result" }, `Cheapest plan found: k = ${p.k_after_suppression}`),
        `, information loss ${p.loss.toFixed(3)} on a 0 to 1 scale.` + (p.proven_optimal ? " Proven cheapest among the generalisations considered." : " The search was capped, so a cheaper plan may exist.")),
      rows.length ? table([["Column"], ["Change"], ["Loss", "n"]], rows) : h("p", null, "Nothing to change: the target is already met."));
  } else {
    parts.push(h("p", { class: "bad", id: "fix-result" }, "No plan reaches the target within the suppression budget."));
  }
  parts.push(h("h2", null, "Each change on its own, measured"),
    table([["Column"], ["Change"], ["Loss", "n"], ["k", "n"], ["Unique", "n"], ["Below target", "n"]],
      f.single_changes.slice(0, 30).map((s) => [h("code", null, s.column), s.change, s.ncp.toFixed(3), s.after.min_k, pct(s.after.unique_share), pct(s.after.share_below_target)])),
    h("p", { class: "mut" }, "Reaching k is not a privacy guarantee. It bounds one attack, matching on these columns, on this one table."));
  out.replaceChildren(...parts);
}

async function run() {
  if (!state.bytes) return;
  setStatus("Measuring…");
  await ready();
  // Let the status paint before the synchronous work.
  await new Promise((r) => setTimeout(r, 20));
  const t0 = performance.now();
  let report;
  try {
    report = JSON.parse(audit_csv(state.bytes, JSON.stringify(options())));
  } catch (e) {
    setStatus("The analysis failed: " + (e && e.message ? e.message : "unknown error"), true);
    return;
  }
  if (report.error) {
    setStatus(report.error, true);
    return;
  }
  renderRoles(report);
  renderReport(report);
  setStatus(`${state.name}: ${num(report.rows)} rows measured in ${((performance.now() - t0) / 1000).toFixed(2)} s, in this tab.`);
}

function load(bytes, name, preset) {
  state.bytes = bytes;
  state.name = name;
  state.roles = new Map(preset || []);
  state.rolesTouched = Boolean(preset);
  $("fraction").value = "";
  return run();
}

async function loadFile(file) {
  if (!file) return;
  if (file.size > 300 * 1024 * 1024) {
    setStatus("That file is over 300 MB. Use the command-line tool for files this size.", true);
    return;
  }
  setStatus("Reading " + file.name + "…");
  await load(new Uint8Array(await file.arrayBuffer()), file.name);
}

const drop = $("drop");
drop.addEventListener("click", () => $("file").click());
drop.addEventListener("keydown", (e) => {
  if (e.key === "Enter" || e.key === " ") { e.preventDefault(); $("file").click(); }
});
$("file").addEventListener("change", (e) => loadFile(e.target.files[0]));
for (const ev of ["dragenter", "dragover"]) {
  drop.addEventListener(ev, (e) => { e.preventDefault(); drop.classList.add("over"); });
}
drop.addEventListener("dragleave", () => drop.classList.remove("over"));
drop.addEventListener("drop", (e) => {
  e.preventDefault();
  drop.classList.remove("over");
  loadFile(e.dataTransfer.files[0]);
});
// A file dropped beside the target must not navigate the tab to it.
for (const ev of ["dragover", "drop"]) window.addEventListener(ev, (e) => e.preventDefault());

$("demo").addEventListener("click", async () => {
  setStatus("Generating synthetic patients…");
  await ready();
  // The roles a careful person would pick for this table.
  const preset = [["record_id", "ignore"], ["age", "qi"], ["sex", "qi"], ["postcode", "qi"], ["birth_date", "qi"],
    ["occupation", "ignore"], ["income", "ignore"], ["diagnosis", "sensitive"], ["admitted_at", "ignore"]];
  await load(new TextEncoder().encode(demo_csv(5000, 1)), "synthetic-patients.csv", preset);
});
$("rerun").addEventListener("click", () => { state.rolesTouched = true; run(); });
$("run-fix").addEventListener("click", async () => {
  if (!state.bytes) return;
  await ready();
  const o = options();
  o.target_k = Math.max(2, parseInt($("target-k").value, 10) || 5);
  o.max_suppression = Math.min(0.5, Math.max(0, (parseFloat($("max-supp").value) || 0) / 100));
  delete o.min_k;
  if (!o.qi) o.qi = [...state.roles].filter(([, role]) => role === "qi").map(([n]) => n);
  $("fix-out").replaceChildren(h("p", { class: "mut" }, "Searching…"));
  await new Promise((r) => setTimeout(r, 20));
  const f = JSON.parse(fix_csv(state.bytes, JSON.stringify(o)));
  if (f.error) $("fix-out").replaceChildren(h("p", { class: "bad" }, f.error));
  else renderFix(f);
});

$("selftest").addEventListener("click", async () => {
  const out = $("selftest-out");
  let blocked = 0;
  const onViolation = () => { blocked += 1; };
  document.addEventListener("securitypolicyviolation", onViolation);
  let result;
  try {
    await fetch("https://example.com/howunique-selftest", { mode: "no-cors" });
    result = "The request went out. That should be impossible: please report it.";
  } catch {
    result = "Refused by the browser before it left the page.";
  }
  await new Promise((r) => setTimeout(r, 50));
  document.removeEventListener("securitypolicyviolation", onViolation);
  out.textContent = result + (blocked ? ` (${blocked} policy violation recorded.)` : "");
});

ready().catch((e) => setStatus("Could not start the WebAssembly module: " + e.message, true));
