/**
 * Writes `ESLINT-RULES-LICENSE`: the copyright notice of every ESLint package we ported rules from, and of every
 * library that their helpers are ports of. Writes `TSRS-LICENSE` too: the license and notices of the type checker
 * inside the binary.
 *
 * Run it after a change to `tasks/eslint_parity/originals.json`, after a new port in
 * `tasks/eslint_parity/library-ports/`, and after a change to the version of `tsrs`. The npm packages ship the files,
 * because MIT, ISC and Apache-2.0 ask to keep the notice in copies. `collect-licenses.test.mjs` fails if it did not run.
 */
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { portNames } from "../../tasks/eslint_parity/library-ports.mjs";

const ROOT = join(import.meta.dirname, "../..");
const TOOLS = join(ROOT, "tasks/eslint_parity");
const originals = JSON.parse(readFileSync(join(TOOLS, "originals.json"), "utf8"));

/**
 * What the helpers in `utils/` are ports of, by the name of each script in `tasks/eslint_parity/library-ports/`.
 *
 * A path names the copy that one original brings along, because version 3 and 11 of `minimatch` have different
 * licenses. An empty list is code of our own, which only has to give the same answers.
 */
export const LIBRARY_PORTS = {
  broken_module: ["es-module-lexer"],
  code_path: ["eslint", "eslint-plugin-react-hooks"],
  collation: ["ICU and CLDR"],
  config_comment: ["@eslint/plugin-kit", "levn", "type-check"],
  ecma_regex: [],
  esquery: ["esquery"],
  // Our own code but for one pattern of the plugin. It looks for what `@babel/eslint-parser` reads
  import_babel: ["eslint-plugin-import-x"],
  import_default_name: ["eslint-plugin-import-x"],
  import_doc: ["comment-parser", "doctrine"],
  import_file: ["eslint-plugin-import", "eslint-plugin-import-x", "eslint-import-resolver-node", "eslint-import-resolver-typescript", "resolve"],
  import_groups: ["@rtsao/scc"],
  is_glob: ["is-glob"],
  js_date: ["V8"],
  js_number: ["V8"],
  js_text: ["acorn-jsx"],
  json_error: ["V8"],
  // Node.js has `minimatch` 10 inside, with the license of version 11
  matches_glob: ["Node.js", "eslint/node_modules/minimatch"],
  minimatch: ["minimatch", "eslint/node_modules/minimatch", "brace-expansion", "@isaacs/nonrecursive-glob-match"],
  natural_compare: ["natural-compare"],
  node_ignore: ["ignore"],
  npm_client: ["eslint-plugin-import-x"],
  picomatch: ["micromatch/node_modules/picomatch"],
  prettier_config: ["prettier", "editorconfig-without-wasm"],
  prettier_format: ["prettier"],
  reference_tracker: ["@eslint-community/eslint-utils"],
  regexpp: ["@eslint-community/regexpp"],
  scope_manager: ["eslint/node_modules/eslint-scope", "@typescript-eslint/eslint-plugin"],
  static_value: ["@eslint-community/eslint-utils"],
  text_diff: ["fast-diff", "prettier-linter-helpers"],
};

/** Ports that no script of `library-ports/` compares, because the cases of the rules reach all of them. */
const OTHER_PORTS = [
  "@interlace/eslint-devkit", "compare-versions", "damerau-levenshtein", "fast-glob", "get-tsconfig", "semver", "string-ts", "ts-api-utils",
  // `node_path.rs` and `array_sort.rs`
  "Node.js", "V8",
  // The copy in `crates/`, which the parser of the fork uses
  "unicode-id-start",
];

/**
 * Packages that are no plugins, whose tables a rule or a helper of the rules copies:
 * `utils/jsx_a11y_data.rs`, `utils/language_tags_data.rs`, the terms in `autocomplete_valid.rs`, `emoji_regex.txt`,
 * the fields in `utils/esquery.rs` and the versions in `enforce_node_protocol_usage.rs`.
 */
const TABLES = ["aria-query", "axobject-query", "axe-core", "emoji-regex", "eslint-visitor-keys", "is-core-module", "jsx-ast-utils", "language-subtag-registry", "language-tags"];

const nameOf = (path) => path.split("node_modules/").at(-1);

/**
 * Finds what a file of notices lacks.
 *
 * The script calls it for the file that it is about to write, and `collect-licenses.test.mjs` for the committed one.
 *
 * @param text - The content of `ESLINT-RULES-LICENSE`.
 * @param plugins - The content of `originals.json`.
 * @param ports - The names of the scripts in `library-ports/`.
 * @returns One line for each plugin and each port without a notice.
 */
