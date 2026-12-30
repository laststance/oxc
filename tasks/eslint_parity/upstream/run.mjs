/**
 * Runs one planned comparison on one side, and judges the results of both sides.
 *
 * `compare-upstream.mjs` is the only caller. The shape of a plan item is described in `plan.mjs`.
 */
import { execFile, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { lstat, mkdir, readdir, readFile, readlink, realpath, rm } from "node:fs/promises";
import { basename, dirname, join, sep } from "node:path";
import { promisify } from "node:util";
import { runSession } from "./language-server.mjs";

// Everything here is asynchronous, because a blocked event loop stops reading the output of other runs
const execute = promisify(execFile);

/** Starts the command and collects its output and exit code. */
export function run([binary, ...leading], args, cwd, env) {
  return new Promise((resolve, reject) => {
    const child = spawn(binary, [...leading, ...args], { cwd, env, stdio: ["ignore", "pipe", "pipe"] });
    const output = { stdout: [], stderr: [] };
    child.stdout.on("data", (chunk) => output.stdout.push(chunk));
    child.stderr.on("data", (chunk) => output.stderr.push(chunk));
    // A binary that cannot start would fail the same way on both sides and look equal
    child.on("error", reject);
    child.on("close", (code, signal) =>
      resolve({ exit: signal ?? code, stdout: Buffer.concat(output.stdout), stderr: Buffer.concat(output.stderr) }),
    );
  });
}

/** Masks the elapsed time, which only the summary at the very end holds. */
function maskElapsed(output) {
  const start = Math.max(0, output.length - 1000);
  const tail = output.subarray(start).toString("latin1");
  const masked = tail
    .replace(/(Finished in )[\d.]+(?:ms|s)( on \d+ files?)(?![^]*Finished in )/, "$1<time>$2")
    .replace(/("start_time": )[\d.e-]+(\s+\}\s*)$/, "$1<time>$2");
  return masked === tail ? output : Buffer.concat([output.subarray(0, start), Buffer.from(masked, "latin1")]);
}

const editText = (output, edit) => Buffer.from(edit(output.toString("latin1")), "latin1");

/**
 * Masks two values that are new in every run and only show up in error messages: the operating
 * system's thread ID in a panic, and the clock that the npm package puts in the URL of a JS config.
 */
const maskRunIds = (output) =>
  editText(output, (text) => text.replace(/^(thread '[^']*' )\(\d+\)( panicked)/gm, "$1(<id>)$2").replace(/\?cache=\d{13}\b/g, "?cache=<time>"));

const NORMALIZERS = {
  elapsed: maskElapsed,
  /** With several threads, files finish in any order. One diagnostic is one line in the `unix` format. */
  order: (output) => editText(maskElapsed(output), (text) => text.split("\n").sort().join("\n")),
  /** Keeps the rule, the call count and the source of a `--debug=timings` table, which sorts by time. */
  timings: (output) =>
    editText(output, (text) =>
      text
        .replace(/^(Finished in )[\d.]+(?:ms|s)( on )/m, "$1<time>$2")
        .split("\n")
        .map((line) => line.replace(/^(\S+\/\S+)\s+[\d.]+\s+[\d.]+%/, "$1").replace(/\s+/g, " ").replace(/-{3,}/g, "-"))
        .sort()
        .join("\n"),
    ),
};

/** Lists the files and links below a folder, without `.git`. */
async function* entriesIn(dir) {
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name !== ".git") yield* entriesIn(path);
    } else yield { path, isLink: entry.isSymbolicLink() };
  }
}

/** Describes every file by its mode and content hash. */
async function snapshot(root) {
  const files = new Map();
  for await (const { path, isLink } of entriesIn(root)) {
    const state = isLink
      ? `link ${await readlink(path)}`
      : `${(await lstat(path)).mode.toString(8)} ${createHash("sha1").update(await readFile(path)).digest("hex")}`;
    files.set(path.slice(root.length + 1), state);
  }
  return files;
}

const changedFiles = (before, after) =>
  [...new Set([...before.keys(), ...after.keys()])].filter((file) => before.get(file) !== after.get(file)).sort();

