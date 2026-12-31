/**
 * What the import plugins report before and after other files change, in the words of
 * `port_cases/import_file.rs`.
 *
 * Both keep facts about files between two runs. The setting `cache.lifetime` says for how long.
 * `library-ports.mjs` calls this.
 *
 * The answer of the originals can depend on a file that was linted `earlier`. We give the one that a file
 * gets when it is linted first, so this leaves that file out.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { Linter } from "eslint-9";
import importPlugin from "eslint-plugin-import";
import importXPlugin from "eslint-plugin-import-x";

const PLUGINS = { import: importPlugin, "import-x": importXPlugin };

export function want(input) {
  const folder = mkdtempSync(join(realpathSync(tmpdir()), "import-file-"));
  try {
    const { plugin, rule, options, settings, path, code, runs } = JSON.parse(JSON.stringify(input).replaceAll("$FOLDER", folder));
    const linter = new Linter({ cwd: folder, configType: "flat" });
    const config = [{ plugins: { [plugin]: PLUGINS[plugin] }, rules: { [`${plugin}/${rule}`]: ["error", ...options] }, settings }];
    return runs.map((files, run) => {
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
      const messages = linter.verify(code, config, { filename: join(folder, path) });
      if (messages.some(({ fatal, ruleId }) => fatal || ruleId === null)) throw new Error(JSON.stringify(messages));
      return `${messages.map(({ line, column }) => `${line}:${column}`).join(" ")}\n`;
    }).join("");
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

/** Programs that ask about one file, with what the file is at first and later. */
const CHANGES = [
  { rule: "named", code: "import { a } from './b.js';", states: { good: { "b.js": "export const a = 1;" }, bad: { "b.js": "export const c = 1;" } } },
  { rule: "default", code: "import a from './b.js';", states: { good: { "b.js": "export default 1;" }, bad: { "b.js": "export const c = 1;" } } },
  { rule: "no-unresolved", code: "import './b.js';", states: { good: { "b.js": "" }, bad: { "b.js": null } }, starts: { bad: {} } },
  { rule: "no-unresolved", code: "import './B.js';", states: { good: { "b.js": null, "B.js": "" }, bad: { "B.js": null, "b.js": "" } }, starts: { good: { "B.js": "" }, bad: { "b.js": "" } } },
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
  plugin === "import-x" && rule === "no-unresolved" && !code.includes("B.js") && settings["import-x/cache"]?.lifetime <= 0
  && runs.some((files) => Object.values(files).includes(null));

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

export const seeds = () => [PROJECT_INPUT, ...INPUTS];

export const generate = ({ pick }) => pick(INPUTS);
