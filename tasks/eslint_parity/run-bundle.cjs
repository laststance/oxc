/**
 * Runs one bundled test file with the recorder in place of the test tools.
 *
 * `record-tests.mjs` starts it once per test file: `node run-bundle.cjs <bundle> <cwd> <out>`.
 */
const Module = require("node:module");
const { writeFileSync } = require("node:fs");

const [bundle, cwd, outFile] = process.argv.slice(2);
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
const resolve = Module._resolveFilename;
Module._resolveFilename = function (request, ...rest) {
  try {
    return resolve.call(this, request, ...rest);
  } catch (error) {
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
  if (request.startsWith(STUB)) return stub;
  try {
    const filename = Module._resolveFilename(request, parent, isMain);
    if (filename.startsWith(STUB)) return stub;
  } catch {
    return stub;
  }
  return load.call(this, request, parent, isMain);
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
  writeFileSync(outFile, JSON.stringify({ crash, missing: [...missing], problems: globalThis.__problems, cases: globalThis.__recorded }));
  process.exit(0);
})();
