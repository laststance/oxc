/**
 * Stands in for every test tool the original plugins use, and records instead of testing.
 *
 * `record-tests.mjs` points `eslint`, `@typescript-eslint/rule-tester`, `vitest` and the like
 * at this file when it bundles a test file. Each case the test file would have run is pushed
 * to `globalThis.__recorded`.
 */
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const realEslint = require("eslint");

const recorded = (globalThis.__recorded ??= []);
const problems = (globalThis.__problems ??= []);

/** Keeps the parts of a config that change what a rule sees, in JSON form. */
function describeLanguage(config = {}) {
  const language = config.languageOptions ?? {};
  // Tests written for ESLint 8 and older put these at the top level
  const parserOptions = { ...config.parserOptions, ...language.parserOptions };
  const parser = language.parser ?? config.parser;
  // Old tests name a parser by file path, new ones pass the parser object
  const parserText =
    typeof parser === "string" ? parser : (parser?.meta?.name ?? (parser ? "unknown" : undefined));
  const parserName = parserText?.match(/@babel\/eslint-parser|babel-eslint|hermes-eslint|typescript-eslint-parser|@typescript-eslint\/parser|typescript-eslint\/parser|espree/)?.[0] ?? parserText;
  return {
    parser: parserName,
    sourceType: language.sourceType ?? parserOptions.sourceType,
    ecmaVersion: language.ecmaVersion ?? parserOptions.ecmaVersion,
    jsx: parserOptions.ecmaFeatures?.jsx,
    globalReturn: parserOptions.ecmaFeatures?.globalReturn,
    globals: language.globals ?? config.globals,
    env: config.env,
    typed: Boolean(parserOptions.project || parserOptions.projectService),
    // `emitDecoratorMetadata` and the JSX pragma change scope analysis in typescript-eslint
    parserOptions: pick(parserOptions, ["emitDecoratorMetadata", "experimentalDecorators", "jsxPragma", "jsxFragmentName", "isolatedDeclarations", "lib", "project", "projectService", "tsconfigRootDir"]),
  };
}

const pick = (object, keys) =>
  Object.fromEntries(keys.filter((key) => object[key] !== undefined).map((key) => [key, object[key]]));

function mergeConfig(base = {}, extra = {}) {
  return {
    ...base,
    ...extra,
    settings: { ...base.settings, ...extra.settings },
    globals: { ...base.globals, ...extra.globals },
    env: { ...base.env, ...extra.env },
    parserOptions: { ...base.parserOptions, ...extra.parserOptions,
      ecmaFeatures: { ...base.parserOptions?.ecmaFeatures, ...extra.parserOptions?.ecmaFeatures } },
    languageOptions: { ...base.languageOptions, ...extra.languageOptions,
      globals: { ...base.languageOptions?.globals, ...extra.languageOptions?.globals },
      parserOptions: { ...base.languageOptions?.parserOptions, ...extra.languageOptions?.parserOptions } },
  };
}

/** Where every carried project pretends to live, so that a case does not change between runs. */
const PROJECT_ROOT = "/recorded-project";

/**
 * Adds the files of a project that a test built in a temp folder to its case.
 *
 * `RecordingLinter.verify` calls it while the folder is still there, the test deletes it later.
 * `lint-original.mjs` writes the files out again.
 */
function carryProject(testCase) {
  const rootDir = testCase.language.parserOptions.tsconfigRootDir;
  if (!rootDir) return testCase;
  const temporary = [fs.realpathSync(os.tmpdir()), os.tmpdir()].find((dir) => rootDir.startsWith(path.join(dir, path.sep)));
  if (!temporary) return testCase;
  // The folder right below the temp folder also holds what lies beside the application
  const workspace = path.join(temporary, path.relative(temporary, rootDir).split(path.sep)[0]);
  const rename = (text) => text?.replaceAll(workspace, PROJECT_ROOT);
  const project = {};
  const walk = (folder) => {
    for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
      const full = path.join(folder, entry.name);
      const name = path.relative(workspace, full);
      if (entry.isSymbolicLink()) project[name] = { link: rename(fs.readlinkSync(full)) };
      else if (entry.isDirectory()) walk(full);
      else project[name] = rename(fs.readFileSync(full, "utf8"));
    }
  };
  walk(workspace);
  const parserOptions = { ...testCase.language.parserOptions, tsconfigRootDir: rename(rootDir) };
  return { ...testCase, cwd: rename(testCase.cwd), filename: rename(testCase.filename), language: { ...testCase.language, parserOptions }, project };
}

let defaultConfig = {};

