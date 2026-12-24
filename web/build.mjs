// Assemble web/dist/index.html: one file, everything inlined, with the
// Content Security Policy pinned to the SHA-256 of the inlined script and style.
import { readFile, writeFile, mkdir, rm } from "node:fs/promises";
import { createHash } from "node:crypto";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const bindgen = path.join(here, ".bindgen");
const read = (p) => readFile(p, "utf8");
const hash = (text) => "sha256-" + createHash("sha256").update(text, "utf8").digest("base64");

const wasm = await readFile(path.join(bindgen, "howunique_wasm_bg.wasm"));
const glue = await read(path.join(bindgen, "howunique_wasm.js"));
const app = await read(path.join(here, "site", "app.js"));
const style = await read(path.join(here, "site", "style.css"));
let html = await read(path.join(here, "site", "index.html"));

const script = [
  `const WASM_BASE64 = "${wasm.toString("base64")}";`,
  glue,
  `(() => {\n${app}\n})();`,
].join("\n");

for (const [name, text] of [["script", script], ["style", style]]) {
  // Either would end the inline element early and change what gets hashed.
  if (/<\/(script|style)|<!--/i.test(text)) throw new Error(`the inlined ${name} contains an HTML terminator`);
}
if (/\bimport\s*\(|\bimport\.meta\b/.test(app)) throw new Error("app.js must not import anything");

const replaceOnce = (needle, value) => {
  if (html.split(needle).length !== 2) throw new Error(`expected exactly one ${needle}`);
  html = html.replace(needle, () => value);
};
replaceOnce("/*__STYLE__*/", style);
replaceOnce("/*__SCRIPT__*/", script);
replaceOnce("__STYLE_HASH__", hash(style));
replaceOnce("__SCRIPT_HASH__", hash(script));

await rm(path.join(here, "dist"), { recursive: true, force: true });
await mkdir(path.join(here, "dist"));
await writeFile(path.join(here, "dist", "index.html"), html);
await writeFile(path.join(here, "dist", ".nojekyll"), "");
console.log(`dist/index.html  ${(html.length / 1024).toFixed(0)} KiB  wasm ${(wasm.length / 1024).toFixed(0)} KiB`);
