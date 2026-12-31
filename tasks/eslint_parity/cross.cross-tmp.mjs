// Runs recorded typed programs of all rules through every typed rule. cross.cross-tmp.mjs <programs> <seed> <shard>/<shards>
import { spawnSync } from "node:child_process"; import { readFileSync, writeFileSync } from "node:fs"; import { join } from "node:path";
import { lintWithOriginal, dependsOnTypeScriptVersion } from "./lint-original.cross-tmp.mjs";
import { toRunnerCase, runnerEnvironment, readNotSupported } from "./runner-case.mjs"; import { needsTypes } from "./target-files.mjs"; import { loadRules } from "./original-rules.mjs";
const [programs, seed, shard] = process.argv.slice(2); const [part, parts] = shard.split("/").map(Number);
const ROOT = import.meta.dirname; const ORIGINALS = JSON.parse(readFileSync(join(ROOT, "originals.json")));
let state = Number(seed) * 7919 + 1; const random = (n) => { state = (state * 48271) % 2147483647; return state % n; };
const all = []; for (const name of ["@typescript-eslint/eslint-plugin", "@eslint-react/eslint-plugin"]) for (const line of readFileSync(join(ROOT, "out/expected", `${name.replace("/", "__")}.jsonl`), "utf8").split("\n").filter(Boolean)) all.push({ name, ...JSON.parse(line) });
const seen = new Set(); const typed = all.filter((it) => it.language.typed && !it.project && it.expected?.reports && it.code.length < 3000 && !seen.has(it.code) && seen.add(it.code));
const optionsOf = new Map(); for (const { name, rule, options, language } of all) { const key = `${name}/${rule}`; if (!optionsOf.has(key)) optionsOf.set(key, new Set(["[]"])); if (language.typed) optionsOf.get(key).add(JSON.stringify(options)); }
const picked = Array.from({ length: Number(programs) }, () => typed[random(typed.length)]).filter((_, index) => index % parts === part);
const found = []; let count = 0, withReports = 0, unparsed = 0, versions = 0; const started = Date.now();
for (const target of ["@typescript-eslint/eslint-plugin", "@eslint-react/eslint-plugin"]) {
  const { plugin } = ORIGINALS[target]; const { rules } = await loadRules(target);
  const names = Object.keys(rules).filter((rule) => needsTypes(plugin, rule));
  for (let at = 0; at < picked.length; at += 40) {
    const wants = []; const lines = [];
    for (const program of picked.slice(at, at + 40)) {
      const chosen = names.map((rule) => { const list = [...optionsOf.get(`${target}/${rule}`)]; return { rule, options: JSON.parse(random(2) ? "[]" : list[random(list.length)]) }; });
      const base = { code: program.code, filename: program.filename, settings: program.settings ?? {}, language: structuredClone(program.language), rule: names[0], options: [] };
      const want = await lintWithOriginal(target, { ...structuredClone(base), rules: chosen });
      if (!want.reports) continue;
      for (const { rule, options } of chosen) {
        const testCase = { ...base, rule, options };
        let line; try { line = JSON.stringify({ ...toRunnerCase(target, plugin, testCase), eslint_parity: true }); } catch { continue; }
        lines.push(line); wants.push({ testCase, reports: want.reports.filter((it) => it.rule === rule).map(({ rule: _, ...it }) => it) });
      }
    }
    if (lines.length === 0) continue;
    const run = spawnSync(join(ROOT, "../../target/debug/eslint_parity"), [], { input: `${lines.join("\n")}\n`, encoding: "utf8", maxBuffer: 1 << 30, env: { ...runnerEnvironment(), RAYON_NUM_THREADS: "2" } });
    const gots = run.stdout.trim().split("\n").map((line) => JSON.parse(line));
    if (gots.length !== wants.length) throw new Error(`${gots.length} ${wants.length} ${run.stderr.slice(0, 500)}`);
    gots.forEach((got, index) => {
      count++; const { testCase, reports } = wants[index]; if (reports.length > 0) withReports++;
      if (JSON.stringify(got.reports) === JSON.stringify(reports) ) return;
      if (!got.reports) unparsed++;
      let version; try { version = dependsOnTypeScriptVersion(structuredClone(testCase)); } catch { version = "error"; }
      if (version === true) { versions++; return; }
      found.push({ package: target, rule: testCase.rule, options: testCase.options, filename: testCase.filename, code: testCase.code, language: testCase.language, want: reports, got: got.reports ?? got });
    });
    writeFileSync(join(ROOT, `out/cross-${seed}-${part}.json`), JSON.stringify(found, null, 1));
    console.log(`${target} ${at + 40} of ${picked.length}, ${count} pairs, ${withReports} with reports, ${unparsed} without an answer, ${versions} depend on the version, ${found.length} differ, ${Math.round((Date.now() - started) / 1000)} s`);
  }
}
console.log("done");
