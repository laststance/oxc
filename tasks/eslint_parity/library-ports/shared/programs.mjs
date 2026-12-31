/**
 * Programs for the ports that read scopes or trees: the ones of the recorded cases, cut and joined.
 *
 * `library-ports/scope_manager.mjs` and `library-ports/esquery.mjs` call it.
 */
import { readdirSync, readFileSync } from "node:fs";
import { extname, join } from "node:path";

const CASES = join(import.meta.dirname, "../../../../crates/oxc_linter/src/eslint_parity/cases");

let recorded;
/** Every program of the recorded cases of the rules, once, with how to read it. */
export function recordedPrograms() {
  if (recorded) return recorded;
  const found = new Map();
  for (const plugin of ["eslint", "typescript", "import", "react"]) {
    for (const file of readdirSync(join(CASES, plugin)).sort()) {
      for (const line of readFileSync(join(CASES, plugin, file), "utf8").split("\n").filter(Boolean)) {
        const { code, path } = JSON.parse(line);
        const extension = extname(path ?? "");
        const type = [".ts", ".tsx"].includes(extension) ? "ts" : extension === ".cjs" ? "commonjs" : extension === ".js" ? "script" : "module";
        if (code.length < 600) found.set(code, { code, type });
      }
    }
  }
  return (recorded = [...found.values()]);
}

/** A recorded program, often changed so that names meet in new ways. */
export function changedProgram(random) {
  const { pick, chance, below } = random;
  const programs = recordedPrograms();
  let { code, type } = pick(programs);
  if (chance(25)) {
    const other = pick(programs);
    if (other.type === type) code = `${code}\n;${other.code}`;
  }
  if (chance(30)) {
    const names = [...new Set(code.match(/\b[a-zA-Z_$][\w$]*\b/g) ?? [])].filter((name) => !/^(var|let|const|function|class|return|if|else|for|while|new|import|export|from|as|of|in|type|interface|enum|namespace|declare|default|extends|this|super|typeof|async|await|yield)$/.test(name));
    if (names.length > 1) code = code.replace(new RegExp(`\\b${pick(names).replace("$", "\\$")}\\b`, "g"), pick(names));
  }
  if (chance(30)) {
    const body = code;
    code = pick([`function wrap(${pick(["a", "x", ""])}) {\n${body}\n}`, `{\n${body}\n}`, `(function () {\n${body}\n})();`, `"use strict";\n${body}`, `class Wrap { static { ${body}\n} }`, `for (let ${pick(["a", "x", "i"])} of y) {\n${body}\n}`, `switch (${pick(["a", "x"])}) { default: ${body}\n}`, `/* global a, b:writable, Object:off */\n${body}`, `try {} catch (${pick(["a", "x", "e"])}) {\n${body}\n}`, `/* exported a, x, foo */\n${body}`]);
  }
  // Scripts and modules see other scopes
  if (type !== "ts" && chance(20)) type = pick(["script", "module", "commonjs"]);
  if (chance(below(2) * 5)) code = `function outer() {}\n${code}`;
  return { code, type };
}
