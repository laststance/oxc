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

/** The license files of the folders that a package or a clone can be in. */
const licenseFiles = (...folders) =>
  folders.filter(existsSync).flatMap((folder) => readdirSync(folder).filter((entry) => /^(licen[sc]e|copying)/i.test(entry)).map((entry) => join(folder, entry)));

const section = (title, url, text) => `${"=".repeat(80)}\n${title}\n${url}\n${"=".repeat(80)}\n\n${text}\n`;

const notices = Object.entries(originals).map(([name, { version, license, repo }]) => {
  // Some releases leave the file out, so the clone is the second place to look
  const [file] = licenseFiles(join(TOOLS, "node_modules", name), join(TOOLS, "originals", name.replace("/", "__")));
  const text = file ? readFileSync(file, "utf8").trim() : declaredLicense(name, license);
  return section(`${name} ${version} (${license})`, `https://github.com/${repo}`, text);
});

/**
 * Packages that are no plugins, whose tables a rule or a helper of the rules copies:
 * `utils/jsx_a11y_data.rs`, `utils/language_tags_data.rs`, the terms in `autocomplete_valid.rs`
 * and `emoji_regex.txt`.
 */
const TABLES = ["aria-query", "axobject-query", "axe-core", "emoji-regex", "jsx-ast-utils", "language-subtag-registry", "language-tags"];

/** The MIT License behind a copyright line. */
const mit = (holder) => `Copyright (c) ${holder}

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
associated documentation files (the "Software"), to deal in the Software without restriction,
including without limitation the rights to use, copy, modify, merge, publish, distribute,
sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT
OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.`;

/** These ship no license file. */
const WITHOUT_FILE = {
  "language-subtag-registry": "Dedicated to the public domain under CC0 1.0 Universal:\nhttps://creativecommons.org/publicdomain/zero/1.0/",
  "language-tags": mit("2013, Matthew Caruana Galizia"),
  "natural-compare": mit("2012-2015 Lauri Rooden <lauri@rooden.ee>"),
};

/**
 * Packages that the originals use, and that `utils/` has a port of. A path names the copy that one
 * original brings along, because version 3 and 11 of `minimatch` have different licenses.
 */
const PORTS = [
  "@eslint-community/eslint-utils", "@eslint-community/regexpp", "@rtsao/scc", "brace-expansion", "comment-parser", "damerau-levenshtein", "doctrine", "eslint-scope", "esquery", "fast-diff",
  "ignore", "is-glob", "minimatch", "eslint/node_modules/minimatch", "natural-compare", "prettier", "prettier-linter-helpers",
];

const noticeOf = (path) => {
  const folder = join(TOOLS, "node_modules", path);
  const { name, version, license, repository } = JSON.parse(readFileSync(join(folder, "package.json"), "utf8"));
  // `doctrine` holds code of two other projects, with a file for each
  const text = licenseFiles(folder).map((file) => readFileSync(file, "utf8").trim()).join("\n\n") || WITHOUT_FILE[name];
  if (!text) throw new Error(`no license file for ${name}, add its notice by hand`);
  // Some packages only name the repository, as in `eslint/js`
  const url = (repository.url ?? repository).replace(/^git\+|\.git$/g, "").replace(/^(git|ssh):\/\/(git@)?/, "https://").replace(/^git@github\.com:/, "https://github.com/").replace(/^(github:)?(?=[\w.-]+\/[\w.-]+$)/, "https://github.com/");
  return section(`${name} ${version} (${license})`, url, text);
};
const [tables, ports] = [TABLES, PORTS].map((paths) => paths.map(noticeOf));
// The npm package of `prettier` has it inside, so it is in no folder of its own
ports.push(section("editorconfig-without-wasm 0.2.1 (MIT)", "https://github.com/fisker/editorconfig-core-js-without-wasm", mit("2012 EditorConfig Team")));
writeFileSync(join(ROOT, "ESLINT-RULES-LICENSE"), `Rules in crates/oxc_linter/src/eslint_parity are Rust ports of rules from these packages.\nTheir tests are recorded in crates/oxc_linter/src/eslint_parity/cases.\n\n${notices.join("\n")}\nThe rules also copy tables from these packages.\n\n${tables.join("\n")}\nTheir helpers are Rust ports of these packages.\n\n${ports.join("\n")}`);
console.log(`${notices.length + tables.length + ports.length} notices`);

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
