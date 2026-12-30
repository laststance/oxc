/**
 * Clones the source of every original plugin at the commit its npm release came from.
 *
 * The clones supply the original tests. `pnpm run clone` calls it, and it runs once per
 * version change in `originals.json`. A clone already at the right commit is left alone.
 */
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";

const ROOT = import.meta.dirname;
const ORIGINALS = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));
const only = process.argv.slice(2);
const git = (cwd, ...args) =>
  execFileSync("git", args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();

let failed = 0;
for (const [name, original] of Object.entries(ORIGINALS)) {
  if (only.length > 0 && !only.includes(name)) continue;
  const dir = join(ROOT, "originals", name.replace("/", "__"));
  const wanted = original.commit ?? original.ref ?? "HEAD";
  try {
    if (!existsSync(join(dir, ".git"))) {
      rmSync(dir, { recursive: true, force: true });
      mkdirSync(dir, { recursive: true });
      const cloneArgs = ["clone", "--quiet", "--filter=blob:none", "--no-checkout"];
      // Monorepos are large, so fetch only the folders the tests read
      if (original.sparse) cloneArgs.push("--sparse");
      // A tag needs one commit. A bare commit hash or HEAD needs history to resolve.
      if (original.ref) cloneArgs.push("--depth=1", "--branch", original.ref);
      git(ROOT, ...cloneArgs, `https://github.com/${original.repo}.git`, dir);
    }
    if (original.sparse) git(dir, "sparse-checkout", "set", ...original.sparse);
    git(dir, "-c", "advice.detachedHead=false", "checkout", "--quiet", "--force", original.ref ? "HEAD" : wanted);
    console.log(`ok   ${name}@${original.version} ${git(dir, "rev-parse", "--short", "HEAD")}`);
  } catch (error) {
    failed++;
    console.log(`FAIL ${name}: ${String(error.stderr ?? error.message).trim().split("\n").at(-1)}`);
  }
}
process.exit(failed === 0 ? 0 : 1);