/** Copies a project so a run may write into it. */
async function writableCopy(source, copy) {
  await mkdir(dirname(copy), { recursive: true });
  await execute("cp", ["-Rc", source, copy]);
  await execute("chmod", ["-R", "u+w", copy]);
  // Oxlint follows links. A fix must never reach a file outside of the copy.
  const inside = (await realpath(copy)) + sep;
  for await (const { path, isLink } of entriesIn(copy)) {
    if (!isLink) continue;
    const target = await realpath(path).catch(() => "");
    if (!target.startsWith(inside)) await rm(path);
  }
}

/**
 * Runs a plan item on one side.
 *
 * @param command - The binary and its leading arguments.
 * @param copies - Folder for writable copies. Both sides get the same path, because outputs name it.
 * @returns `outputs`, one per step, and `files` with the state before and after a run that writes.
 */
export async function runSide(command, item, copies, baseEnv) {
  const env = { ...baseEnv, ...item.env };
  const cwd = item.writes ? join(copies, basename(item.cwd)) : item.cwd;
  if (item.writes) await writableCopy(item.cwd, cwd);
  const before = item.writes && (await snapshot(cwd));
  const outputs = [];
  if (item.session) outputs.push(await runSession(command, item.session, cwd, env));
  else for (const args of item.steps ?? [item.args]) outputs.push(await run(command, args, cwd, env));
  const files = item.writes && { before, after: await snapshot(cwd) };
  if (item.writes) await rm(copies, { recursive: true, force: true });
  return { outputs, files };
}

/**
 * Compares what both sides did.
 *
 * @returns `differs` lists `stdout`, `stderr`, `exit code` or `files`, and is empty when all is equal.
 */
export function judge(item, upstream, fork) {
  const normalize = NORMALIZERS[item.normalize ?? "elapsed"];
  const differs = new Set();
  let reordered = false;
  let crashes = 0;
  upstream.outputs.forEach((want, step) => {
    const got = fork.outputs[step];
    if (want.exit !== got.exit) differs.add("exit code");
    const crashed = typeof want.exit === "string";
    if (crashed) crashes++;
    if (crashed || item.npm) {
      for (const output of [want, got]) {
        for (const stream of ["stdout", "stderr"]) output[stream] = maskRunIds(output[stream]);
      }
    }
    for (const stream of ["stdout", "stderr"]) {
      if (!normalize(want[stream]).equals(normalize(got[stream]))) differs.add(stream);
      else if (!maskElapsed(want[stream]).equals(maskElapsed(got[stream]))) reordered = true;
    }
  });
  const wrongFiles = item.writes ? changedFiles(upstream.files.after, fork.files.after) : [];
  if (wrongFiles.length > 0) differs.add("files");
  return {
    differs: [...differs],
    newName: differs.size > 0 && namesSomethingNew(item, upstream.outputs, fork.outputs, differs),
    reordered,
    crashes,
    // Two rejected configs prove little about linting, so the report shows how many there are
    rejected: upstream.outputs.filter(({ stdout }) => stdout.subarray(0, 20).toString().startsWith("Failed to ")).length,
    wrongFiles,
    written: item.writes ? changedFiles(upstream.files.before, upstream.files.after).length : 0,
    exits: upstream.outputs.map(({ exit }) => exit),
    bytes: upstream.outputs.reduce((sum, { stdout, stderr }) => sum + stdout.length + stderr.length, 0),
  };
}

/**
 * Tells whether a difference exists only because the fork knows more names than upstream.
 *
 * Upstream rejects a config that turns on a rule it lacks, and it lists every option it knows
 * when a config has a wrong one. The fork cannot answer the same without hiding what it adds.
 */
function namesSomethingNew(item, [want], [got], differs) {
  const upstream = want.stdout.toString();
  if (item.isParity) {
    const missing = `Rule '${item.rule}' not found in plugin`;
    return want.exit === 1 && upstream.startsWith("Failed to parse oxlint configuration file.") && upstream.includes(missing);
  }
  return (
    differs.size === 1 && differs.has("stdout") && upstream.includes("unknown field `") &&
    got.stdout.toString().replace(", `eslintParity`", "") === upstream
  );
}
