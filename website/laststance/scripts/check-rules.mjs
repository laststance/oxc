/**
 * Fails when `generated/rules.json` and the Rust code list different rules.
 *
 * `laststance_site.yml` runs it before the build. A merge can add rules without new data, and the
 * site would then miss their pages.
 */
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const REPOSITORY = join(import.meta.dirname, "../../..");
const { rules } = JSON.parse(
  readFileSync(join(import.meta.dirname, "../generated/rules.json"), "utf8"),
);
const rust = readFileSync(
  join(REPOSITORY, "crates/oxc_linter/src/generated/rules_enum.rs"),
  "utf8",
);

// `pub use crate::eslint_parity::rules::eslint::no_debugger::NoDebugger as …`
const inRust = new Set(
  [...rust.matchAll(/^pub use crate::((?:eslint_parity::)?rules::\w+::\w+)::/gm)].map(
    ([, path]) => `crates/oxc_linter/src/${path.replaceAll("::", "/")}`,
  ),
);
const inData = new Set(
  rules
    .flatMap(({ source }) => [source.upstream, source.eslintParity])
    .filter(Boolean)
    .map((path) => path.replace(/(\/mod)?\.rs$/, "")),
);

const missing = [...inRust].filter((path) => !inData.has(path));
const removed = [...inData].filter(
  (path) =>
    !inRust.has(path)
    || !(
      existsSync(join(REPOSITORY, `${path}.rs`)) || existsSync(join(REPOSITORY, path, "mod.rs"))
    ),
);
if (inRust.size === 0) throw new Error("no rule in rules_enum.rs, its format changed");
if (missing.length > 0) console.log(`Rules without a page:\n${missing.join("\n")}`);
if (removed.length > 0) console.log(`Pages without a rule:\n${removed.join("\n")}`);
if (missing.length + removed.length > 0) {
  console.log(
    "\nWrite the data again:\n  cargo build -p website_linter -p eslint_parity\n  node tasks/eslint_parity/compare.mjs\n  node tasks/eslint_parity/rule-data.mjs",
  );
  process.exit(1);
}
console.log(`${inRust.size} rules in Rust, and the data has every one.`);
