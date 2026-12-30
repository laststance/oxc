/**
 * Writes `ESLINT-RULES-LICENSE`: the copyright notice of every ESLint package we ported rules from.
 *
 * Run it after a change to `tasks/eslint_parity/originals.json`. The npm package ships the file,
 * because MIT and ISC ask to keep the notice in copies.
 */
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const ROOT = join(import.meta.dirname, "../..");
const TOOLS = join(ROOT, "tasks/eslint_parity");
const originals = JSON.parse(readFileSync(join(TOOLS, "originals.json"), "utf8"));

/** Two packages name ISC and an author in `package.json`, but ship no license file. */
function declaredLicense(name, license) {
  const { author } = JSON.parse(readFileSync(join(TOOLS, "node_modules", name, "package.json"), "utf8"));
  const holder = typeof author === "string" ? author : author?.name;
  if (license !== "ISC" || !holder) throw new Error(`no license file for ${name}, add its notice by hand`);
  return `Copyright (c) ${holder}

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH
REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY
AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT,
INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM
LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR
OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR
PERFORMANCE OF THIS SOFTWARE.`;
}

const notices = Object.entries(originals).map(([name, { version, license, repo }]) => {
  // Some releases leave the file out, so the clone is the second place to look
  const folders = [join(TOOLS, "node_modules", name), join(TOOLS, "originals", name.replace("/", "__"))];
  const file = folders.filter(existsSync).flatMap((folder) => readdirSync(folder).filter((entry) => /^(licen[sc]e|copying)/i.test(entry)).map((entry) => join(folder, entry)))[0];
  const text = file ? readFileSync(file, "utf8").trim() : declaredLicense(name, license);
  return `${"=".repeat(80)}\n${name} ${version} (${license})\nhttps://github.com/${repo}\n${"=".repeat(80)}\n\n${text}\n`;
});
writeFileSync(join(ROOT, "ESLINT-RULES-LICENSE"), `Rules in crates/oxc_linter/src/eslint_parity are Rust ports of rules from these packages.\nTheir tests are recorded in crates/oxc_linter/src/eslint_parity/cases.\n\n${notices.join("\n")}`);
console.log(`${notices.length} notices`);
