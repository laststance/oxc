/**
 * Writes `ESLINT-RULES-LICENSE`: the copyright notice of every ESLint package we ported rules from,
 * and `TSRS-LICENSE`: the license and notices of the type checker inside the binary.
 *
 * Run it after a change to `tasks/eslint_parity/originals.json` or to the version of `tsrs`. The npm
 * packages ship the files, because MIT, ISC and Apache-2.0 ask to keep the notice in copies.
 */
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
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

/** Packages that an original uses, and that `eslint_parity/utils` has a port of. */
const HELPERS = {
  "fast-diff": { license: "Apache-2.0", repo: "jhchen/fast-diff" },
  "prettier-linter-helpers": { license: "MIT", repo: "prettier/prettier-linter-helpers" },
};
for (const [name, helper] of Object.entries(HELPERS)) {
  helper.version = JSON.parse(readFileSync(join(TOOLS, "node_modules", name, "package.json"), "utf8")).version;
}

const notices = Object.entries({ ...originals, ...HELPERS }).map(([name, { version, license, repo }]) => {
  // Some releases leave the file out, so the clone is the second place to look
  const folders = [join(TOOLS, "node_modules", name), join(TOOLS, "originals", name.replace("/", "__"))];
  const file = folders.filter(existsSync).flatMap((folder) => readdirSync(folder).filter((entry) => /^(licen[sc]e|copying)/i.test(entry)).map((entry) => join(folder, entry)))[0];
  const text = file ? readFileSync(file, "utf8").trim() : declaredLicense(name, license);
  return `${"=".repeat(80)}\n${name} ${version} (${license})\nhttps://github.com/${repo}\n${"=".repeat(80)}\n\n${text}\n`;
});
writeFileSync(join(ROOT, "ESLINT-RULES-LICENSE"), `Rules in crates/oxc_linter/src/eslint_parity are Rust ports of rules from these packages.\nTheir tests are recorded in crates/oxc_linter/src/eslint_parity/cases.\n\n${notices.join("\n")}`);
console.log(`${notices.length} notices`);

// Every `tsrs` crate carries the same two files
const version = readFileSync(join(ROOT, "Cargo.toml"), "utf8").match(/^tsrs_checker = "=(.+)"$/m)[1];
const registry = join(process.env.CARGO_HOME ?? join(homedir(), ".cargo"), "registry/src");
const crate = readdirSync(registry).map((index) => join(registry, index, `tsrs_checker-${version}`)).find(existsSync);
if (!crate) throw new Error(`tsrs_checker ${version} is not in ${registry}, run cargo fetch first`);
const [notice, license] = ["NOTICE", "LICENSE"].map((file) => readFileSync(join(crate, file), "utf8").trim());
writeFileSync(
  join(ROOT, "TSRS-LICENSE"),
  `The oxlint binary contains the \`tsrs\` crates ${version} (https://github.com/oxc-project/tsrs).\ncrates/oxc_type_aware/src/engine.rs is a changed copy of one of their files.\n\n${"=".repeat(80)}\nNOTICE\n${"=".repeat(80)}\n\n${notice}\n\n${"=".repeat(80)}\nLICENSE\n${"=".repeat(80)}\n\n${license}\n`,
);
