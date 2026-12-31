/**
 * What `compare-targets.mjs` and `benchmark-eslint.mjs` have to agree on: which files of a real
 * repository they lint, under which name a config loads each plugin, and which rules read types.
 */
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";

const RULES = join(import.meta.dirname, "../../crates/oxc_linter/src/eslint_parity/rules");

/** ESLint needs minutes for one bundled file, and nobody lints those. */
const LARGEST_FILE = 512 * 1024;

/**
 * Whether the port of a rule reads types with its default options, or `undefined` without a port.
 *
 * The plugins do not say it for all of their rules, so this reads `declare_oxc_lint!` in the port.
 */
export function needsTypes(plugin, rule) {
  const file = join(RULES, plugin, rule.replaceAll(/[-/]/g, "_"));
  const source = [`${file}.rs`, join(file, "mod.rs")].find((path) => existsSync(path));
  if (!source) return undefined;
  // This one only reads types if its options ask for them
  return rule !== "naming-convention" && /^ {4}types,$/m.test(readFileSync(source, "utf8"));
}

/** The name that a config gives the plugin. Disable comments in the code use it. */
export const prefixOf = (name) => name.replace(/\/eslint-plugin$/, "").replace("eslint-plugin-", "").replace(/-eslint-plugin$/, "");

/** Source files that git tracks, without the ones that are too large or that ESLint ignores. */
export function filesOf(folder) {
  const all = execFileSync("git", ["-C", folder, "ls-files", "-z", "--cached", "--others", "--exclude-standard"], { encoding: "utf8", maxBuffer: 1 << 28 })
    .split("\0").filter((file) => /\.[cm]?[jt]sx?$/.test(file) && !/(^|\/)node_modules\//.test(file)).map((file) => join(folder, file)).filter((file) => existsSync(file) && statSync(file).isFile());
  return { files: all.filter((file) => statSync(file).size <= LARGEST_FILE), skipped: all.filter((file) => statSync(file).size > LARGEST_FILE).length };
}
