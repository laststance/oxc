/**
 * Proves that the fork's CLI behaves like the unmodified upstream CLI.
 *
 * Both sides run with the same arguments in the same folder. Stdout, stderr, the exit code and,
 * for runs that write, every file must be equal byte by byte. Only the elapsed time in the summary
 * is masked, plus the thread ID in a panic and the clock in the URL of a JS config that throws.
 * `upstream/plan.mjs` lists what runs.
 *
 * Upstream orders some JS plugin diagnostics at random. If the sides differ, upstream runs again up
 * to 12 times. The fork passes if its output equals one of those, and the item counts as `varies`.
 *
 * It needs `clone-targets.mjs`, `pnpm run record` and a release build of the CLI
 * (`cargo build --release --features allocator -p oxlint`). JS plugins and JS configs need the npm packages too. Take the
 * ones that `laststance_release.yml` built, its artifact `npm-packages`, so that this compares what users get.
 *
 * Usage: node compare-upstream.mjs --upstream <binary> --upstream-npm <node_modules with oxlint>
 *        --fork-npm <npm-packages> [--fork <binary>] [--group <name>] [--target <name>] [--jobs <n>]
 *
 * It exits with 1 if anything differs or if fewer comparisons ran than planned. Outputs that
 * differ go to `out/differences/`, except those of private targets, which only count.
 */
