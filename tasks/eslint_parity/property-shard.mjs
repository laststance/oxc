/**
 * Runs the property test for each rule in the `RULES` environment variable, a JSON list of
 * `[package, rule]`. `laststance_checks.yml` starts one per shard.
 */
import { spawnSync } from "node:child_process";
import { join } from "node:path";

const failed = [];
for (const [name, rule] of JSON.parse(process.env.RULES)) {
  const run = spawnSync(process.execPath, [join(import.meta.dirname, "property.mjs"), name, rule, "--seed", process.env.SEED ?? "1"], { stdio: "inherit" });
  if (run.status !== 0) failed.push(`${name}/${rule}`);
}
if (failed.length > 0) {
  console.log(`differences in ${failed.length} rules:\n${failed.join("\n")}`);
  process.exit(1);
}
