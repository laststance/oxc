/**
 * What the import plugins report before and after other files change, in the words of
 * `port_cases/import_file.rs`.
 *
 * Both keep facts about files between two runs. The setting `cache.lifetime` says for how long.
 * `library-ports.mjs` calls this.
 *
 * An input with `paths` asks `fileExistsWithCaseSync` alone, which compares each part of a path with the
 * names in its folder. The originals skip that on a file system where casing counts, so this loads them
 * as if there was none.
 *
 * The answer of the originals can depend on a file that was linted `earlier`. We give the one that a file
 * gets when it is linted first, so this leaves that file out.
 */
import fs, { chmodSync, mkdirSync, mkdtempSync, realpathSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import * as typescriptParser from "@typescript-eslint/parser";
import { Linter } from "eslint-9";
import importPlugin from "eslint-plugin-import";
import importXPlugin from "eslint-plugin-import-x";

const PLUGINS = { import: importPlugin, "import-x": importXPlugin };

/** What `@babel/eslint-parser` needs, in case the settings name it for imported files. */
const presets = ["@babel/preset-react", "@babel/preset-flow"].map((name) => createRequire(import.meta.url).resolve(name));
export const BABEL_OPTIONS = { ecmaFeatures: { jsx: true }, requireConfigFile: false, babelOptions: { babelrc: false, configFile: false, presets, parserOpts: { plugins: ["exportDefaultFrom"] } } };

/** `fileExistsWithCaseSync` of both plugins, in copies that found `reSOLVE.js` when they loaded. */
const require = createRequire(realpathSync(join(import.meta.dirname, "../node_modules/eslint-plugin-import/package.json")));
const RESOLVE = require.resolve("eslint-module-utils/resolve");
const loaded = require.cache[RESOLVE];
delete require.cache[RESOLVE];
const { existsSync } = fs;
fs.existsSync = (path) => String(path).includes("reSOLVE") || existsSync(path);
const CASING = {
  import: require(RESOLVE).fileExistsWithCaseSync,
  "import-x": (await import(`${new URL("../node_modules/eslint-plugin-import-x/lib/utils/resolve.js", import.meta.url)}?casing`)).fileExistsWithCaseSync,
};
fs.existsSync = existsSync;
require.cache[RESOLVE] = loaded;

/** Writes the files of a run, or removes the ones with `null`. */
function writeFiles(folder, files, run) {
  for (const [name, text] of Object.entries(files)) {
    const file = join(folder, name);
    if (text === null) {
      rmSync(file);
      continue;
    }
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, text);
    // Two runs can follow within one tick of the clock
    utimesSync(file, 1_000_000 + run, 1_000_000 + run);
  }
}

/** Asks about each path in turn, after the files of each run. */
function wantCasing(folder, { plugin, cwd, isStrict, lifetime, paths, runs }) {
  const before = process.cwd();
  try {
    return runs.map((files, run) => {
      writeFiles(folder, files, run);
      process.chdir(cwd);
      return `${paths.map((path) => CASING[plugin](path, { lifetime }, isStrict)).join(" ")}\n`;
    }).join("");
  } finally {
    process.chdir(before);
  }
}

export function want(input) {
  const folder = mkdtempSync(join(realpathSync(tmpdir()), "import-file-"));
  try {
    if (input.paths) return wantCasing(folder, JSON.parse(JSON.stringify(input).replaceAll("$FOLDER", folder)));
    const { plugin, rule, options, settings, path, code, runs, unlisted } = JSON.parse(JSON.stringify(input).replaceAll("$FOLDER", folder));
    const linter = new Linter({ cwd: folder, configType: "flat" });
    const config = [{ plugins: { [plugin]: PLUGINS[plugin] }, rules: { [`${plugin}/${rule}`]: ["error", ...options] }, settings, files: ["**/*.*"], languageOptions: { ...(path.endsWith(".ts") && { parser: typescriptParser }), parserOptions: BABEL_OPTIONS } }];
    return runs.map((files, run) => {
      writeFiles(folder, files, run);
      if (unlisted) chmodSync(join(folder, unlisted), 0o311);
      const messages = linter.verify(code, config, { filename: join(folder, path) });
      if (messages.some(({ fatal, ruleId }) => fatal || ruleId === null)) throw new Error(JSON.stringify(messages));
      return `${messages.map(({ line, column }) => `${line}:${column}`).join(" ")}\n`;
    }).join("");
  } finally {
    if (input.unlisted) chmodSync(join(folder, input.unlisted), 0o755);
    rmSync(folder, { recursive: true, force: true });
  }
}

/** Programs that ask about one file, with what the file is at first and later. */
const CHANGES = [
  { rule: "named", code: "import { a } from './b.js';", states: { good: { "b.js": "export const a = 1;" }, bad: { "b.js": "export const c = 1;" } } },
  { rule: "default", code: "import a from './b.js';", states: { good: { "b.js": "export default 1;" }, bad: { "b.js": "export const c = 1;" } } },
  { rule: "no-unresolved", code: "import './b.js';", states: { good: { "b.js": "" }, bad: { "b.js": null } }, starts: { bad: {} } },
  { rule: "no-unresolved", code: "import './B.js';", states: { good: { "b.js": null, "B.js": "" }, bad: { "B.js": null, "b.js": "" } }, starts: { good: { "B.js": "" }, bad: { "b.js": "" } } },
  // Neither the folder of this file nor `node_modules` is there
  { rule: "no-unresolved", path: "one/a.js", code: "import '../b.js';", states: { good: { "b.js": "" }, bad: { "b.js": null } }, starts: { bad: { "c.js": "" } } },
  { rule: "no-unresolved", code: "import 'a/../../b.js';", states: { good: { "b.js": "" }, bad: { "b.js": null } }, starts: { bad: {} } },
  { rule: "no-relative-packages", path: "one/a.js", code: "import '../two/b.js';", states: { good: { "one/package.json": '{ "name": "same" }' }, bad: { "one/package.json": '{ "name": "one" }' } }, always: { "two/package.json": '{ "name": "same" }', "two/b.js": "" } },
];

