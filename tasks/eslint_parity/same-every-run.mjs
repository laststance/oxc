/**
 * Checks that `oxlint` reports the same on every run, whatever thread lints which file first.
 *
 * Usage: node same-every-run.mjs [--oxlint <binary>] [--runs 20] [--threads <n>] [--cases 60] [--keep]
 * Run `cargo build -p oxlint` first. `--cases 5000` takes every recorded case that makes one more rule
 * report. `--keep` leaves the project in the temp folder.
 *
 * Oxlint lints files in several threads, and some rules keep what they found out for the next file:
 * exports of other files, the installed React version, TypeScript types. An answer that is only right
 * for the file that asked first makes the reports change from run to run.
 *
 * It writes a project of about 500 files and turns every ported rule on:
 * - Packages that import the same shared files, while each has other packages installed.
 * - Files that ask for the same types in another order, and types that need each other. A checker keeps
 *   the types that it worked out, so it has to get the same files in the same order on every run.
 * - Recorded cases, picked so that as many rules as possible report something.
 *
 * It lints the project once with one thread and many times with 2 or more threads. The sorted reports
 * have to be the same. It exits with 1 if they are not, and names the rules.
 */
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { availableParallelism, tmpdir } from "node:os";
import { dirname, extname, join } from "node:path";
import { parseArgs } from "node:util";
import { PLUGIN_NAMES, runnerEnvironment } from "./runner-case.mjs";

const ROOT = import.meta.dirname;
const CASES = join(ROOT, "../../crates/oxc_linter/src/eslint_parity/cases");
const RULES = join(ROOT, "../../crates/oxc_linter/src/eslint_parity/rules");
/** Outside of the repository, because Oxlint leaves out what `.gitignore` names. */
const PROJECT = join(realpathSync(tmpdir()), `same-every-run-${process.pid}`);
const { values: flags } = parseArgs({
  options: {
    oxlint: { type: "string", default: join(ROOT, "../../target/debug/oxlint") },
    runs: { type: "string", default: "20" },
    threads: { type: "string", default: String(Math.max(16, availableParallelism())) },
    cases: { type: "string", default: "60" },
    keep: { type: "boolean", default: false },
  },
});

/** Options for rules that keep something for other files only with them. */
const OPTIONS = {
  "import/no-cycle": [{ commonjs: true }],
  "import/no-unused-modules": [{ unusedExports: true, missingExports: true }],
  "import-x/no-unused-modules": [{ unusedExports: true, missingExports: true }],
  "import/no-restricted-paths": [{ zones: [{ target: "packages/one", from: "shared" }] }],
  "import-x/no-restricted-paths": [{ zones: [{ target: "packages/one", from: "shared" }] }],
  "import/no-extraneous-dependencies": [{ devDependencies: ["packages/one/**"] }],
  "import-x/no-extraneous-dependencies": [{ devDependencies: ["packages/one/**"] }],
};

/**
 * Files that several packages read, although each package has to get an answer of its own.
 *
 * `main` calls it. Each group has several files that could be linted first.
 *
 * @returns Texts by path.
 */
