/**
 * Turns every original test file into plain cases: rule, code, options, settings, language.
 *
 * `pnpm run record` calls it. It writes `out/cases/<package>.jsonl` and a report of files that
 * gave no case, so a silent gap cannot look like a pass.
 */
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { globSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { availableParallelism } from "node:os";
import { basename, dirname, join, relative } from "node:path";
import { transformSync } from "@babel/core";
import { build } from "esbuild";
import { FILES_ROOT, filesFolderOf, withoutRealPaths } from "./case-files.mjs";
import { loadRules } from "./original-rules.mjs";

const ROOT = import.meta.dirname;
const ORIGINALS = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));
const only = process.argv.slice(2);
const BUNDLES = join(ROOT, "out/bundles");
/** Babel looks for a plain name from the current folder, and test files with Flow then give no cases. */
const FLOW_PRESET = createRequire(import.meta.url).resolve("@babel/preset-flow");
mkdirSync(join(ROOT, "out/cases"), { recursive: true });

/**
 * Bundles a test file to CommonJS, so one hook can swap every package it loads.
 *
 * @param placeOf - Gives the path that a source file sees as its own.
 */
async function bundleTest(file, outfile, workspacePackages, placeOf) {
  await build({
    entryPoints: [file],
    outfile,
    bundle: true,
    platform: "node",
    format: "cjs",
    target: "node24",
    logLevel: "silent",
    jsx: "preserve",
    loader: { ".js": "jsx", ".node": "empty" },
    tsconfigRaw: { compilerOptions: { experimentalDecorators: true } },
    plugins: [
      {
        name: "originals",
        setup(b) {
          // Each original's own RuleTester gives way to the recorder
          b.onResolve({ filter: /rule-tester\/rule-tester$/ }, () => ({ path: join(ROOT, "recorder-class.cjs"), external: true }));
          b.onResolve({ filter: /^@\// }, (args) => {
            const src = args.importer.slice(0, args.importer.lastIndexOf("/src/") + 5);
            return b.resolve(`./${args.path.slice(2)}`, { resolveDir: src, kind: args.kind, importer: args.importer });
          });
          b.onResolve({ filter: /^[^./]/ }, (args) => {
            if (args.kind === "entry-point") return;
            const name = args.path.split("/").slice(0, args.path.startsWith("@") ? 2 : 1).join("/");
            // A package that lives in the same monorepo is bundled from source
            const dir = workspacePackages.get(name);
            if (dir && !/rule-tester/.test(name)) {
              const rest = args.path.slice(name.length + 1);
              const found = globSync([`src/${rest || "index"}.{ts,tsx,js}`, `src/${rest}/index.ts`, `${rest || "index"}.{js,mjs,ts}`], { cwd: dir })[0];
              if (found) return { path: join(dir, found) };
            }
            return { path: args.path, external: true };
          });
          b.onResolve({ filter: /^\./ }, async (args) => {
            if (args.pluginData === "checked") return;
            const result = await b.resolve(args.path, { resolveDir: args.resolveDir, kind: args.kind, importer: args.importer, pluginData: "checked" });
            return result.errors.length > 0 ? { path: `missing:${args.path}`, external: true } : result;
          });
          b.onLoad({ filter: /originals\/.*\.[cm]?[jt]sx?$/ }, (args) => {
            let contents = readFileSync(args.path, "utf8");
            // Fixture paths are built from the test file's own location
            const own = JSON.stringify(placeOf(args.path));
            const dir = JSON.stringify(dirname(placeOf(args.path)));
            contents = contents.replaceAll("import.meta.url", `("file://" + ${own})`).replaceAll("import.meta.dirname", dir).replaceAll("import.meta.filename", own);
            const declares = (name) => new RegExp(`(const|let|var)\\s+${name}\\b`).test(contents);
            const tail = [["__dirname", dir], ["__filename", own]].filter(([name]) => contents.includes(name) && !declares(name)).map(([name, value]) => `var ${name} = ${value};`).join("");
            // esbuild cannot read Flow types, so Babel removes them first
            if (/\.js$/.test(args.path) && /@flow|import type |import \{ type /.test(contents)) {
              contents = transformSync(contents, { filename: args.path, babelrc: false, configFile: false, presets: [FLOW_PRESET], parserOpts: { plugins: ["jsx", ["flow", { all: true }]] } }).code;
            }
            const extension = args.path.match(/\.[cm]?([jt]sx?)$/)[1];
            return { contents: tail + contents, loader: extension === "js" ? "jsx" : extension, resolveDir: dirname(args.path) };
          });
        },
      },
    ],
  });
}

const run = (args) =>
  new Promise((done) => execFile(process.execPath, args, { timeout: 180_000, maxBuffer: 1 << 28 }, (error, _out, stderr) => done(error ? String(stderr || error.message) : null)));

/**
 * Takes the paths of this machine out of what a test file recorded.
 *
 * Only packages with `files` need it. Their tests put absolute paths in code, options and settings.
 */
function withoutLocalPaths(text, folder) {
  const parsers = new RegExp(`${realpathSync(join(ROOT, "node_modules"))}/((?:@[^/"]+/)?[^/"]+)/[^"*\\s]*`, "g");
  return withoutRealPaths(text, folder).replace(parsers, "$1").replaceAll("/__stub__/babel-eslint", "@babel/eslint-parser");
}

/** Test files whose name and test names do not hold the rule name. */
const RULE_BY_FILE = {
  "ESLintRuleExhaustiveDeps-test.js": "exhaustive-deps",
  "ESLintRulesOfHooks-test.js": "rules-of-hooks",
  "ReactCompilerRuleFlow-test.ts": "immutability",
  "ReactCompilerRuleTypescript-test.ts": "immutability",
  "no-html-link-for-pages.test.ts": "no-html-link-for-pages",
  // Its tests run under the name `html-has-lang`
  "iframe-has-title-test.js": "iframe-has-title",
  // Two folders of `@eslint-react/eslint-plugin` test an `exhaustive-deps`. This one ships as `unstable-exhaustive-deps`
  "plugins/eslint-plugin/src/rules/exhaustive-deps/exhaustive-deps.spec.ts": "unstable-exhaustive-deps",
};

/** Finds which rule a case tests. Test names do not always match rule names. */
function findRule(rules, testCase, file) {
  const names = Object.keys(rules);
  const { ruleHint, testName = "" } = testCase;
  const known = (name) => (name && names.includes(name) ? name : undefined);
  const base = basename(file).replace(/\.(test|spec)?\.?[cm]?[jt]sx?$/, "").replace(/\.(test|spec)$/, "");
  const kebab = (text) => text?.replace(/([a-z0-9])([A-Z])/g, "$1-$2").toLowerCase();
  const sameMessages = names.filter((name) => ruleHint?.messages && JSON.stringify(rules[name]?.meta?.messages) === ruleHint.messages);
  return (
    RULE_BY_FILE[file] ?? RULE_BY_FILE[basename(file)] ?? known(testName) ?? known(testName.split("/").at(-1)) ??
    known(ruleHint?.url?.split(/[/#]/).at(-1)?.replace(/\.mdx?$/, "")) ??
    (sameMessages.length === 1 ? sameMessages[0] : undefined) ??
    known(base) ?? known(ruleHint?.name) ?? known(kebab(testName)) ?? known(kebab(base)) ??
    known(basename(dirname(file))) ??
    names.filter((name) => testName.startsWith(name) || base.startsWith(name)).sort((a, b) => b.length - a.length)[0]
  );
}

/** Rules of `eslint-plugin-react-hooks` that do not run the React Compiler. */
const WITHOUT_COMPILER = new Set(["exhaustive-deps", "rules-of-hooks"]);

/** Compiler options that do not belong to `environment`. */
const COMPILER_KEYS = new Set(["compilationMode", "panicThreshold", "target", "gating", "dynamicGating", "eslintSuppressionRules", "customOptOutDirectives", "outputMode", "sources"]);

/**
 * Turns the `// @key:value` line of a compiler fixture into the option object that the ESLint rules
 * take. The fixtures assume that every function is compiled, which is not the plugin's default.
 */
function compilerOptions(code) {
  const options = { compilationMode: "all", environment: {} };
  for (const [, key, raw] of code.split("\n", 1)[0].matchAll(/@([a-zA-Z]+)(?::("[^"]*"|\{.*?\}|\[.*?\]|[^\s]+))?/g)) {
    let value = true;
    try {
      value = raw === undefined ? true : JSON.parse(raw);
    } catch {
      value = raw;
    }
    if (key === "flow" || key === "skip") continue;
    // A bare flag stands for the compiler's test default, which is an empty list here
    if (key === "validateNoCapitalizedCalls" && value === true) value = [];
    if (COMPILER_KEYS.has(key)) options[key] = value;
    else options.environment[key] = value;
  }
  return [options];
}

/**
 * Makes cases from plain programs, for rules that have no ESLint tests.
 *
 * The React Compiler rules are tested through the compiler's own fixtures. Every compiler rule
 * runs on every fixture that holds an error, and on one in ten of the others.
 */
function readPrograms({ programs }, clone, rules) {
  if (!programs) return [];
  const names = Object.keys(rules).filter((rule) => !WITHOUT_COMPILER.has(rule));
  return globSync(programs, { cwd: clone }).sort().flatMap((file, index) => {
    if (!basename(file).startsWith("error.") && index % 10 !== 0) return [];
    const code = readFileSync(join(clone, file), "utf8");
    const typescript = /\.tsx?$/.test(file);
    return names.map((rule) => {
      const identity = {
        rule, code, options: rules[rule].meta.schema?.length > 0 ? compilerOptions(code) : [], filename: basename(file), settings: {},
        language: { ...(typescript && { parser: "@typescript-eslint/parser" }), jsx: !file.endsWith(".ts"), sourceType: "module", globals: {}, env: {}, typed: false, parserOptions: {} },
      };
      const id = createHash("sha256").update(JSON.stringify(identity)).digest("hex").slice(0, 16);
      return { id, ...identity, kind: "linter", from: file };
    });
  });
}

const report = {};
for (const [name, original] of Object.entries(ORIGINALS)) {
  if (only.length > 0 && !only.includes(name)) continue;
  // A worktree links `originals`, and the bundler sees the real paths
  const clone = realpathSync(join(ROOT, "originals", name.replace("/", "__")));
  const files = [...new Set(original.tests.flatMap((pattern) => globSync(pattern, { cwd: clone })))].sort();
  const workspacePackages = new Map();
  for (const file of globSync(["*/package.json", "*/*/package.json", ".pkgs/*/package.json", "code/*/*/package.json"], { cwd: clone, exclude: (path) => /node_modules/.test(path) })) {
    try {
      workspacePackages.set(JSON.parse(readFileSync(join(clone, file), "utf8")).name, join(clone, dirname(file)));
    } catch {
      // Fixture folders hold broken package.json files on purpose
    }
  }
  const { rules } = await loadRules(name);
  const folder = filesFolderOf(name);
  // Tests that read files run where the cases will run, so both see the same ones
  const tests = folder && join(clone, original.files.split("/")[0], "/");
  const placeOf = (path) => (folder && path.startsWith(tests) ? path.replace(clone, folder) : path);
  const cases = new Map();
  const quiet = [];
  const lostCases = {};
  const unmatched = {};
  let recorded = 0;
  const queue = files.map((file, index) => ({ file, index }));
  const bundleDir = join(BUNDLES, name.replace("/", "__"));
  rmSync(bundleDir, { recursive: true, force: true });
  mkdirSync(bundleDir, { recursive: true });
  await Promise.all(
    Array.from({ length: Math.max(2, availableParallelism() - 6) }, async () => {
      for (let job = queue.shift(); job; job = queue.shift()) {
        const bundle = join(bundleDir, `${job.index}.cjs`);
        const outFile = join(bundleDir, `${job.index}.json`);
        let problem;
        try {
          await bundleTest(join(clone, job.file), bundle, workspacePackages, placeOf);
          problem = await run([join(ROOT, "run-bundle.cjs"), bundle, folder ?? clone, outFile, ...(folder ? ["files"] : [])]);
        } catch (error) {
          problem = error.message;
        }
        const result = problem ? { cases: [], crash: problem.split("\n").slice(0, 3).join(" ") } : JSON.parse(folder ? withoutLocalPaths(readFileSync(outFile, "utf8"), folder) : readFileSync(outFile, "utf8"));
        const lost = result.problems?.filter((problem) => problem.endsWith("without a string as code")).length ?? 0;
        if (lost > 0) lostCases[job.file] = { lost, missing: result.missing };
        if (result.crash || result.cases.length === 0) quiet.push({ file: job.file, cases: result.cases.length, crash: result.crash, problems: result.problems?.slice(0, 2) });
        for (const { ruleHint, testName, ...testCase } of result.cases) {
          recorded++;
          const named = basename(job.file).split(".")[0];
          // Some of these tests run one rule under the name of another, but the file name is right
          const rule = folder && rules[named] ? named : findRule(rules, { ruleHint, testName }, job.file);
          if (!rule) {
            unmatched[testName] = (unmatched[testName] ?? 0) + 1;
            continue;
          }
          // A path outside of the folder would become a row of `../` that fits one machine
          const filename = folder && testCase.filename?.startsWith("/") ? relative(FILES_ROOT, testCase.filename).startsWith("..") ? testCase.filename : relative(FILES_ROOT, testCase.filename) : testCase.filename;
          // Only `no-cycle` also resolves what an imported file imports
          if (testCase.resolved && rule !== "no-cycle") testCase.resolved = Object.fromEntries(Object.entries(testCase.resolved).slice(0, 1));
          const entry = { rule, ...testCase, filename: folder ? filename : testCase.filename && relative(clone, join(clone, "").startsWith("/") && testCase.filename.startsWith("/") ? testCase.filename : join(clone, testCase.filename)) };
          const { kind, ...identity } = entry;
          const id = createHash("sha256").update(JSON.stringify(identity)).digest("hex").slice(0, 16);
          // The same case often runs under several parsers, so identity includes the language
          if (!cases.has(id)) cases.set(id, { id, ...entry, from: job.file });
        }
      }
    }),
  );
  for (const testCase of readPrograms(original, clone, rules)) {
    if (!cases.has(testCase.id)) cases.set(testCase.id, testCase);
  }
  // Git keeps no empty folder, and a case needs the ones that its test made
  if (folder) {
    for (const entry of readdirSync(folder, { recursive: true, withFileTypes: true })) {
      const path = join(entry.parentPath, entry.name);
      if (entry.isDirectory() && readdirSync(path).length === 0) writeFileSync(join(path, ".gitkeep"), "");
    }
  }
  const sorted = [...cases.values()].sort((a, b) => a.rule.localeCompare(b.rule) || a.id.localeCompare(b.id));
  writeFileSync(join(ROOT, "out/cases", `${name.replace("/", "__")}.jsonl`), sorted.map((entry) => `${JSON.stringify(entry)}\n`).join(""));
  // Some names share one `create`. Every alias has to pass the same cases.
  const aliases = {};
  for (const [rule, { create }] of Object.entries(rules)) {
    const first = Object.keys(rules).find((other) => create && rules[other].create === create && sorted.some((entry) => entry.rule === other));
    if (first && first !== rule) aliases[rule] = first;
  }
  const covered = new Set(sorted.map((entry) => entry.rule));
  report[name] = { files: files.length, recorded, unique: sorted.length, rules: Object.keys(rules).length, rulesWithCases: covered.size, rulesWithoutCases: Object.keys(rules).filter((rule) => !covered.has(rule) && !aliases[rule]), aliases, unmatched, lostCases, quiet };
  console.log(`${name.padEnd(50)} files ${String(files.length).padStart(4)}  recorded ${String(recorded).padStart(6)}  unique ${String(sorted.length).padStart(6)}  rules ${covered.size}+${Object.keys(aliases).length} alias/${Object.keys(rules).length}  quiet files ${quiet.length}  lost cases ${Object.values(lostCases).reduce((total, { lost }) => total + lost, 0)}`);
}
writeFileSync(join(ROOT, "out/record-report.json"), JSON.stringify(report, null, 2));
