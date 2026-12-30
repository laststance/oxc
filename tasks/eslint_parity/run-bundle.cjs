/**
 * Runs one bundled test file with the recorder in place of the test tools.
 *
 * `record-tests.mjs` starts it once per test file: `node run-bundle.cjs <bundle> <cwd> <out>`. A
 * last argument `files` marks a package whose tests read files.
 */
const Module = require("node:module");
const fs = require("node:fs");
const path = require("node:path");
const { writeFileSync } = fs;

const [bundle, cwd, outFile, hasFiles] = process.argv.slice(2);
globalThis.__hasFiles = hasFiles === "files";
const TESTERS = /^(eslint|eslint-v\d+|vitest|mocha|chai|node:test|@jest\/globals|@typescript-eslint\/rule-tester|eslint-vitest-rule-tester)$/;
const STUB = "/__stub__/";
const recorder = require("./recorder.cjs");
globalThis.__ruleHint = (rule) => ({
  name: rule?.name,
  url: typeof rule?.meta?.docs?.url === "string" ? rule.meta.docs.url : undefined,
  messages: rule?.meta?.messages ? JSON.stringify(rule.meta.messages) : undefined,
});

// Rule source is not needed to record a case, so a missing package becomes an empty stand-in
const stub = new Proxy(function () {}, {
  get: (_, key) => (key === "then" || key === "__esModule" ? undefined : key === Symbol.toPrimitive ? () => "stub" : key === Symbol.iterator ? function* () {} : stub),
  apply: () => stub,
  construct: () => stub,
});
const missing = new Set();
/** Whether a package asks for a module itself, and not a test through the `require` of its plugin. */
const isRealPackage = (parent) => globalThis.__hasFiles && /\/node_modules\/(?!eslint-plugin-import-x\/)/.test(parent?.filename ?? "");
const resolve = Module._resolveFilename;
Module._resolveFilename = function (request, ...rest) {
  try {
    return resolve.call(this, request, ...rest);
  } catch (error) {
    // A real package has its own plan for a module that is not there
    if (isRealPackage(rest[0])) throw error;
    if (error.code !== "MODULE_NOT_FOUND" && error.code !== "ERR_PACKAGE_PATH_NOT_EXPORTED") throw error;
    missing.add(request);
    return STUB + request;
  }
};
const load = Module._load;
Module._load = function (request, parent, isMain) {
  const fromTest = parent?.filename === bundle;
  if (fromTest && request === "@typescript-eslint/rule-tester") return recorder.typeScript;
  if (fromTest && TESTERS.test(request)) return recorder;
  // Helpers read the version of parsers that are no longer installable
  if (request === "babel-eslint/package.json") return { name: "babel-eslint", version: "10.1.0" };
  // Some tests pass the loaded parser, not its name. Without this the case loses which one it was
  if (/(^|\/)babel-eslint$/.test(request)) return { meta: { name: "babel-eslint" } };
  if (request.startsWith(STUB)) return stub;
  try {
    const filename = Module._resolveFilename(request, parent, isMain);
    if (filename.startsWith(STUB)) return stub;
  } catch (error) {
    if (isRealPackage(parent)) throw error;
    return stub;
  }
  const module = load.call(this, request, parent, isMain);
  // The bundle takes all of an ES module for its default export, as Node does for CommonJS
  return fromTest && request.includes("/config/") && module.__esModule ? module.default : module;
};

/**
 * Gives a test that builds files in a new temp folder a folder with a fixed name instead.
 *
 * Its cases need those files later, on every machine, so they become part of `eslint_parity_files/`.
 */
if (globalThis.__hasFiles) {
  const { symlinkSync } = fs;
  fs.mkdtempSync = (prefix) => {
    const folder = path.join(cwd, "tmp", path.basename(prefix).replace(/-$/, ""));
    fs.rmSync(folder, { recursive: true, force: true });
    fs.mkdirSync(folder, { recursive: true });
    return folder;
  };
  fs.symlinkSync = (target, link, ...rest) => symlinkSync(path.isAbsolute(target) ? path.relative(path.dirname(link), target) : target, link, ...rest);
}

/** Writes option values that JSON lacks as the text that the same option also takes. */
const inJson = (_key, value) => {
  if (!globalThis.__hasFiles) return value;
  if (value === Infinity) return "∞";
  if (value instanceof RegExp) return value.ignoreCase ? `(?i:${value.source})` : value.source;
  return value;
};

process.chdir(cwd);
let crash;
(async () => {
  try {
    require(bundle);
    await Promise.all(globalThis.__pending ?? []);
  } catch (error) {
    crash = `${error?.message}`.split("\n")[0];
  }
  writeFileSync(outFile, JSON.stringify({ crash, missing: [...missing], problems: globalThis.__problems, cases: globalThis.__recorded }, inJson));
  process.exit(0);
})();