function sharedFiles() {
  const files = {
    "package.json": JSON.stringify({ name: "root", private: true }),
    "tsconfig.json": JSON.stringify({ compilerOptions: { strict: true, allowJs: true, jsx: "react-jsx", module: "esnext", moduleResolution: "bundler", target: "esnext", noEmit: true, types: [] }, include: ["**/*"] }),
    // `dep` is only installed in some packages, and exports other names in each
    "shared/index.js": "export { value } from 'dep';\nexport * from './more';\n",
    "shared/more.js": "export const more = 1;\nexport default more;\n/** @deprecated use more */\nexport function old() {}\n",
    "shared/types.ts": "export type Shape = { kind: 'a'; a: number } | { kind: 'b'; b: string };\nexport type Key = Shape['kind'];\nexport interface Later { run(): Promise<Shape> }\n",
    // A file that only calls `require` closes this cycle
    "cycles/common.js": "const { a } = require('./module');\n",
    "cycles/module.js": "import './common';\nexport const a = 1;\n",
    // The JavaScript parser cannot read `typed-b.ts`, so the cycle is only there for a TypeScript file
    "cycles/typed-a.ts": "import { b } from './typed-b';\nexport const a = b;\n",
    "cycles/typed-b.ts": "import { a } from './typed-a';\nexport const b: number = a;\n",
  };
  for (const name of ["entry-a", "entry-b", "entry-c"]) {
    files[`cycles/${name}.js`] = "import { a } from './module';\nimport { a as typed } from './typed-a';\na(typed);\n";
  }
  for (const [index, name] of ["one", "two", "three", "four", "five", "six"].entries()) {
    const folder = `packages/${name}`;
    const hasDep = index % 2 === 0;
    files[`${folder}/package.json`] = JSON.stringify({ name, ...(index % 3 === 0 && { type: "module" }), ...(hasDep && { dependencies: { dep: "1" } }), devDependencies: { react: "*" } });
    files[`${folder}/node_modules/react/package.json`] = JSON.stringify({ name: "react", version: ["15.6.2", "16.3.0", "16.14.0", "17.0.2", "18.2.0", "19.3.0"][index], main: "index.js" });
    files[`${folder}/node_modules/react/index.js`] = "exports.useState = () => [];\n";
    if (hasDep) {
      files[`${folder}/node_modules/dep/package.json`] = JSON.stringify({ name: "dep", main: "index.js" });
      files[`${folder}/node_modules/dep/index.js`] = index === 0 ? "export const value = 1;\n" : "export const other = 1;\n";
    }
    const code = "import React from 'react';\nimport { value, more } from '../../shared/index.js';\nimport * as all from '../../shared';\nimport { old } from '../../shared/more';\nimport 'dep';\n";
    files[`${folder}/index.js`] = `${code}export const used = value + more + all.value + all.missing + old();\n`;
    files[`${folder}/view.jsx`] = `${code}export class View extends React.Component {\n  componentWillMount() { this.setState({ value }); }\n  render() { return <><div class="a" onpointerdown={old} inert>{more}</div></>; }\n}\n`;
    files[`${folder}/typed.ts`] = `import type { Key, Later, Shape } from '../../shared/types';\nimport { value } from '../../shared/index.js';\nexport async function run(later: Later, key: Key | undefined, shape: Shape) {\n  later.run();\n  if (key === 'a' || key === 'c') return value;\n  switch (shape.kind) { case 'a': return shape.a; }\n  return \`\${shape} \${key}\`;\n}\n`;
    files[`${folder}/unused.js`] = `import { used } from './index';\nexport const nobody = '${name}';\nused();\n`;
  }
  // Only one of these two has the resolver that the config names for them
  files["resolver/with/node_modules/eslint-import-resolver-custom/index.js"] = "";
  files["resolver/with/index.js"] = "import './index.js';\n";
  files["resolver/without/index.js"] = "import './index.js';\n";
  return files;
}

/**
 * Files whose types depend on each other, for the rules that read types.
 *
 * `main` calls it. Each file starts with another question, so the answers change if a file moves to another
 * checker. There are enough files for several checkers.
 *
 * @returns Texts by path.
 */