export function missingNotices(text, plugins, ports) {
  const titles = [...text.matchAll(/^={80}\n(.+)\nhttps/gm)].map(([, title]) => title);
  const has = (path) => titles.some((title) => title.startsWith(`${nameOf(path)} `));
  return [
    ...Object.entries(plugins).filter(([name, { version, license }]) => !titles.includes(`${name} ${version} (${license})`)).map(([name, { version }]) => `${name} ${version}`),
    ...ports.filter((port) => !(port in LIBRARY_PORTS)).map((port) => `library-ports/${port}.mjs is not in LIBRARY_PORTS`),
    ...ports.flatMap((port) => (LIBRARY_PORTS[port] ?? []).filter((path) => !has(path)).map((path) => `${nameOf(path)}, for library-ports/${port}.mjs`)),
  ];
}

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

const readAll = (files) => files.map((file) => readFileSync(file, "utf8").trim()).join("\n\n");

/** The notice of a plugin in `originals.json`. */
function pluginNotice([name, { version, license, repo }]) {
  // Some releases leave the file out, so the clone is the second place to look
  const [file] = licenseFiles(join(TOOLS, "node_modules", name), join(TOOLS, "originals", name.replace("/", "__")));
  return section(`${name} ${version} (${license})`, `https://github.com/${repo}`, file ? readAll([file]) : declaredLicense(name, license));
}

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

/** What is no npm package of its own: its title, its place and its license. */
const WITHOUT_PACKAGE = {
  // The rest of its LICENSE is about the libraries inside
  "Node.js": ["Node.js 24 (MIT)", "https://github.com/nodejs/node", () => readAll([join(import.meta.dirname, "notices/nodejs.txt")])],
  V8: ["V8 13.6 (BSD-3-Clause)", "https://github.com/v8/v8", () => readAll([join(import.meta.dirname, "notices/v8.txt")])],
  // `collation/order.txt` has the order of their characters
  "ICU and CLDR": ["ICU and CLDR 78 (Unicode-3.0)", "https://github.com/unicode-org/icu", () => readAll([join(import.meta.dirname, "notices/icu.txt")])],
  "unicode-id-start": ["unicode-id-start 1.4.0 (MIT AND Unicode-3.0)", "https://github.com/Boshen/unicode-id-start", () => readAll(["LICENSE-MIT", "LICENSE-UNICODE"].map((file) => join(ROOT, "crates/unicode-id-start", file)))],
  // The npm package of `prettier` has it inside
  "editorconfig-without-wasm": ["editorconfig-without-wasm 0.2.1 (MIT)", "https://github.com/fisker/editorconfig-core-js-without-wasm", () => mit("2012 EditorConfig Team")],
};

/** The notice of a package in `node_modules`, or of an entry of `WITHOUT_PACKAGE`. */
function libraryNotice(path) {
  if (path in WITHOUT_PACKAGE) {
    const [title, url, text] = WITHOUT_PACKAGE[path];
    return section(title, url, text());
  }
  // Like Node.js: a package that no original brings along in another version is at the top
  const folder = [path, nameOf(path)].map((place) => join(TOOLS, "node_modules", place)).find(existsSync);
  if (!folder) throw new Error(`${path} is not in tasks/eslint_parity/node_modules`);
  const { name, version, license, repository } = JSON.parse(readFileSync(join(folder, "package.json"), "utf8"));
  // `doctrine` holds code of two other projects, with a file for each
  const text = readAll(licenseFiles(folder)) || WITHOUT_FILE[name];
  if (!text) throw new Error(`no license file for ${name}, add its notice by hand`);
  // Some packages only name the repository, as in `eslint/js`
  const url = (repository.url ?? repository).replace(/^git\+|\.git$/g, "").replace(/^(git|ssh):\/\/(git@)?/, "https://").replace(/^git@github\.com:/, "https://github.com/").replace(/^(github:)?(?=[\w.-]+\/[\w.-]+$)/, "https://github.com/");
  return section(`${name} ${version} (${license})`, url, text);
}

/** Writes both files. */
function main() {
  const plugins = Object.entries(originals).map(pluginNotice);
  const tables = TABLES.map(libraryNotice);
  const paths = new Set([...Object.values(LIBRARY_PORTS).flat(), ...OTHER_PORTS]);
  const ports = [...paths].filter((path) => !(path in originals)).sort((a, b) => (nameOf(a) < nameOf(b) ? -1 : 1)).map(libraryNotice);
  const text = `Rules in crates/oxc_linter/src/eslint_parity are Rust ports of rules from these packages.\nTheir tests are recorded in crates/oxc_linter/src/eslint_parity/cases.\n\n${plugins.join("\n")}\nThe rules also copy tables from these packages.\n\n${tables.join("\n")}\nTheir helpers are Rust ports of these packages.\n\n${ports.join("\n")}`;
  const missing = missingNotices(text, originals, portNames());
  if (missing.length > 0) throw new Error(`no notice for:\n${missing.join("\n")}`);
  writeFileSync(join(ROOT, "ESLINT-RULES-LICENSE"), text);
  console.log(`${plugins.length + tables.length + ports.length} notices`);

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
}

if (process.argv[1] === import.meta.filename) main();
