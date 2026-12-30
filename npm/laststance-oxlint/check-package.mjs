/**
 * Installs the prepared packages the way a user would, and checks they replace `oxlint`.
 *
 * `laststance_release.yml` runs it before it publishes. It needs the binding of this machine.
 * `node check-package.mjs [out folder]`.
 */
import { execFileSync, spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const HERE = import.meta.dirname;
const out = resolve(process.argv[2] ?? join(HERE, "out"));
const { upstream } = JSON.parse(readFileSync(join(HERE, "version.json"), "utf8"));
const place = mkdtempSync(join(tmpdir(), "laststance-oxlint-"));
const pack = (folder) => {
  // npm 12 answers with an object by package name, older versions with a list
  const [{ filename }] = Object.values(JSON.parse(execFileSync("npm", ["pack", "--json", "--pack-destination", place], { cwd: folder, encoding: "utf8" })));
  return `file:${join(place, filename)}`;
};
const binding = readdirSync(out).find((folder) => folder.startsWith(`binding-${process.platform}-${process.arch}`));
if (!binding) throw new Error(`no binding for ${process.platform}-${process.arch}`);

// The other platforms are not in the registry yet, so a copy of the package leaves them out
const copy = join(place, "oxlint");
cpSync(join(out, "oxlint"), copy, { recursive: true });
const manifest = JSON.parse(readFileSync(join(copy, "package.json"), "utf8"));
manifest.optionalDependencies = { [`@laststance/oxlint-${binding}`]: pack(join(out, binding)) };
writeFileSync(join(copy, "package.json"), JSON.stringify(manifest, null, 2));

// `oxlint` resolves to our package, which is the install the README recommends
const user = join(place, "user");
mkdirSync(user);
writeFileSync(join(user, "package.json"), JSON.stringify({ private: true, type: "module", devDependencies: { oxlint: pack(copy) } }, null, 2));
execFileSync("npm", ["install", "--no-audit", "--no-fund", "--ignore-scripts"], { cwd: user, stdio: "inherit" });

const run = (...args) => {
  const result = spawnSync(join(user, "node_modules/.bin/oxlint"), args, { cwd: user, encoding: "utf8" });
  return { ...result, text: result.stdout + result.stderr };
};
const expect = (what, ok, detail) => {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
  if (!ok) {
    console.log(detail);
    process.exitCode = 1;
  }
};
const version = run("--version");
expect("--version prints the upstream version", version.stdout.trim() === `Version: ${upstream}`, version.text);
writeFileSync(join(user, "a.js"), "debugger;\n");
const upstreamRule = run("-f", "unix", "a.js");
expect("a run without a config reports the upstream message", upstreamRule.stdout.includes("`debugger` statement is not allowed"), upstreamRule.text);
writeFileSync(join(user, ".oxlintrc.json"), JSON.stringify({ options: { eslintParity: true }, rules: { "no-debugger": "error" } }));
const parityRule = run("-f", "unix", "a.js");
expect("eslintParity reports the ESLint message", parityRule.stdout.includes("Unexpected 'debugger' statement."), parityRule.text);
expect("an error gives exit code 1", parityRule.status === 1, `exit ${parityRule.status}`);
const config = spawnSync(process.execPath, ["-e", 'import("oxlint").then(({ defineConfig }) => console.log(typeof defineConfig))'], { cwd: user, encoding: "utf8" });
expect('`import { defineConfig } from "oxlint"` works', config.stdout.trim() === "function", config.stdout + config.stderr);
