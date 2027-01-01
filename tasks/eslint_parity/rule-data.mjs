/**
 * Writes one JSON file with every rule, which the site in `website/laststance/` shows.
 *
 * `pnpm run rule-data` calls it, after `cargo build -p website_linter` and `compare.mjs`. The
 * Rust command knows what the linter does. The published originals know which rules are
 * recommended or deprecated. `out/result.json` knows which rules report the same.
 *
 * @example
 * node tasks/eslint_parity/rule-data.mjs --bin target/release/website_linter --out rules.json
 */
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { folder, readPrinted, rowOf, textOf } from "../../npm/laststance-oxlint/refresh-rule-data.mjs";
import { loadRules } from "./original-rules.mjs";
import { unexplainedDifferences } from "./core-differences.mjs";
import { NEVER_REPORT } from "./runner-case.mjs";

const ROOT = import.meta.dirname;
const REPOSITORY = join(ROOT, "../..");
const args = process.argv.slice(2);
const flag = (name, fallback) => {
  const at = args.indexOf(name);
  return at < 0 ? fallback : resolve(args[at + 1]);
};
const binary = flag("--bin", join(REPOSITORY, "target/debug/website_linter"));
const output = flag("--out", join(REPOSITORY, "website/laststance/generated/rules.json"));

const readJson = (path) => JSON.parse(readFileSync(path, "utf8"));
const readLines = (text) => text.split("\n").filter(Boolean).map((line) => JSON.parse(line));

const RESULT = join(ROOT, "out/result.json");
if (!existsSync(RESULT)) throw new Error("out/result.json is missing. Run `node tasks/eslint_parity/compare.mjs` first.");
const originals = readJson(join(ROOT, "originals.json"));
const results = readJson(RESULT);
const explained = readLines(readFileSync(join(ROOT, "not-supported.jsonl"), "utf8"));
/** The shortest recorded program of each rule that nobody has explained yet. */
const unexplained = unexplainedDifferences(explained).map((entry) => {
  const cases = readLines(readFileSync(join(ROOT, "out/expected", `${entry.package.replace("/", "__")}.jsonl`), "utf8")).filter(({ id }) => entry.ids.includes(id));
  const { code, options } = cases.sort((a, b) => a.code.length - b.code.length)[0];
  return { ...entry, code, options };
});
const notSupported = [...explained, ...unexplained];
// The Rust command finds source files from the folder it runs in
const printed = readPrinted(execFileSync(binary, ["rule-data"], { cwd: REPOSITORY, encoding: "utf8", maxBuffer: 1 << 28 }));

/**
 * Lists the rules a plugin's own recommended config turns on.
 *
 * Plugins publish it as an object or a list, under `configs`, `configs.flat` or `flatConfigs`.
 *
 * @returns `undefined` when the plugin publishes no recommended config.
 */
function recommendedRules(plugin) {
  const places = [plugin?.configs, plugin?.flatConfigs, plugin?.configs?.flat].filter(Boolean);
  const names = ["recommended", "recommended-type-checked"];
  // The flat version comes first, because the old one can hide its rules behind `extends`
  const found = names.flatMap((name) => places.map((place) => place[`flat/${name}`] ?? place[name]).find(Boolean) ?? []);
  if (found.length === 0) return undefined;
  const on = found.flat().flatMap((config) => Object.entries(config.rules ?? {}))
    .filter(([, entry]) => !["off", 0].includes([entry].flat()[0]));
  return new Set(on.map(([key]) => key.replace(/^(@[^/]+\/)?[^/]+\//, "")).concat(on.map(([key]) => key.replace(/^[^/]+\//, ""))));
}

/** Turns the many shapes of `meta.deprecated` and `meta.replacedBy` into one. */
function deprecation(meta) {
  if (!meta?.deprecated) return null;
  const details = typeof meta.deprecated === "object" ? meta.deprecated : {};
  const replacements = details.replacedBy ?? [];
  return {
    message: details.message ?? null,
    replacedBy: replacements.length > 0
      ? replacements.map(({ rule, plugin, message, url }) => ({ name: rule?.name ?? plugin?.name ?? message, url: rule?.url ?? plugin?.url ?? url ?? null }))
      : (meta.replacedBy ?? []).filter((name) => /^[@\w/-]+$/.test(name)).map((name) => ({ name, url: null })),
  };
}

const byFolder = new Map();
for (const [name, { plugin, version, license }] of Object.entries(originals)) {
  const { rules, plugin: loaded } = await loadRules(name);
  // The recommended config of ESLint itself is generated from this flag
  const recommended = name === "eslint"
    ? new Set(Object.keys(rules).filter((rule) => rules[rule].meta?.docs?.recommended))
    : recommendedRules(loaded);
  byFolder.set(plugin, [...(byFolder.get(plugin) ?? []), { name, version, license, rules, recommended }]);
}

const unproven = [];
const rules = [...printed.values()].map(({ upstream, parity }) => {
  const { plugin, name } = upstream ?? parity;
  // Two packages can ship the same rule, for example `import` and `import-x`
  const candidates = (byFolder.get(folder(plugin)) ?? []).filter(({ rules }) => rules[name]);
  // Without a single report in the recorded cases, equal results prove nothing
  const isEqual = (original) => {
    const row = results[original.name]?.[name];
    return row?.state === "pass" && (row.reported > 0 || NEVER_REPORT.has(name));
  };
  const original = candidates.find(isEqual) ?? candidates[0];
  const result = original && results[original.name]?.[name];
  const example = notSupported
    .filter((entry) => entry.rule === name && originals[entry.package]?.plugin === folder(plugin))
    .sort((a, b) => a.code.length - b.code.length)[0];
  const equal = original !== undefined && isEqual(original);
  // A finished parity rule is equal or explains why not, so anything else means old results
  if (parity && !equal && !example) unproven.push(`${plugin}/${name}`);

  const meta = original?.rules[name].meta;
  const { recommended, docsUrl } = parity ?? upstream;
  return rowOf({ upstream, parity }, {
    recommended: original?.recommended?.has(name) ?? recommended,
    deprecated: deprecation(meta),
    // `exhaustive-deps` names a GitHub issue as its docs, and Oxlint knows the real page
    docsUrl: (/\/issues\/\d+/.test(meta?.docs?.url ?? "") && docsUrl) || (meta?.docs?.url ?? docsUrl),
    original: original ? { package: original.name, version: original.version, license: original.license } : null,
    otherOriginals: candidates.filter((other) => other !== original).map((other) => ({ package: other.name, version: other.version, license: other.license, equal: isEqual(other) })),
    parity: example ? "not supported" : equal ? "equal" : "upstream behavior only",
    cases: result ? { total: result.cases, equal: result.equal } : null,
    notSupported: example ? { code: example.code, options: example.options ?? [], cause: example.cause } : null,
  });
});

if (unproven.length > 0) {
  throw new Error(`${unproven.length} ESLint parity rules are not equal in out/result.json and have no line in not-supported.jsonl: ${unproven.join(", ")}. Build \`eslint_parity\` and run \`node tasks/eslint_parity/compare.mjs\` again.`);
}

writeFileSync(output, textOf(rules));

const count = (state) => rules.filter((rule) => rule.parity === state).length;
console.log(`${rules.length} rules in ${output}: ${count("equal")} equal, ${count("upstream behavior only")} upstream behavior only, ${count("not supported")} not supported`);