function typedFiles() {
  const files = {
    "typed/shared/union.ts": "export type Name = 'c' | 'a' | 'b';\nexport type Maybe<T> = T | null | undefined;\nexport enum Level { Low, Middle = 5, High }\nexport declare const level: Level;\nexport declare const name: Maybe<Name>;\nexport declare const wide: string | number | Promise<Name>;\n",
    // Nobody can say the type of one of these classes without the other
    "typed/shared/node.ts": "import type { Tree } from './tree';\nexport class Node<T> {\n  constructor(readonly value: T, readonly tree: Tree<T>) {}\n  next() { return this.tree.first(); }\n  async load() { return (await this.tree.all()).map((node) => node.value); }\n}\n",
    "typed/shared/tree.ts": "import { Node } from './node';\nexport class Tree<T> {\n  nodes: Node<T>[] = [];\n  first() { return this.nodes[0]; }\n  async all() { return this.nodes; }\n  add(value: T) { this.nodes.push(new Node(value, this)); return this; }\n}\n",
    // The return types are not written, and each function calls the other
    "typed/shared/even.ts": "import { odd } from './odd';\nexport function even(count: number) { return count === 0 ? 'yes' as const : odd(count - 1); }\n",
    "typed/shared/odd.ts": "import { even } from './even';\nexport function odd(count: number) { return count === 0 ? 'no' as const : even(count - 1); }\n",
    "typed/shared/config.ts": "import { read } from './read';\nexport const config = { size: 1, read: () => read().size };\n",
    "typed/shared/read.ts": "import { config } from './config';\nexport const read = () => config;\nexport const size = read().size;\n",
  };
  const parts = [
    "import { even } from '../shared/even';\nexport const isEven = even(2);\nif (isEven) even(3);\nexport const textOfEven = `${isEven}` + even(1);\n",
    "import { odd } from '../shared/odd';\nexport const isOdd = odd(3);\nif (isOdd) odd(1);\nexport const textOfOdd = isOdd || 'none';\n",
    "import { Node } from '../shared/node';\nexport async function ofNode(node: Node<string>) { node.load(); return node.next() ?? node; }\n",
    "import { Tree } from '../shared/tree';\nexport async function ofTree(tree: Tree<number>) { tree.all(); return `${tree.first()}` + tree.add(1); }\n",
    "import { config } from '../shared/config';\nexport const fromConfig = config.read();\nexport const both = fromConfig || config.size;\n",
    "import { read, size } from '../shared/read';\nexport const fromRead = read().read();\nexport const same = fromRead! + size;\n",
    "import { Level, level, name, wide } from '../shared/union';\nif (level === 5) await wide;\nif (name) `${wide}`;\nswitch (name) { case 'a': break; }\nexport const isLow = level == Level.Low;\n",
  ];
  for (let index = 0; index < 42; index++) {
    const start = index % parts.length;
    files[`typed/folder-${index % 6}/file-${index}.ts`] = [...parts.slice(start), ...parts.slice(0, start)].join("");
  }
  // `leaf` gives back `{ value: any }` if a checker first asks for `root`, and `any` if it first asks for `leaf`
  const circles = 40;
  for (let circle = 0; circle < circles; circle++) {
    files[`typed/circles/root-${circle}.ts`] = `import { item } from './item-${circle}';\nimport { leaf } from './leaf-${circle}';\nexport function root(count: number) { return count > 1 ? item(count) : leaf(count); }\n`;
    files[`typed/circles/item-${circle}.ts`] = `import { root } from './root-${circle}';\nexport function item(count: number) { return root(count - 1); }\n`;
    files[`typed/circles/leaf-${circle}.ts`] = `import { item } from './item-${circle}';\nexport function leaf(count: number) { return { value: item(count) }; }\n`;
  }
  for (let index = 0; index < 300; index++) {
    // Some files take much longer than others, so a thread that is done early could take files from another one
    const asked = Array.from({ length: index % 10 === 0 ? 30 : 4 }, (_, step) => (index * 7 + step * 11) % circles);
    const lines = asked.map((circle, step) => {
      const names = index % 4 < 2 ? ["root", "leaf"] : ["leaf", "root"];
      return names.map((name) => `import { ${name} as ${name}${step} } from '../circles/${name}-${circle}';\nexport const ${name}Of${step} = ${name}${step}(2);\n`).join("");
    });
    files[`typed/askers/file-${index}.ts`] = lines.join("");
  }
  return files;
}

/** Reads the ported rules with their recorded cases, by the name that a config uses. */
function readRules() {
  const rules = new Map();
  for (const plugin of readdirSync(RULES).filter((name) => existsSync(join(CASES, name)) && !name.endsWith(".rs"))) {
    for (const file of readdirSync(join(CASES, plugin)).filter((name) => name.endsWith(".jsonl"))) {
      const cases = readFileSync(join(CASES, plugin, file), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line));
      if (cases.length === 0) continue;
      const { rule } = cases[0];
      rules.set(plugin === "eslint" ? rule : `${PLUGIN_NAMES[plugin] ?? plugin}/${rule}`, cases);
    }
  }
  return rules;
}

function write(files) {
  for (const [path, text] of Object.entries(files)) {
    mkdirSync(dirname(join(PROJECT, path)), { recursive: true });
    writeFileSync(join(PROJECT, path), text);
  }
}

/**
 * Lints the project.
 *
 * @returns One text per report, sorted, and the rules that reported by file.
 */
function lint(threads) {
  const run = spawnSync(flags.oxlint, ["--format=json", `--threads=${threads}`, "."], { cwd: PROJECT, encoding: "utf8", maxBuffer: 1 << 30, env: runnerEnvironment() });
  let diagnostics;
  try {
    ({ diagnostics } = JSON.parse(run.stdout));
  } catch {
    throw new Error(`oxlint gave no JSON, status ${run.status} ${run.signal ?? ""}\n${run.stdout.slice(0, 2000)}\n${run.stderr.slice(0, 2000)}`);
  }
  const rulesByFile = new Map();
  for (const { filename, code } of diagnostics) {
    if (!rulesByFile.has(filename)) rulesByFile.set(filename, new Set());
    rulesByFile.get(filename).add(code);
  }
  return { reports: diagnostics.map((report) => JSON.stringify(report)).sort(), rulesByFile };
}

