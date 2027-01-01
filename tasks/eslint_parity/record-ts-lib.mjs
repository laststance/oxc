/**
 * Writes `utils/ts_lib/names.txt`: the names that each `lib` of TypeScript declares, as `@typescript-eslint/scope-manager`
 * lists them.
 *
 * Usage: node record-ts-lib.mjs. Run it again after a change to the version of `@typescript-eslint/parser`.
 *
 * Each line is `lib|libs that it takes in|names|…`, with the names that are a type and a value, only a type, and only a
 * value.
 */
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

const fromParser = createRequire(createRequire(import.meta.url).resolve("@typescript-eslint/parser/package.json"));
const { lib } = fromParser(join(fromParser.resolve("@typescript-eslint/scope-manager/package.json"), "../dist/lib/index.js"));
const nameOf = new Map([...lib].map(([name, definition]) => [definition, name]));

const lines = [...lib].map(([name, { libs, variables }]) => {
  const names = (isType, isValue) => variables.filter(([, it]) => it.isTypeVariable === isType && it.isValueVariable === isValue).map(([it]) => it).join(" ");
  return [name, libs.map((it) => nameOf.get(it)).join(" "), names(true, true), names(true, false), names(false, true)].join("|");
});
writeFileSync(join(import.meta.dirname, "../../crates/oxc_linter/src/eslint_parity/utils/ts_lib/names.txt"), `${lines.join("\n")}\n`);