class RecordingRuleTester {
  constructor(config = {}) {
    this.config = config;
  }
  /** What the real tester falls back to when a test names no parser. */
  static baseConfig = {};
  static setDefaultConfig(config) {
    defaultConfig = config;
  }
  static getDefaultConfig() {
    return defaultConfig;
  }
  static resetDefaultConfig() {
    defaultConfig = {};
  }
  defineRule() {}
  run(testName, rule, tests) {
    const record = (kind) => (testCase) => {
      const test = typeof testCase === "string" ? { code: testCase } : testCase;
      if (test == null) return;
      // Code built by a helper that did not load is no string. Without a note the case is just gone.
      if (typeof test.code !== "string") {
        problems.push(`${testName}: ${kind} case without a string as code`);
        return;
      }
      const config = mergeConfig(mergeConfig(mergeConfig(this.constructor.baseConfig, defaultConfig), this.config), test);
      recorded.push({
        testName,
        ruleHint: globalThis.__ruleHint?.(rule),
        kind,
        code: test.code,
        options: test.options ?? [],
        filename: test.filename,
        settings: config.settings,
        language: describeLanguage(config),
        // Some originals mark cases that need another TypeScript or ESLint version
        skip: test.skip === true || undefined,
        ...(mockedFile !== undefined && { mockedFile }),
      });
    };
    const list = (cases) => (Array.isArray(cases) ? cases : [...(cases ?? [])]).flat(Infinity);
    list(tests?.valid).forEach(record("valid"));
    list(tests?.invalid).forEach(record("invalid"));
  }
}
for (const hook of ["afterAll", "afterEach", "beforeAll", "it", "itOnly", "itSkip", "describe", "describeSkip"]) {
  RecordingRuleTester[hook] = undefined;
}
RecordingRuleTester.only = (test) => test;

// Harnesses that call `Linter` themselves get recorded here, and still see real results
class RecordingLinter extends realEslint.Linter {
  constructor(options = {}) {
    // Old tests ask for the removed eslintrc mode, only their `cwd` still matters
    super({ ...options, configType: "flat" });
    this.recordedCwd = options.cwd;
  }
  defineRule() {}
  defineRules() {}
  verify(source, config, options) {
    const code = typeof source === "string" ? source : source?.text;
    for (const entry of [config].flat()) {
      for (const [ruleId, setting] of Object.entries(entry?.rules ?? {})) {
        const [severity, ...ruleOptions] = [setting].flat();
        if (severity === 0 || severity === "off" || typeof code !== "string") continue;
        const [prefix, ruleName] = [ruleId.slice(0, ruleId.lastIndexOf("/")), ruleId.split("/").at(-1)];
        recorded.push(carryProject({
          testName: ruleId,
          ruleHint: globalThis.__ruleHint?.(entry.plugins?.[prefix]?.rules?.[ruleName]),
          cwd: this.recordedCwd,
          kind: "linter",
          code,
          options: ruleOptions,
          filename: typeof options === "string" ? options : options?.filename,
          settings: entry.settings,
          language: describeLanguage(entry),
        }));
      }
    }
    try {
      return super.verify(source, config, options);
    } catch (error) {
      // An eslintrc-style config is recorded above but cannot run here
      problems.push(error.message.split("\n")[0]);
      return [];
    }
  }
}

/** Runs test bodies right away. A failing assertion does not matter, a crash is reported. */
const runBody = (name, body, args = []) => {
  try {
    const result = body?.(...args);
    if (typeof result?.then === "function") {
      (globalThis.__pending ??= []).push(result.catch((error) => problems.push(`${name}: ${error?.message}`)));
    }
  } catch (error) {
    problems.push(`${name}: ${error?.message}`);
  }
};
const block = Object.assign((name, ...rest) => runBody(name, rest.find((x) => typeof x === "function")), {
  only: (name, body) => runBody(name, body),
  skip: () => {},
  todo: () => {},
  skipIf: () => block,
  runIf: () => block,
  each: (rows) => (name, body) => rows.forEach((row) => runBody(name, body, [row].flat())),
  // Unlike `each`, `for` hands an array row over as one argument
  for: (rows) => (name, body) => rows.forEach((row) => runBody(name, body, [row])),
});
const hook = (body) => runBody("hook", typeof body === "function" ? body : undefined);
const anything = new Proxy(function () {}, {
  get: (_, key) => (key === "then" ? undefined : anything),
  apply: () => anything,
});
/** What `fs.readFileSync` returns in a test file that mocks `fs`. Its cases carry it. */
let mockedFile;
const mockModule = (id, factory) => {
  if (!/^(node:)?fs$/.test(id)) return;
  const content = factory?.().readFileSync?.();
  if (typeof content === "string") mockedFile = content;
};
const vi = new Proxy(function () {}, {
  get: (_, key) => (key === "mock" ? mockModule : key === "then" ? undefined : anything),
  apply: () => anything,
});
const testTools = {
  describe: block, it: block, test: block, suite: block, context: block, specify: block,
  before: hook, beforeAll: hook, beforeEach: hook, after: () => {}, afterAll: () => {}, afterEach: () => {},
  expect: anything, vi, jest: anything, mock: anything,
};
Object.assign(globalThis, testTools);

/** `@typescript-eslint/rule-tester` parses with typescript-eslint unless told otherwise. */
class RecordingTypeScriptRuleTester extends RecordingRuleTester {
  static baseConfig = { languageOptions: { parser: "@typescript-eslint/parser" } };
}

module.exports = {
  ...realEslint,
  ...testTools,
  RuleTester: RecordingRuleTester,
  Linter: RecordingLinter,
  FlatRuleTester: RecordingRuleTester,
  // typescript-eslint uses this tag to stop a formatter from touching a case
  noFormat: (raw, ...keys) => String.raw({ raw }, ...keys),
  default: undefined,
  __esModule: true,
};
module.exports.default = module.exports;
module.exports.typeScript = { ...module.exports, RuleTester: RecordingTypeScriptRuleTester };
module.exports.typeScript.default = module.exports.typeScript;
