/**
 * Prints which rules the property tests run, split into shards, as JSON for a workflow matrix.
 *
 * `node pick-rules.mjs [--base <commit>] [--most 60 --seed 1] [--shards 20]`. With a base commit it
 * picks the rules that changed since then, and those that use a changed helper. `--most` takes a
 * random part of a longer list, so a push stays cheap. Without a base it picks every rule.
 *
 * Rules in `neverEqual` of `originals.json` stay out: they run `oxc_formatter` or `oxc_react_compiler`, which differ
 * from Prettier and from the published React Compiler on purpose, so every run would find a program that differs.
 */
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { basename, join } from "node:path";
import { parseArgs } from "node:util";

/** One runner tests about this many rules in ten minutes. */
const RULES_PER_SHARD = 12;

const { values } = parseArgs({ options: {
  shards: { type: "string", default: "20" },
  base: { type: "string", default: "" },
  most: { type: "string", default: "" },
  seed: { type: "string", default: "1" },
} });
const ROOT = import.meta.dirname;
const REPOSITORY = join(ROOT, "../..");
const FOLDER = "crates/oxc_linter/src/eslint_parity";
const ORIGINALS = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));

const git = (...args) => execFileSync("git", args, { cwd: REPOSITORY, encoding: "utf8" });
/** A new branch has no commit before it, and a rewritten one can name a commit that is gone. */
const isKnown = (commit) => {
  try {
    git("cat-file", "-e", `${commit}^{commit}`);
    return true;
  } catch {
    return false;
  }
};
const base = values.base && isKnown(values.base) ? values.base : "";
const changed = base ? git("diff", "--name-only", `${base}...HEAD`).split("\n").filter(Boolean) : [];

/** Every helper that depends on a changed one, found by the names in the source. */
const utils = readdirSync(join(REPOSITORY, FOLDER, "utils"), { withFileTypes: true }).map((entry) => basename(entry.name, ".rs"));
const sourceOf = (path) => readFileSync(join(REPOSITORY, path), "utf8");
const utilPath = (name) => [`${FOLDER}/utils/${name}.rs`, `${FOLDER}/utils/${name}/mod.rs`].find((path) => existsSync(join(REPOSITORY, path)));
const touched = new Set(utils.filter((name) => changed.some((file) => file === `${FOLDER}/utils/${name}.rs` || file.startsWith(`${FOLDER}/utils/${name}/`))));
const uses = (source, names) => [...names].some((name) => new RegExp(`\\b${name}\\b`).test(source));
for (let size = -1; size !== touched.size; ) {
  size = touched.size;
  for (const name of utils) if (!touched.has(name) && uses(sourceOf(utilPath(name)), touched)) touched.add(name);
}
// The parser, the scopes and the token view reach every rule without a name in its source
const coreChanged = changed.some((file) => file.startsWith("crates/") && !file.startsWith(`${FOLDER}/rules/`) && !file.startsWith(`${FOLDER}/utils/`) && !file.startsWith(`${FOLDER}/cases/`) && !file.startsWith(`${FOLDER}/snapshots/`) && file.endsWith(".rs"));

const table = JSON.parse(readFileSync(join(ROOT, "out/result.json"), "utf8"));
let rules = [];
for (const [name, { plugin, neverEqual = [] }] of Object.entries(ORIGINALS)) {
  for (const rule of Object.keys(table[name] ?? {})) {
    const module = rule.replaceAll(/[-/]/g, "_");
    const file = [`${FOLDER}/rules/${plugin}/${module}.rs`, `${FOLDER}/rules/${plugin}/${module}/mod.rs`].find((path) => existsSync(join(REPOSITORY, path)));
    if (!file || neverEqual.includes(rule)) continue;
    if (!base || coreChanged || changed.includes(file) || uses(sourceOf(file), touched)) rules.push([name, rule]);
  }
}
// The workflow skips the property tests for an empty list, and a release must not pass that way
if (!base && rules.length === 0) throw new Error("no rule in out/result.json, run compare.mjs first");
if (values.most && rules.length > Number(values.most)) {
  const order = ([name, rule]) => createHash("sha256").update(`${values.seed} ${name} ${rule}`).digest("hex");
  // Changed rules always run, the seed only picks among those that use changed code
  const isChanged = ([name, rule]) => changed.some((file) => file.includes(`/rules/${ORIGINALS[name].plugin}/${rule.replaceAll(/[-/]/g, "_")}`));
  rules = rules.toSorted((a, b) => isChanged(b) - isChanged(a) || order(a).localeCompare(order(b))).slice(0, Number(values.most));
}
const count = Math.min(Number(values.shards), Math.ceil(rules.length / RULES_PER_SHARD));
console.log(JSON.stringify(Array.from({ length: count }, (_, index) => ({ index: index + 1, rules: rules.filter((_, at) => at % count === index) }))));