/** Keeps the files that make the most rules report, and deletes the other recorded cases. */
function pickCases(paths) {
  const { rulesByFile } = lint(1);
  const left = new Set(paths);
  const seen = new Set();
  for (let count = 0; count < Number(flags.cases); count++) {
    let best;
    for (const path of left) {
      const added = [...(rulesByFile.get(path) ?? [])].filter((rule) => !seen.has(rule)).length;
      if (added > (best?.added ?? 0)) best = { path, added };
    }
    if (!best) break;
    left.delete(best.path);
    rulesByFile.get(best.path).forEach((rule) => seen.add(rule));
  }
  for (const path of left) rmSync(join(PROJECT, path));
}

/** Texts that one sorted list has and the other lacks. */
function without(list, other) {
  const rest = new Map();
  for (const text of other) rest.set(text, (rest.get(text) ?? 0) + 1);
  return list.filter((text) => {
    const count = rest.get(text) ?? 0;
    rest.set(text, count - 1);
    return count <= 0;
  });
}

rmSync(PROJECT, { recursive: true, force: true });
const rules = readRules();
const isPlugin = (name) => name !== "eslint";
const plugins = [...new Set([...rules.values()].map(([{ plugin }]) => plugin))].filter(isPlugin);
const settings = { "import/extensions": [".js", ".jsx", ".ts", ".tsx"], "import/resolver": { node: { extensions: [".js", ".jsx", ".ts", ".tsx"] } } };
const config = {
  plugins,
  categories: { correctness: "off" },
  rules: Object.fromEntries([...rules.keys()].map((name) => [name, ["error", ...(OPTIONS[name] ?? [])]])),
};
write({
  ...sharedFiles(),
  ...typedFiles(),
  ".oxlintrc.json": JSON.stringify({ ...config, settings, options: { eslintParity: true, typeAware: true } }),
  // Overrides cannot have settings, a config in the folder can
  "resolver/.oxlintrc.json": JSON.stringify({ ...config, options: { eslintParity: true }, settings: { "import/resolver": "custom", "import-x/resolver": "custom" } }),
});
const candidates = {};
for (const [name, cases] of rules) {
  const picked = cases.find(({ expected, options, code }) => expected?.length > 0 && options.length === 0 && code.length < 4000);
  if (picked) candidates[`packages/${["one", "two", "three", "four", "five", "six"][Object.keys(candidates).length % 6]}/cases/${name.replaceAll(/[@/]/g, "-")}${extname(picked.path)}`] = picked.code;
}
write(candidates);
pickCases(Object.keys(candidates));

const first = lint(1);
const files = readdirSync(PROJECT, { recursive: true }).filter((path) => !path.includes("node_modules") && /\.[cm]?[jt]sx?$/.test(path));
const reporting = new Set([...first.rulesByFile.values()].flatMap((codes) => [...codes]));
console.log(`${files.length} files, ${rules.size} rules, ${reporting.size} of them report, ${first.reports.length} reports with one thread`);

const changed = new Map();
const threadCounts = [Number(flags.threads), 2, 3, 7];
for (let run = 0; run < Number(flags.runs); run++) {
  const { reports } = lint(threadCounts[run % threadCounts.length]);
  for (const [kind, texts] of [["only with one thread", without(first.reports, reports)], ["only with more threads", without(reports, first.reports)]]) {
    for (const text of texts) changed.set(`${kind}: ${text}`, (changed.get(`${kind}: ${text}`) ?? 0) + 1);
  }
}
if (flags.keep) console.log(PROJECT);
else rmSync(PROJECT, { recursive: true, force: true });
if (changed.size === 0) {
  console.log(`${flags.runs} runs with ${threadCounts.join(", ")} threads gave the same reports`);
} else {
  const names = new Set([...changed.keys()].map((text) => JSON.parse(text.slice(text.indexOf("{"))).code));
  console.log(`${changed.size} reports are not there on every run, from ${[...names].join(", ")}`);
  for (const [text, count] of [...changed].slice(0, 30)) console.log(`${count} of ${flags.runs} runs, ${text.slice(0, 500)}`);
  process.exit(1);
}