import { execFileSync } from "node:child_process";
import { copyFileSync, cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { makePlan } from "./upstream/plan.mjs";
import { judge, runSide } from "./upstream/run.mjs";

const REPO = join(import.meta.dirname, "../..");
const OUT = join(import.meta.dirname, "out");
const WORK = join(OUT, "work");
const NPM = join(WORK, "npm");
const DIFFERENCES = join(OUT, "differences");

const options = { "--fork": join(REPO, "target/release/oxlint"), "--jobs": "4" };
for (let args = process.argv.slice(2); args.length > 0; args = args.slice(2)) {
  if (!["--upstream", "--upstream-npm", "--fork", "--fork-npm", "--group", "--target", "--jobs"].includes(args[0]) || !args[1]) {
    throw new Error(`Unknown or empty option ${args[0]}`);
  }
  options[args[0]] = args[1];
}
if (!options["--upstream"] || !options["--upstream-npm"] || !options["--fork-npm"]) throw new Error("Pass --upstream <binary>, --upstream-npm <node_modules> and --fork-npm <npm-packages>");

/** A fixed environment, because agents, CI systems and color settings change the output. */
const ENV = { PATH: "/usr/bin:/bin", HOME: join(WORK, "home"), LANG: "en_US.UTF-8" };

/** `--help` prints the name of the binary, so both copies are called `oxlint`. */
function installBinary(side) {
  const target = join(OUT, "bin", side, "oxlint");
  mkdirSync(dirname(target), { recursive: true });
  rmSync(target, { force: true });
  copyFileSync(options[`--${side}`], target);
  return [target];
}

/** Puts one side's npm build in place. Both use the same path, because stack traces print it. */
function installNpm(side) {
  rmSync(join(NPM, "dist"), { recursive: true, force: true });
  rmSync(join(NPM, "node_modules"), { recursive: true, force: true });
  if (side === "upstream") {
    cpSync(join(options["--upstream-npm"], "oxlint/dist"), join(NPM, "dist"), { recursive: true });
    cpSync(join(options["--upstream-npm"], "@oxlint"), join(NPM, "node_modules/@oxlint"), { recursive: true });
  } else {
    const packages = options["--fork-npm"];
    const platform = `binding-${process.platform}-${process.arch}`;
    const { name } = JSON.parse(readFileSync(join(packages, platform, "package.json"), "utf8"));
    cpSync(join(packages, "oxlint/dist"), join(NPM, "dist"), { recursive: true });
    cpSync(join(packages, platform), join(NPM, "node_modules", name), { recursive: true });
  }
  return [process.execPath, join(NPM, "dist/cli.js")];
}

function removeWork() {
  if (!existsSync(WORK)) return;
  execFileSync("chmod", ["-R", "u+w", WORK]);
  rmSync(WORK, { recursive: true, force: true });
}

removeWork();
rmSync(DIFFERENCES, { recursive: true, force: true });
mkdirSync(ENV.HOME, { recursive: true });
// A `.git` folder stops Oxlint from applying this repository's `.gitignore`, which lists `out/`
execFileSync("git", ["init", "--quiet", WORK]);

const binaries = { upstream: installBinary("upstream"), fork: installBinary("fork") };
const plan = (await makePlan(WORK, binaries.upstream, ENV))
  .map((item, index) => ({ ...item, id: String(index).padStart(5, "0") }))
  .filter(({ group, target }) => (options["--group"] ?? group) === group && (options["--target"] ?? target) === target);
if (plan.length === 0) throw new Error("nothing to compare");

const COLUMNS = { planned: 8, ran: 8, differ: 8, newName: 9, reordered: 11, crashes: 9, rejected: 10, varies: 8, written: 9 };
const groups = new Map();
for (const { group } of plan) {
  if (!groups.has(group)) groups.set(group, { planned: 0, ran: 0, differ: 0, newName: 0, reordered: 0, crashes: 0, rejected: 0, varies: 0, written: 0, bytes: 0, exits: {} });
  groups.get(group).planned++;
}

const started = Date.now();
let done = 0;
const failures = [];

/**
 * Counts one result, and keeps what a person needs to look into a difference.
 *
 * @param rerun - Runs the item on the upstream side once more.
 */
async function report(item, upstream, fork, rerun) {
  let result = judge(item, upstream, fork);
  let varies = false;
  for (let attempt = 0; attempt < 12 && result.differs.length > 0 && !result.newName; attempt++) {
    const again = judge(item, await rerun(), fork);
    varies = again.differs.length === 0;
    if (varies) result = again;
  }
  const stats = groups.get(item.group);
  stats.ran++;
  stats.bytes += result.bytes;
  stats.written += result.written;
  stats.crashes += result.crashes;
  stats.rejected += result.rejected;
  for (const exit of result.exits) stats.exits[exit] = (stats.exits[exit] ?? 0) + 1;
  if (result.reordered) stats.reordered++;
  if (varies) stats.varies++;
  if (result.newName) stats.newName++;
  else if (result.differs.length > 0) {
    stats.differ++;
    failures.push({ id: item.id, group: item.group, target: item.target, differs: result.differs });
    const args = item.session ? [`--lsp ${JSON.stringify(item.private ? item.session.mode : item.session)}`] : (item.steps ?? [item.args]).map((step) => step.join(" "));
    console.log(`DIFF ${item.id} [${item.group}] ${item.target}: ${result.differs.join(", ")} | oxlint ${args.join(" && ").slice(0, 200)}`);
    if (!item.private) {
      const dir = join(DIFFERENCES, item.id);
      mkdirSync(dir, { recursive: true });
      writeFileSync(join(dir, "item.json"), JSON.stringify({ ...item, ...result }, null, 2));
      for (const [side, { outputs }] of Object.entries({ upstream, fork })) {
        outputs.forEach((output, step) => {
          for (const stream of ["stdout", "stderr"]) writeFileSync(join(dir, `${step}.${stream}.${side}`), output[stream]);
        });
      }
    }
  }
  if (++done % 500 === 0) console.error(`${done}/${plan.length} after ${Math.round((Date.now() - started) / 1000)} s`);
}

/** Works through the items with a few runs at a time. */
async function inParallel(items, work) {
  let next = 0;
  const worker = async () => {
    while (next < items.length) await work(items[next++]);
  };
  await Promise.all(Array.from({ length: Number(options["--jobs"]) }, worker));
}
const side = (command, item) => runSide(command, item, join(WORK, "copies", item.id), ENV);

await inParallel(
  plan.filter((item) => !item.npm),
  async (item) => {
    const upstream = () => side(binaries.upstream, item);
    await report(item, await upstream(), await side(binaries.fork, item), upstream);
  },
);
const npmItems = plan.filter((item) => item.npm);
if (npmItems.length > 0) {
  const results = new Map(npmItems.map((item) => [item, {}]));
  for (const name of ["upstream", "fork", "upstream"]) {
    const command = installNpm(name);
    const upstreamAgain = results.get(npmItems[0]).fork !== undefined;
    await inParallel(npmItems, async (item) => {
      const result = results.get(item);
      if (!upstreamAgain) result[name] = await side(command, item);
      else await report(item, result.upstream, result.fork, () => side(command, item));
    });
  }
}

const total = Object.fromEntries(Object.keys(COLUMNS).map((name) => [name, 0]));
const row = (group, values) => group.padEnd(20) + Object.entries(COLUMNS).map(([name, width]) => String(values[name]).padStart(width)).join("");
console.log(`${row("group", Object.fromEntries(Object.keys(COLUMNS).map((name) => [name, name])))}  output, exit codes of upstream`);
for (const [group, stats] of groups) {
  for (const key of Object.keys(total)) total[key] += stats[key];
  console.log(`${row(group, stats)}  ${(stats.bytes / 1e6).toFixed(1)} MB ${JSON.stringify(stats.exits)}`);
}
console.log(row("total", total));
const passed = total.differ === 0 && total.ran === total.planned;
console.log(
  `${passed ? "PASS" : "FAIL"}: ${total.ran} of ${total.planned} comparisons ran, ${total.differ} differ, ` +
    `${total.newName} differ only because the fork knows a rule or option that upstream lacks`,
);
writeFileSync(join(OUT, "upstream-result.json"), JSON.stringify({ passed, total, groups: Object.fromEntries(groups), failures }, null, 2));
removeWork();
process.exit(passed ? 0 : 1);