const inputOf = (plugin, { rule, code, path = "a.js", states, starts = {}, always = {} }, order, cache) => ({
  plugin, rule, options: [], settings: cache === undefined ? {} : { [`${plugin}/cache`]: { lifetime: cache } }, path, code,
  runs: order.map((state, run) => (run === 0 ? { ...always, ...(starts[state] ?? states[state]) } : state === order[run - 1] ? {} : states[state])),
});

const ORDERS = [["good", "bad"], ["bad", "good"], ["bad", "bad", "good", "bad"]];
const LIFETIMES = [undefined, 0, 30, 1e300, -1, "∞", "Infinity"];

// Linux says that `B.js` is missing and not that its casing is wrong, and nobody keeps that answer
const isSameOnLinux = ({ code }, [first], lifetime) => !code.includes("B.js") || first === "good" || lifetime <= 0;

/**
 * Whether only a file system that ignores casing gives this answer.
 *
 * The resolver of `eslint-plugin-import-x` still finds a file that is gone. On a Mac, the check of the
 * casing then misses its name in the folder. Linux has no such check, and there the original says
 * nothing. `library-ports.mjs` marks these cases, and `cargo test` leaves them out on Linux.
 */
export const ignoresCasing = ({ plugin, rule, code, runs, settings }) =>
  plugin === "import-x" && rule === "no-unresolved" && settings["import-x/cache"]?.lifetime <= 0
  && runs.some((files) => files[code.match(/'\.\/(.*)'/)[1]] === null);

/** Every user but root may only open files in this folder, and not ask for their names. */
const UNLISTED = Object.keys(PLUGINS).map((plugin) => ({
  ...inputOf(plugin, { rule: "named", code: "import { a } from './two/b.js';", states: { good: { "two/b.js": "export const a = 1;" }, bad: { "two/b.js": "export const c = 1;" } } }, ["bad", "good"]),
  unlisted: "two",
}));

/** Changes that share one time, so that nobody can tell from it that there was a second one. */
const AT_ONE_TIME = Object.keys(PLUGINS).flatMap((plugin) => CHANGES.filter(({ rule }) => rule === "no-relative-packages").flatMap((change) =>
  [["good", "bad"], ["bad", "good"]].map((order) => ({ ...inputOf(plugin, change, order), sameTime: true }))));

const CASING_PATHS = ["/", "$FOLDER", "$FOLDER/app", "$FOLDER/APP", ...["app/", "app/src/", "other/"].flatMap((folder) => ["a.js", "A.js", "none.js"].flatMap((name) => ["", "?x", "#x", "?x#y"].map((end) => `$FOLDER/${folder}${name}${end}`))), "a.js", "A.js", "none.js", "a.js?x", "src/a.js", "src/A.js", "$FOLDER/app/SRC", "$FOLDER/app/src", "$FOLDER/app/none"];
const CASING_RUNS = [
  [{ "app/a.js": "", "app/src/a.js": "", "other/a.js": "" }],
  [{ "app/a.js": "", "app/src/a.js": "", "other/a.js": "" }, { "app/a.js": null, "app/A.js": "" }],
  [{ "app/A.js": "", "app/src/a.js": "", "other/A.js": "" }, { "app/A.js": null, "app/a.js": "", "app/none.js": "" }],
];
const casingOf = (plugin, isStrict, lifetime, runs, paths) => ({ plugin, cwd: "$FOLDER/app", isStrict, lifetime, paths, runs });
const CASING_INPUTS = Object.keys(PLUGINS).flatMap((plugin) => [true, false].flatMap((isStrict) => [0, 30, 1e300].flatMap((lifetime) =>
  CASING_RUNS.flatMap((runs) => CASING_PATHS.map((path) => casingOf(plugin, isStrict, lifetime, runs, [path]))))));

const INPUTS = Object.keys(PLUGINS).flatMap((plugin) => CHANGES.flatMap((change) => ORDERS.flatMap((order) =>
  LIFETIMES.filter((lifetime) => isSameOnLinux(change, order, lifetime)).map((lifetime) => inputOf(plugin, change, order, lifetime)))));

/**
 * Only `a` finds the package `dep`, so nothing that all files share may say that `shared` uses it. Only
 * `eslint-plugin-import-x` looks for a package from the linted file.
 */
const PROJECT = {
  "a/index.js": "export {};", "a/packages/dep/package.json": '{ "main": "../../../lib/dep.js" }',
  "lib/dep.js": "export const value = 1;", "shared/index.js": "import { value } from 'dep';",
};
const PROJECT_INPUT = {
  plugin: "import-x", rule: "no-unused-modules", options: [{ unusedExports: true, src: ["$FOLDER"] }], settings: { "import-x/resolver": { node: { moduleDirectory: ["packages"] } } },
  path: "lib/dep.js", code: PROJECT["lib/dep.js"], earlier: "a/index.js", runs: [PROJECT],
};

export const seeds = () => [PROJECT_INPUT, ...INPUTS, ...UNLISTED, ...AT_ONE_TIME, ...CASING_INPUTS];

export const generate = ({ pick, chance, some }) =>
  chance(50) ? pick(INPUTS) : casingOf(pick(Object.keys(PLUGINS)), chance(50), pick([0, 30, 1e300]), pick(CASING_RUNS), some(4, () => pick(CASING_PATHS), 2));
