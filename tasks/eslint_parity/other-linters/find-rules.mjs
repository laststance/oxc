/**
 * Finds the rules that Oxlint has in common with Biome and Rslint, and proves that each one works.
 *
 * It runs once per version change, and writes `rules.json`, which `benchmark-others.mjs` reads.
 * The names come from the source of the installed versions, not from this file. Biome names the ESLint
 * rule in `sources` of `declare_lint_rule!`. Only `.same()` counts, `.inspired()` is another rule.
 * Rslint uses the name of the original.
 *
 * A name proves nothing. So every linter also gets programs that the original reports. A rule that
 * stays silent in a linter on all of its programs is not one that this linter has. `silent` in
 * `rules.json` lists those.
 *
 * It needs `pnpm run record`, `expect` and `compare`, and `pnpm install` in this folder.
 *
 * Usage: node other-linters/find-rules.mjs --upstream <binary> [--oxlint <binary>]
 */
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { needsTypes } from "../target-files.mjs";
import { LINTERS, environmentOf } from "./linters.mjs";

const ROOT = join(import.meta.dirname, "..");
const REPO = join(ROOT, "../..");
const OUT = join(ROOT, "out/other-linters");
const { values: options } = parseArgs({ options: { upstream: { type: "string" }, oxlint: { type: "string", default: join(REPO, "target/release/oxlint") } } });
if (!options.upstream) throw new Error("Pass the unmodified CLI with --upstream <binary>");
const BINARIES = { ours: resolve(options.oxlint), upstream: resolve(options.upstream), biome: LINTERS.biome.binary, rslint: LINTERS.rslint.binary };

/** Enough to prove a rule. More only make the run longer. */
const PROGRAMS_PER_RULE = 12;

/** Rslint refuses a config that turns on this rule without an option. The others with that need stay silent. */
const NEEDS_OPTION = ["import/enforce-node-protocol-usage"];

const read = (...path) => readFileSync(join(...path), "utf8");
const filesIn = (folder) => readdirSync(folder, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile()).map((entry) => join(entry.parentPath, entry.name));

/** Clones one release, only the folders that hold rules. */
function clone(name, repo, tag, folders) {
  const place = join(OUT, `${name}-${LINTERS[name].version()}`);
  if (!existsSync(join(place, folders[0]))) {
    rmSync(place, { recursive: true, force: true });
    execFileSync("git", ["clone", "--quiet", "--depth=1", "--filter=blob:none", "--sparse", "--branch", tag, `https://github.com/${repo}.git`, place]);
    execFileSync("git", ["-C", place, "sparse-checkout", "set", ...folders]);
  }
  return place;
}

/** Folder of the ports for each source that Biome knows. The first of two sources in one rule wins. */
const BIOME_SOURCES = {
  EslintTypeScript: "typescript", Eslint: "eslint", EslintReact: "react", EslintReactHooks: "react", EslintReactRefresh: "react",
  EslintJsxA11y: "jsx_a11y", EslintNext: "nextjs", EslintImport: "import", EslintUnicorn: "unicorn", EslintPromise: "promise",
  EslintN: "node", EslintJest: "jest", EslintVitest: "vitest", EslintJsDoc: "jsdoc",
  EslintReactX: "eslint_react", EslintReactXyz: "eslint_react", EslintReactJsx: "eslint_react", EslintReactDom: "eslint_react",
  EslintReactRsc: "eslint_react", EslintReactNamingConvention: "eslint_react",
};

