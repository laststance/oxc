/**
 * Checks that the fork lints as fast as the unmodified upstream CLI with the same config.
 *
 * Both binaries take turns on one target, so load on the machine hits both alike. Instructions
 * retired hardly depend on that load. CPU time and wall time do, so read them with the spread.
 *
 * Usage: node benchmark-upstream.mjs --upstream <binary> [--fork <binary>] [--target oxc] [--runs 10]
 */
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { cpus, loadavg } from "node:os";

const ROOT = import.meta.dirname;
const options = { "--fork": join(ROOT, "../../target/release/oxlint"), "--target": "oxc", "--runs": "10" };
for (let args = process.argv.slice(2); args.length > 0; args = args.slice(2)) options[args[0]] = args[1];
if (!options["--upstream"]) throw new Error("Pass the unmodified CLI with --upstream <binary>");

const cwd = join(ROOT, "out/targets", options["--target"]);
const env = { PATH: "/usr/bin:/bin", HOME: "/var/empty" };
const CONFIGS = {
  "default rules": [],
  "all rules": ["-D", "all", "--import-plugin", "--react-plugin", "--jsdoc-plugin", "--jsx-a11y-plugin", "--node-plugin", "--promise-plugin"],
};
const METRICS = {
  "wall s": /([\d.]+) real/,
  "cpu s": /([\d.]+) user\s+([\d.]+) sys/,
  "instructions G": /(\d+)\s+instructions retired/,
};

function measure(side, args) {
  const command = [options[`--${side}`], "--threads=1", "--silent", "--disable-nested-config", ...args];
  const run = spawnSync("/usr/bin/time", ["-l", ...command], { cwd, env, encoding: "utf8" });
  // The summary proves that the run linted, and it must be the same work every time
  const work = /on \d+ files? with \d+ rules/.exec(run.stdout)?.[0];
  if (!work || run.status > 1) throw new Error(`${side} did not lint: ${run.stdout}${run.stderr}`);
  const values = Object.entries(METRICS).map(([name, pattern]) => {
    const sum = pattern.exec(run.stderr).slice(1).reduce((total, value) => total + Number(value), 0);
    return [name, name === "instructions G" ? sum / 1e9 : sum];
  });
  return { work, ...Object.fromEntries(values) };
}

const median = (values) => {
  const sorted = [...values].sort((a, b) => a - b);
  return (sorted[Math.floor((sorted.length - 1) / 2)] + sorted[Math.ceil((sorted.length - 1) / 2)]) / 2;
};

let slower = false;
for (const [name, args] of Object.entries(CONFIGS)) {
  const load = loadavg()[0];
  const runs = { upstream: [], fork: [] };
  // One run each to fill the file cache, then keep nothing from it
  for (const side of ["upstream", "fork"]) measure(side, args);
  for (let index = 0; index < Number(options["--runs"]); index++) {
    // Swap who goes first, so neither side always runs on a warmer machine
    for (const side of index % 2 === 0 ? ["upstream", "fork"] : ["fork", "upstream"]) runs[side].push(measure(side, args));
  }
  const work = new Set([...runs.upstream, ...runs.fork].map((run) => run.work));
  if (work.size !== 1) throw new Error(`the sides did different work: ${[...work].join(", ")}`);
  console.log(`${name}: ${[...work][0]}, ${options["--runs"]} runs per side, load ${load.toFixed(0)} → ${loadavg()[0].toFixed(0)} on ${cpus().length} cores`);
  for (const metric of Object.keys(METRICS)) {
    const [upstream, fork] = [runs.upstream, runs.fork].map((side) => side.map((run) => run[metric]));
    const change = (median(fork) / median(upstream) - 1) * 100;
    // Half the range of each side, relative to its median: what one more run could shift
    const spread = Math.max(...[upstream, fork].map((side) => ((Math.max(...side) - Math.min(...side)) / 2 / median(side)) * 100));
    const show = (side) => `${median(side).toFixed(2)} (${Math.min(...side).toFixed(2)}–${Math.max(...side).toFixed(2)})`;
    const verdict = Math.abs(change) < spread ? "within the spread" : change > 3 ? "TOO SLOW" : "ok";
    if (metric === "instructions G" && change > 3) slower = true;
    console.log(`  ${metric.padEnd(15)} upstream ${show(upstream)}  fork ${show(fork)}  ${change >= 0 ? "+" : ""}${change.toFixed(2)} %  spread ±${spread.toFixed(1)} %  ${verdict}`);
  }
}
process.exit(slower ? 1 : 0);
