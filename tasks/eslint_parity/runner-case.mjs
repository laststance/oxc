/**
 * Turns a recorded case into what the Rust runner reads.
 *
 * `compare.mjs` and `write-cases.mjs` share it, so the table and `cargo test` see the same cases.
 */
import { existsSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { basename, dirname, extname, join, relative, resolve } from "node:path";
import ts from "typescript";
import { FILES_ROOT, filesFolderOf, ignoresCasing } from "./case-files.mjs";
import { needsTypes } from "./target-files.mjs";

/** Folder that a case with a mocked file runs in. Originals name it in their messages. */
export const MOCK_CWD = "/project";

/**
 * Finds the folder of the TypeScript project that a typed case belongs to.
 *
 * `lint-original.mjs` and `toRunnerCase` call it. A case names the clone as
 * `/tasks/eslint_parity/originals/…`, in front of which the recorder writes the folder of its checkout.
 * ESLint refuses to lint a file outside of the folder it works in.
 *
 * @returns The folder in this checkout, or `undefined` for a case without types.
 */
export function typedRootOf({ language: { typed, parserOptions } }) {
  if (!typed) return undefined;
  const root = parserOptions.tsconfigRootDir;
  const [, inOriginals] = root?.split(/\/tasks\/eslint_parity\/originals\//) ?? [];
  return inOriginals === undefined ? root : join(import.meta.dirname, "originals", inOriginals);
}

/** Oxc does not parse Flow. These cases are counted apart, never as a pass. */
export const isFlow = ({ code, language }) => /@flow/.test(code) || /hermes/.test(language.parser ?? "");

/** These have a scope, which the name of a folder leaves out. */
const SCOPED = { eslint_react: "@eslint-react", laststance_react_next: "@laststance/react-next" };

/**
 * Names a plugin the way a config lists it in `plugins`.
 *
 * `plugin_name` in `tasks/linter_codegen/src/rules_enum.rs` does the same for the Rust side.
 *
 * @param plugin - Folder of the plugin in `eslint_parity/rules/`, as in `originals.json`.
 */
export const configNameOf = (plugin) => SCOPED[plugin] ?? plugin.replaceAll("_", "-");

/**
 * Describes the project of a typed case for the runner.
 *
 * `project` holds the files of a test that writes a whole project. The runner puts them in a temp folder.
 *
 * @returns What `TypedProject` in `case.rs` reads, or `undefined` for a case without types.
 */
function typedProjectOf(testCase) {
  const { language: { parserOptions }, project: files } = testCase;
  if (files) return { root: parserOptions.tsconfigRootDir, tsconfig: "tsconfig.json", files };
  const root = typedRootOf(testCase);
  const project = parserOptions?.project;
  return root && { root, tsconfig: typeof project === "string" ? basename(project) : "tsconfig.json" };
}

/** Picks a file name that makes Oxc parse the code the way the original's parser did. */
function pathFor({ filename, language, expected, project, cwd }) {
  if (project) return relative(language.parserOptions.tsconfigRootDir, resolve(cwd, filename));
  if (filename) return filename;
  // A project lists these two files. `lint-original.mjs` picks between them the same way.
  if (language.typed) return language.jsx ? "react.tsx" : "file.ts";
  const namesTypescript = /typescript/.test(language.parser ?? "");
  // `expected.typescript` marks a test that names another parser but holds TypeScript. The original then
  // read it once more, with JSX. A `.ts` file is a module by default in ESLint. `toRunnerCase` makes Oxc
  // read these as TypeScript.
  if ((namesTypescript || expected?.typescript) && !["script", "commonjs"].includes(language.sourceType)) {
    return language.jsx || !namesTypescript ? "react.tsx" : "file.ts";
  }
  // ESLint puts a function scope around CommonJS files, and none around scripts
  if (language.sourceType === "commonjs" || (language.globalReturn && language.sourceType !== "module")) return "test.cjs";
  // Oxc guesses the kind of a `.js` or `.jsx` file from its `import` and `export` statements. Only
  // `.mjs` makes every file a module, which is what ESLint does by default.
  return language.sourceType === "script" ? "test.js" : "test.mjs";
}

/** Options of the original's parser that change what a rule reports. */
const PARSER_OPTIONS = ["emitDecoratorMetadata", "experimentalDecorators", "isolatedDeclarations", "jsxFragmentName", "jsxPragma"];

/**
 * The names that JSX stands for, as the parser of typescript-eslint takes them from the
 * `tsconfig.json` of a typed case. Oxlint reads them only from its config, so a user with such a
 * project writes them there, and the Rust rule gets them the same way. `toRunnerCase` calls it.
 *
 * @param project - What `typedProjectOf` returns.
 * @param parserOptions - Those of the case. What they set wins over the project.
 * @returns The parser options to add.
 */
function jsxOptionsOfProject(project, parserOptions) {
  if (!project) return {};
  const readFile = (path) => project.files?.[relative(project.root, path)] ?? ts.sys.readFile(path);
  const file = join(project.root, project.tsconfig);
  const { config = {} } = ts.readConfigFile(file, readFile);
  // Only the options matter, so no folder is searched for the files of the project
  const host = { ...ts.sys, readFile, readDirectory: () => [] };
  const { jsx, jsxFactory, jsxFragmentFactory } = ts.parseJsonConfigFileContent(config, host, dirname(file)).options;
  const rootName = (name) => name.split(".")[0].trim();
  const isAutomatic = jsx === ts.JsxEmit.ReactJSX || jsx === ts.JsxEmit.ReactJSXDev;
  return {
    ...(!("jsxPragma" in parserOptions) && (jsxFactory ? { jsxPragma: rootName(jsxFactory) } : isAutomatic && { jsxPragma: null })),
    ...(!("jsxFragmentName" in parserOptions) && jsxFragmentFactory && { jsxFragmentName: rootName(jsxFragmentFactory) }),
  };
}

/** ESLint has many spellings for a writable global, the config file format has one. */
const globalsFor = (globals = {}) =>
  Object.fromEntries(
    Object.entries(globals).map(([name, value]) => {
      const writable = [true, "true", "writable", "writeable"].includes(value);
      return [name, writable ? "writable" : value === "off" ? "off" : "readonly"];
    }),
  );

/**
 * Some originals change behavior with `languageOptions`, which Oxc does not have.
 * Without this the Rust rule would be compared with a setup that it was never told about.
 */
function settingsFor({ settings, expected, mockedFile, resolved, hidesPackageJson, language: { ecmaVersion, globalReturn, parser: parserName, parserOptions = {} } }, readsFiles, typed, readsProject) {
  const parser = {
    // Both this and `sourceType: "commonjs"` run as `.cjs`, but no-invalid-this tells them apart
    ...(globalReturn && { ecmaFeatures: { globalReturn } }),
    // Rules read these from the options of the TypeScript parser
    // Only the import rules look for a `tsconfig.json`. In other cases this is the clone on this computer
    ...(readsFiles && parserOptions.tsconfigRootDir && { tsconfigRootDir: parserOptions.tsconfigRootDir }),
    ...Object.fromEntries(PARSER_OPTIONS.filter((key) => key in parserOptions).map((key) => [key, parserOptions[key]])),
    ...jsxOptionsOfProject(typed, parserOptions),
    ...(readsProject && { project: parserOptions.project, projectService: parserOptions.projectService }),
  };
  const languageOptions = {
    ...(typeof ecmaVersion === "number" && { ecmaVersion }),
    // The import rules read other files with the parser of the linted one, and Babel reads the most.
    // `expected.typescript` says that the TypeScript parser took over, because Babel refused the code.
    // Babel reads the newest language, whatever `ecmaVersion` says
    ...((readsFiles || ecmaVersion < 7) && /babel/.test(parserName ?? "") && !expected?.typescript && { parser: parserName }),
    ...(Object.keys(parser).length > 0 && { parserOptions: parser }),
  };
  const known = Object.keys(languageOptions).length > 0 ? { ...settings, languageOptions } : settings;
  // Relative paths in options start at the folder that ESLint runs in. The runner stays in one folder
  if (readsFiles) return { ...known, eslintParityCase: { cwd: FILES_ROOT, resolved, hidesPackageJson } };
  // A Rust rule that reads a file takes this instead, in the builds that run cases
  return mockedFile === undefined ? known : { ...known, eslintParityCase: { mockedFile } };
}

/** Whether the options name a file of the case's project with another casing, which only Linux tells apart. */
function namesFileInOtherCasing({ options, project }) {
  const text = JSON.stringify(options);
  return Object.keys(project ?? {}).some((file) => !text.includes(`"${file}"`) && text.toLowerCase().includes(`"${file.toLowerCase()}"`));
}

/**
 * @param name - npm name of the original plugin.
 * @param plugin - Folder name of its rules in `oxc_linter`.
 * @param testCase - A line from `out/expected/`.
 */
export function toRunnerCase(name, plugin, testCase) {
  const readsFiles = filesFolderOf(name) !== undefined;
  // Oxlint lints no file without an extension, and one test names such a file
  // The same for the names in the tests of `eslint-plugin-prettier`. A longer one finds the same config
  const path = readsFiles && testCase.filename && !extname(testCase.filename) ? `${testCase.filename}.ts` : /\.(md|qqq|txt)$/.test(testCase.filename) ? `${testCase.filename}.js` : pathFor(testCase);
  const typed = typedProjectOf(testCase);
  // A rule without types looks for this file itself. `case.rs` adds the folder of the project. Few cases bring
  // their own project, and all others with `projectService` would repeat that here for nothing
  const readsProject = typed && (typeof testCase.language.parserOptions.project === "string" || testCase.project) && !needsTypes(plugin, testCase.rule);
  // Babel reads Flow types in imports, and TypeScript writes most of them the same way
  const holdsTypes = readsFiles && /babel/.test(testCase.language.parser ?? "") && /\b(type|interface)\b/.test(testCase.code);
  return {
    plugin: configNameOf(plugin),
    rule: testCase.rule,
    ...(testCase.also && { also: testCase.also }),
    code: testCase.code,
    options: testCase.options,
    settings: settingsFor(testCase, readsFiles, typed, readsProject),
    env: testCase.language.env,
    globals: globalsFor(testCase.language.globals),
    cwd: testCase.cwd ?? (testCase.mockedFile === undefined ? join(import.meta.dirname, "originals", name.replace("/", "__")) : MOCK_CWD),
    path,
    // The TypeScript parser reads TypeScript in a `.js` file, Oxc has to be told
    ...((/typescript/.test(testCase.language.parser ?? "") || testCase.expected?.typescript || holdsTypes) && /\.[cm]?jsx?$/.test(path) && { typescript: true }),
    ...(testCase.language.sourceType === "script" && { script: true }),
    ...(readsFiles && { files: name }),
    ...(((readsFiles && ignoresCasing(testCase, filesFolderOf(name))) || namesFileInOtherCasing(testCase)) && { ignores_casing: true }),
    cross_module: plugin.startsWith("import"),
    ...(typed && { typed }),
  };
}

/**
 * Environment for the runner, with the type-aware process that a typed rule without a parity version
 * needs.
 *
 * It has to be `tsrs-lint`. `tsgolint`, which Oxlint finds by itself, does not see the projects that
 * the runner keeps in memory. It puts the files of all cases into one project, where a name of one
 * case changes the types of another, in another way on every run. Without `pnpm install` in
 * `type-aware-process`, each case of such a rule fails with a text that names the missing file.
 */
export function runnerEnvironment() {
  // A worker's `node_modules` is a link into the main checkout, where this folder is installed too
  const tools = join(realpathSync(join(import.meta.dirname, "node_modules")), "..");
  return { OXLINT_TSGOLINT_PATH: join(tools, "type-aware-process/node_modules/.bin/tsrs-lint"), ...process.env };
}

/** Folders of the clones with the TypeScript projects that typed tests lint their code in. */
export const PROJECTS = {
  "@typescript-eslint/eslint-plugin": "packages/eslint-plugin/tests/fixtures",
  "@eslint-react/eslint-plugin": "testing/samples",
};

/** Written by `compare.mjs --accept`. The ids of recorded cases per package and rule. */
const CORE_DIFFERENCES = join(import.meta.dirname, "core-differences.json");

/**
 * Recorded cases that differ because a crate of upstream gives another result than the original's library.
 *
 * Only rules in `neverEqual` of `originals.json` have some: they run `oxc_formatter` or `oxc_react_compiler`,
 * which this repository never changes. One line per cause in `not-supported.jsonl` explains them. A case that is
 * not in the file still has to be equal, so a mistake on our side shows up.
 *
 * @param name - npm name of the original plugin.
 * @returns A function that tells whether a recorded case is one of them.
 */
export function readCoreDifferences(name) {
  const rules = existsSync(CORE_DIFFERENCES) ? (JSON.parse(readFileSync(CORE_DIFFERENCES, "utf8"))[name] ?? {}) : {};
  return ({ rule, id }) => rules[rule]?.includes(id) ?? false;
}

/** Writes the ids for one package, and keeps the other packages. A rule without ids gets no entry. */
export function writeCoreDifferences(name, rules) {
  const all = existsSync(CORE_DIFFERENCES) ? JSON.parse(readFileSync(CORE_DIFFERENCES, "utf8")) : {};
  const entries = Object.entries(rules).filter(([, ids]) => ids.length > 0).sort(([a], [b]) => (a < b ? -1 : 1));
  all[name] = Object.fromEntries(entries.map(([rule, ids]) => [rule, ids.sort()]));
  if (entries.length === 0) delete all[name];
  writeFileSync(CORE_DIFFERENCES, `${JSON.stringify(all, null, 1)}\n`);
}

export const programKey = (rule, code, options) => JSON.stringify([rule, code, options ?? []]);

/**
 * Reads the programs that cannot match their original, with the cause written down.
 *
 * Only these exact programs are excused. Every other case of the same rule still has to be equal.
 *
 * @param name - npm name of the original plugin.
 * @returns A function that tells whether a recorded case is one of them. Its `rules` holds their rules.
 */
export function readNotSupported(name) {
  const file = join(import.meta.dirname, "not-supported.jsonl");
  const entries = readFileSync(file, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)).filter((entry) => entry.package === name);
  const known = new Set(entries.map((entry) => programKey(entry.rule, entry.code, entry.options)));
  return Object.assign(({ rule, code, options }) => known.has(programKey(rule, code, options)), { rules: new Set(entries.map(({ rule }) => rule)) });
}

/**
 * Rules that never report. For every other rule, equal results without a single report would prove
 * nothing.
 *
 * `jsx-uses-react` and `jsx-uses-vars` mark variables as used, so `no-unused-vars` leaves them alone.
 * `eslint_parity/tests.rs` checks that. The others are rules of `eslint-plugin-react-hooks` 7.1.1:
 * nothing in its compiler raises an error of the category of `fbt` or `memoized-effect-dependencies`,
 * errors of `config` have no place in the file and the plugin drops those, and
 * `component-hook-factories` is empty and deprecated.
 */
export const NEVER_REPORT = new Set(["jsx-uses-react", "jsx-uses-vars", "fbt", "memoized-effect-dependencies", "config", "component-hook-factories"]);

/** @returns The parts in which two lists of reports differ, such as `message` and `fix`. */
export const problems = (expected, actual) => {
  if (expected.length !== actual.length) return ["count"];
  const found = new Set();
  expected.forEach((want, index) => {
    const got = actual[index];
    if (want.message !== got.message) found.add("message");
    if (want.line !== got.line || want.column !== got.column) found.add("start");
    // An original that reports only a start has no end to compare
    if (want.endLine !== undefined && (want.endLine !== got.endLine || want.endColumn !== got.endColumn)) found.add("end");
    if ((want.fixed ?? null) !== (got.fixed ?? null)) found.add("fix");
    if (JSON.stringify(want.suggestions ?? []) !== JSON.stringify(got.suggestions ?? [])) found.add("suggestions");
    // Two fixes run in one pass if they do not touch, so a shorter edit can break code together with another rule
    if (JSON.stringify(want.ranges ?? []) !== JSON.stringify(got.ranges ?? [])) found.add("range of a fix");
  });
  return [...found];
};