/** @returns The Biome rules for each rule of Oxlint, and the Biome rules that read types. */
function readBiome() {
  const root = join(clone("biome", "biomejs/biome", `@biomejs/biome@${LINTERS.biome.version()}`, ["crates/biome_js_analyze/src/lint"]), "crates/biome_js_analyze/src/lint");
  const rules = [];
  for (const group of readdirSync(root, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map(({ name }) => name)) {
    for (const file of filesIn(join(root, group))) {
      const [, block] = /declare_lint_rule! \{([\s\S]*?)\n\}/.exec(readFileSync(file, "utf8")) ?? [];
      if (!block) continue;
      const [, name] = /^\s*name: "(.+?)"/m.exec(block);
      const sources = [...block.matchAll(/RuleSource::(\w+)\(\s*"(.+?)",?\s*\)\s*\.same\(\)/g)];
      const originals = Object.entries(BIOME_SOURCES).flatMap(([source, plugin]) => sources.filter(([, from]) => from === source).map(([, , rule]) => `${plugin}/${rule}`));
      // `project` and `types` make Biome read all files before it lints, for one rule or for many
      rules.push({ name: `${group}/${name}`, originals, scansProject: /RuleDomain::(Types|Project)/.test(block) });
    }
  }
  return rules;
}

/** @returns Names of all rules in Rslint, as a config writes them. */
function readRslint() {
  const root = join(clone("rslint", "web-infra-dev/rslint", `v${LINTERS.rslint.version()}`, ["internal/rules", "internal/plugins"]), "internal");
  const nameIn = (file) => /rule\.(?:Rule\{|CreateRule\(rule\.Rule\{)\s*Name:\s*"(.+?)"/.exec(readFileSync(file, "utf8"))?.[1];
  const inFolder = (folder) => filesIn(folder).filter((file) => file.endsWith(".go") && !file.endsWith("_test.go")).map(nameIn).filter(Boolean);
  const plugins = readdirSync(join(root, "plugins"));
  // `CreateRule` puts the prefix in front of the rules of typescript-eslint
  return new Set([...inFolder(join(root, "rules")), ...plugins.flatMap((plugin) => inFolder(join(root, "plugins", plugin, "rules")).map((name) => plugin === "typescript" ? `@typescript-eslint/${name.replace("@typescript-eslint/", "")}` : name))]);
}

const originals = JSON.parse(read(ROOT, "originals.json"));
const results = JSON.parse(read(ROOT, "out/result.json"));
const upstreamRules = JSON.parse(execFileSync(BINARIES.upstream, ["--rules", "-f", "json"], { encoding: "utf8" }));
const upstreamNames = new Set(upstreamRules.map(({ scope, value }) => `${scope}/${value}`));
/** Upstream has one version of these for ESLint and typescript-eslint. */
const [, adapted] = /const TYPESCRIPT_COMPATIBLE_ESLINT_RULES.*?= \[([\s\S]*?)\];/.exec(read(REPO, "crates/oxc_linter/src/utils/mod.rs"));
const adaptedToTypescript = new Set([...adapted.matchAll(/^\s*"(.+?)"/gm)].map(([, rule]) => rule));

function upstreamNameOf(plugin, rule) {
  if (upstreamNames.has(`${plugin}/${rule}`)) return `${plugin}/${rule}`;
  if (plugin === "typescript" && adaptedToTypescript.has(rule) && upstreamNames.has(`eslint/${rule}`)) return `eslint/${rule}`;
}

/** Every rule of our CLI: the ports that equal their original, and the ones that upstream has and nobody ported. */
const ours = [];
for (const [name, { plugin }] of Object.entries(originals)) {
  for (const [rule, { state }] of Object.entries(results[name] ?? {})) {
    if (["pass", "documented"].includes(state)) ours.push({ rule: `${plugin}/${rule}`, package: name, types: needsTypes(plugin, rule) ?? false });
  }
}
const ported = new Set(ours.map(({ rule }) => rule));
for (const { scope, value, type_aware: types } of upstreamRules) {
  const rule = `${scope}/${value}`;
  if (!ported.has(rule) && !["oxc", "vue", "react_perf"].includes(scope)) ours.push({ rule, types, inherited: true });
}

const RSLINT_PREFIXES = { eslint: "", typescript: "@typescript-eslint/", react: "react/", jsx_a11y: "jsx-a11y/", import: "import/", unicorn: "unicorn/", promise: "promise/", jest: "jest/", node: "node/" };
const biomeRules = readBiome();
const rslintRules = readRslint();
const entries = ours.map((entry) => {
  const [plugin, name] = entry.rule.split(/\/(.*)/);
  const prefix = entry.package === "eslint-plugin-react-hooks" ? "react-hooks/" : RSLINT_PREFIXES[plugin];
  const biome = biomeRules.filter(({ originals }) => originals.includes(entry.rule));
  return {
    rule: entry.rule,
    ...(entry.types && { types: true }),
    ...(entry.inherited && { inherited: true }),
    upstream: upstreamNameOf(plugin, name),
    // A rule without types that makes Biome read the whole project would cost it time for nothing
    ...(biome.length > 0 && biome.every(({ scansProject }) => entry.types || !scansProject) && { biome: biome.map(({ name }) => name) }),
    ...(prefix !== undefined && rslintRules.has(prefix + name) && { rslint: prefix + name }),
  };
}).filter((entry) => !NEEDS_OPTION.includes(entry.rule) && (entry.upstream || entry.biome || entry.rslint));

/** Programs that the original reports with its default options, from the recorded tests. */
const recorded = new Map();
for (const [name, { plugin }] of Object.entries(originals)) {
  const file = join(ROOT, "out/expected", `${name.replace("/", "__")}.jsonl`);
  for (const line of read(file).split("\n").filter(Boolean)) {
    const { rule, code, options, expected, settings } = JSON.parse(line);
    if (!expected?.reports?.length || options?.length || Object.keys(settings ?? {}).length) continue;
    const id = `${plugin}/${rule}`;
    recorded.set(id, [...(recorded.get(id) ?? []), code]);
  }
}

/** Every text in the `fail` list of a rule of upstream. One that is an option and no program reports nothing. */
function programsOfUpstream(rule) {
  const [plugin, name] = rule.split("/");
  const file = join(REPO, "crates/oxc_linter/src/rules", plugin, name.replaceAll("-", "_"));
  const source = [`${file}.rs`, join(file, "mod.rs")].find((path) => existsSync(path));
  const [, list] = (source && /let (?:mut )?fail[^=]*= vec!\[([\s\S]*?)\n {4}\];/.exec(readFileSync(source, "utf8"))) || [];
  return [...(list ?? "").matchAll(/\br(#*)"([\s\S]*?)"\1|"((?:[^"\\]|\\[\s\S])*)"/g)].map(([, , raw, escaped]) => raw ?? escaped.replace(/\\\n\s*/g, "").replaceAll('\\"', '"').replaceAll("\\n", "\n").replaceAll("\\\\", "\\"));
}

/** Biome only knows a hook that is imported from React, and most tests leave the import out. */
const REACT = 'import React, { useCallback, useContext, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useReducer, useRef, useState } from "react";';

/** Biome 2.6.12 follows a variable that is its own value until the stack is full, and the run ends. */
const CRASHING = new Set(["var a = a; a.cookie = 0; document.cookie = 0;"]);

/** Spreads the picks over the whole list, because tests next to each other look alike. */
function pick(list) {
  const unique = [...new Set(list)].filter((code) => !CRASHING.has(code));
  const step = Math.max(1, unique.length / PROGRAMS_PER_RULE);
  return Array.from({ length: Math.min(PROGRAMS_PER_RULE, unique.length) }, (_, index) => unique[Math.floor(index * step)]);
}

/**
 * Lints the programs of some rules with one linter, and tells which rules it reported.
 *
 * Each program gets a folder named after its rule, so a report of one rule never counts for another.
 */
function provenIn(name, place, rules, withTypes) {
  const linter = LINTERS[name];
  const names = [...new Set(rules.flatMap((entry) => linter.namesOf(entry)))];
  if (names.length === 0) return new Set();
  const args = [...linter.setUp(place, names, withTypes), ...linter.detailed, join(place, "source")];
  const { stdout, stderr, status } = spawnSync(BINARIES[name], args, { cwd: place, env: environmentOf(name, place, { withTypes }), encoding: "utf8", maxBuffer: 1 << 29 });
  let reports;
  // Rslint ends with 0 after warnings, and prints nothing at all if it cannot start
  if (name === "rslint" && status !== 0 && !stdout) throw new Error(`rslint failed with ${status}: ${stderr.slice(0, 2000)}`);
  try {
    reports = linter.reportsOf(stdout);
  } catch (cause) {
    throw new Error(`${name} failed with ${status}: ${stdout.slice(0, 500)}${stderr.slice(0, 2000)}`, { cause });
  }
  return new Set(reports.flatMap(({ rule, file }) => {
    const index = /source\/(\d+)\//.exec(file ?? "")?.[1];
    return index !== undefined && linter.namesOf(rules[index]).includes(rule) ? [rules[index].rule] : [];
  }));
}

const silent = [];
const withoutProgram = [];
for (const withTypes of [false, true]) {
  const all = entries.filter((entry) => Boolean(entry.types) === withTypes);
  for (let start = 0; start < all.length; start += 60) {
    const rules = all.slice(start, start + 60);
    const place = join(OUT, "proof");
    rmSync(place, { recursive: true, force: true });
    mkdirSync(join(place, "home"), { recursive: true });
    spawnSync("git", ["init", "-q", place]);
    if (withTypes) {
      mkdirSync(join(place, "source"), { recursive: true });
      writeFileSync(join(place, "source/tsconfig.json"), JSON.stringify({ compilerOptions: { strict: true, target: "esnext", module: "esnext", moduleResolution: "bundler", lib: ["esnext", "dom"], jsx: "preserve", allowJs: true, noEmit: true, types: [] } }));
    }
    rules.forEach((entry, index) => {
      const programs = pick(entry.inherited ? programsOfUpstream(entry.rule) : [...(recorded.get(entry.rule) ?? []), ...programsOfUpstream(entry.upstream ?? entry.rule)]);
      if (programs.length === 0) withoutProgram.push(entry.rule);
      const folder = join(place, "source", String(index));
      mkdirSync(folder, { recursive: true });
      programs.forEach((code, number) => {
        // Rules for tests only look at test files, and only some syntax parses in each kind of file
        const test = /^(jest|vitest)\//.test(entry.rule) ? ".test" : "";
        // Without an export, all scripts of a project share their global names
        for (const extension of ["ts", "tsx", "jsx"]) writeFileSync(join(folder, `program${number}${test}.${extension}`), withTypes ? `${code}\nexport {};\n` : code);
        if (/react\//.test(entry.rule)) writeFileSync(join(folder, `program${number}.react.jsx`), `${REACT}\n${code}`);
      });
    });
    for (const name of Object.keys(LINTERS)) {
      const proven = provenIn(name, place, rules, withTypes);
      for (const entry of rules) {
        if (LINTERS[name].namesOf(entry).length === 0 || proven.has(entry.rule)) continue;
        if (!withoutProgram.includes(entry.rule)) silent.push({ rule: entry.rule, linter: name, name: LINTERS[name].namesOf(entry).join(", ") });
        if (name === "ours") entry.isSilent = true;
        else delete entry[name];
      }
    }
    process.stderr.write(`\rproved ${withTypes ? "with" : "without"} types: ${Math.min(start + 60, all.length)} of ${all.length}  `);
  }
}
process.stderr.write("\n");

const proven = entries.filter((entry) => !entry.isSilent && (entry.upstream || entry.biome || entry.rslint));
const versions = Object.fromEntries(Object.entries(LINTERS).map(([name, linter]) => [name, linter.version(BINARIES[name])]));
const lines = (list) => `[\n${list.map((item) => `    ${JSON.stringify(item)}`).join(",\n")}\n  ]`;
writeFileSync(join(import.meta.dirname, "rules.json"), `{\n  "versions": ${JSON.stringify(versions)},\n  "rules": ${lines(proven)},\n  "silent": ${lines(silent)}\n}\n`);

const count = (test) => ["without", "with"].map((kind) => `${proven.filter((entry) => Boolean(entry.types) === (kind === "with") && test(entry)).length} ${kind} types`).join(", ");
console.log(`all four: ${count((entry) => entry.upstream && entry.biome && entry.rslint)}`);
for (const name of ["upstream", "biome", "rslint"]) console.log(`ours and ${name}: ${count((entry) => entry[name])}`);
console.log(`silent: ${Object.keys(LINTERS).map((name) => `${name} ${silent.filter(({ linter }) => linter === name).length}`).join(", ")}; no program for ${withoutProgram.length} rules`);
