/**
 * Makes read-only copies of real projects, so `compare-upstream.mjs` has code to lint.
 *
 * It copies every repository of the GitHub org `laststance` but this one, plus local folders you pass.
 * A copy that exists stays as it is. Delete `out/targets` (after `chmod -R u+w`) to start over.
 *
 * Usage: node clone-targets.mjs [--local <git checkout>]...
 *
 * A local folder counts as private: it gets the name `local-<n>`, and `compare-upstream.mjs`
 * keeps nothing but counts for it. Private repositories are handled the same way.
 */
import { execFileSync } from "node:child_process";
import {
  constants,
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readlinkSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";

const TARGETS = join(import.meta.dirname, "out", "targets");
const LIST = join(import.meta.dirname, "out", "targets.json");
const locals = [];
for (let args = process.argv.slice(2); args.length > 0; args = args.slice(2)) {
  if (args[0] !== "--local" || !args[1]) throw new Error("Usage: node clone-targets.mjs [--local <git checkout>]...");
  locals.push(resolve(args[1]));
}

const run = (command, args, options = {}) =>
  execFileSync(command, args, { encoding: "utf8", maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "pipe"], ...options });

/** Copies into a temporary name first, so an interrupted run never leaves half a target. */
function make(name, fill) {
  const target = join(TARGETS, name);
  if (existsSync(target)) return "kept";
  const partial = `${target}.partial`;
  if (existsSync(partial)) run("chmod", ["-R", "u+w", partial]);
  rmSync(partial, { recursive: true, force: true });
  fill(partial);
  renameSync(partial, target);
  run("chmod", ["-R", "a-w", target]);
  return "copied";
}

/** Copies what git tracks. `COPYFILE_FICLONE` shares disk blocks like `cp -c` and only reads the source. */
function copyTrackedFiles(source, target) {
  for (const file of run("git", ["-C", source, "ls-files", "-z"]).split("\0").filter(Boolean)) {
    const from = join(source, file);
    const stat = lstatSync(from, { throwIfNoEntry: false });
    // A tracked file can be deleted in the working tree, and a submodule is a folder
    if (!stat || stat.isDirectory()) continue;
    mkdirSync(dirname(join(target, file)), { recursive: true });
    if (stat.isSymbolicLink()) symlinkSync(readlinkSync(from), join(target, file));
    else copyFileSync(from, join(target, file), constants.COPYFILE_FICLONE);
  }
  // `out/` is git-ignored here. Without its own `.git`, oxlint would skip the whole copy.
  run("git", ["init", "--quiet", target]);
}

mkdirSync(TARGETS, { recursive: true });
const targets = [];
let failed = 0;
const add = (name, isPrivate, fill) => {
  try {
    const state = make(name, fill);
    targets.push({ name, private: isPrivate });
    console.log(`${state.padEnd(6)} ${name}`);
  } catch (error) {
    failed++;
    console.log(`FAILED ${name}: ${isPrivate ? "(private)" : String(error.stderr || error.message).trim().split("\n").at(-1)}`);
  }
};

/** This fork of Oxc. Its test files hold broken code on purpose, and no project looks like that. */
const OWN_REPOSITORY = "oxc";
const repos = JSON.parse(run("gh", ["repo", "list", "laststance", "--limit", "200", "--json", "name,isPrivate"]))
  .filter(({ name }) => name !== OWN_REPOSITORY);
for (const repo of repos.sort((a, b) => a.name.localeCompare(b.name))) {
  add(repo.name, repo.isPrivate, (dir) => run("gh", ["repo", "clone", `laststance/${repo.name}`, dir, "--", "--depth=1", "--quiet"]));
}
locals.forEach((source, index) => add(`local-${index + 1}`, true, (dir) => copyTrackedFiles(source, dir)));

writeFileSync(LIST, `${JSON.stringify(targets, null, 2)}\n`);
console.log(`${targets.length} targets (${repos.length} repositories, ${locals.length} local), ${failed} failed`);
process.exit(failed === 0 ? 0 : 1);
