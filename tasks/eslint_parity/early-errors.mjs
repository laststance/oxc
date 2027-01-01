/**
 * Checks that Oxlint with `eslintParity` reads the same TypeScript programs as typescript-eslint.
 *
 * `early-errors.jsonl` holds minimal programs for every diagnostic of the parser and the semantic
 * check of Oxc. Each program runs through both linters. `accepted_errors.rs` decides what Oxlint
 * accepts, so a new program that fails here points at that list.
 *
 * Usage: node early-errors.mjs [--rules] [--write-cases]. Build `eslint_parity` first. `--rules`
 * also runs every ported rule and its original on the programs that both read, and needs
 * `eslint_parity_files`. `--write-cases` records what typescript-eslint reads, which the test of
 * `accepted_errors.rs` and its mutation test compare with.
 *
 * It also runs every pair of modifiers in every place that takes one, and every reserved word as
 * every kind of name.
 *
 * It fails if:
 * - one linter reads a program and the other does not, unless the parser of Oxc stops in the middle
 *   of the file, which no setting can change. A combination that Oxc reads without any error is
 *   only counted: no diagnostic is at stake, and `KNOWN-DIFFERENCES.md` names those programs;
 * - a diagnostic of Oxc has no program, so a new version of Oxc shows up;
 * - a program no longer reaches its diagnostic.
 */
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import * as typescriptParser from "@typescript-eslint/parser";
import { Linter } from "eslint";

const ROOT = import.meta.dirname;
const CASES = join(ROOT, "../../crates/oxc_linter/src/eslint_parity/cases/utils/accepted_errors.jsonl");
const RUNNER = join(ROOT, "../../target/debug/eslint_parity");
const DIAGNOSTIC_FILES = ["../../crates/oxc_parser/src/diagnostics.rs", "../../crates/oxc_semantic/src/diagnostics.rs"];

/**
 * Names every diagnostic of a file of Oxc, with a pattern for each of its messages.
 *
 * A diagnostic is a function, or an entry of the `parser_diagnostics!` macro.
 */
function diagnosticsOf(file) {
  const source = readFileSync(join(ROOT, file), "utf8");
  const starts = [...source.matchAll(/^(?:pub (?:const )?fn (\w+)|    (\w+)\([^)]*\) => \{)/gm)];
  return starts.map((start, index) => {
    const body = source.slice(start.index, starts[index + 1]?.index);
    const messages = [...body.matchAll(/(?:OxcDiagnostic::(?:error|warn)|ts_error)\(\s*(?:"\d+",\s*|code,\s*)?(?:format!\(\s*)?r?"((?:[^"\\]|\\[\s\S])*)"/g)];
    const patterns = messages.map(([, text]) => {
      const literal = text.replace(/\\\n\s*/g, "").replace(/\\(["\\])/g, "$1");
      // `{name}` stands for a value, `{{` for a brace
      const parts = literal.split(/(\{\{|\}\}|\{[^{}]*\})/).map((part) => (part === "{{" ? "\\{" : part === "}}" ? "\\}" : /^\{.*\}$/.test(part) ? ".*?" : part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
      return new RegExp(parts.join(""), "s");
    });
    return { name: start[1] ?? start[2], patterns };
  });
}

/**
 * Whether ESLint reads a program with the parser of typescript-eslint, as it does a project's file, or with its
 * own parser in one version of JavaScript.
 */
function originalReads({ code, path, ecmaVersion }) {
  const messages = new Linter({ cwd: "/" }).verify(code, [{
    files: ["**/*.*"],
    languageOptions: ecmaVersion ? { ecmaVersion } : { parser: typescriptParser, parserOptions: { ecmaFeatures: { jsx: path.endsWith("x") } } },
  }], { filename: `/${path}` });
  return !messages.some(({ fatal }) => fatal);
}

const runRunner = (args, inputs) => execFileSync(RUNNER, args, { input: inputs.map((input) => JSON.stringify(input)).join("\n") + "\n", encoding: "utf8", maxBuffer: 1 << 30 }).trim().split("\n").map((line) => JSON.parse(line));

/** The program as written, and once more with an `export`, which makes it a module by its syntax. */
function variantsOf({ code, path = "file.ts", diagnostic }) {
  const plain = { diagnostic, code, path };
  const isModule = /^\s*(?:import\b|export\b)/m.test(code);
  return isModule || path !== "file.ts" ? [plain] : [plain, { ...plain, code: `export {};\n${code}`, added: true }];
}

const MODIFIERS = ["abstract", "accessor", "async", "const", "declare", "default", "export", "in", "out", "override", "private", "protected", "public", "readonly", "static"];
/** Places that can take a modifier, which `%` stands for. The original checks modifiers one by one. */
const MODIFIABLE = [
  "% class C {}", "% function f() {}", "% const x = 1;", "% let x: number;", "% interface I {}", "% type T = 1;", "% enum E {}", "% namespace N {}", "% import a from 'b';",
  "class C { % x; }", "class C { % x = 1; }", "class C { % m() {} }", "class C { % m(); m() {} }", "class C { % get x() { return 1 } }", "class C { % constructor() {} }", "class C { % [k: string]: any }", "class C { % #p; }", "class C { % static {} }",
  "class C { constructor(% a) {} }", "class C { m(% a) {} }", "function f(% a) {}", "interface I { % a: number }", "interface I { % m(): void }", "interface I { % [k: string]: any }",
  "function f<% T>() {}", "class C<% T> {}", "type T<% U> = U;", "const o = { % a: 1 };", "const o = { % m() {} };",
  "declare class C { % m(): void }", "declare class C { % x: number }", "abstract class C { % m(): void; }", "declare namespace N { % const x: number; }", "declare namespace N { % function f(): void; }",
];
const WORDS = ["await", "yield", "let", "static", "implements", "interface", "package", "private", "protected", "public", "eval", "arguments", "enum", "this", "new", "if", "class", "async", "of", "type", "any", "string", "never", "undefined", "constructor"];
/** Places of a name, which `%` stands for. */
const NAMED = [
  "var %;", "let % = 1;", "const % = 1;", "function %() {}", "function f(%) {}", "class % {}", "foo(%);", "% = 1;", "%: x();", "type U = %;", "type % = 1;", "interface % {}", "enum % {}", "namespace % {}", "function f<%>() {}",
  "import % from 'a';", "import { a as % } from 'a';", "x = { % };", "({ % } = x);", "try {} catch (%) {}", "[%] = x;", "x.%;", "function* g() { var %; }", "async function h() { var %; }", "class A { m() { var %; } }", "var f = (%) => 1;", "(function %() {});",
];

/** Every pair of modifiers in every place, and every reserved word as every kind of name. */
function combinations() {
  const groups = [...MODIFIERS, ...MODIFIERS.flatMap((first) => MODIFIERS.filter((second) => second !== first).map((second) => `${first} ${second}`))];
  return [
    ...MODIFIABLE.flatMap((place) => groups.map((modifiers) => ({ code: place.replace("%", modifiers) }))),
    ...NAMED.flatMap((place) => WORDS.map((word) => ({ code: place.replace("%", word) }))),
  ];
}

/** ES2015 alone lets a function with a default value say `"use strict"`. */
const JAVASCRIPT = [
  "function f(a = 1) { 'use strict'; }", "function f({ a }) { 'use strict'; }", "function f(a) { 'use strict'; }",
  "let b; let b;", "function f(a = 1) { 'use strict'; } let b; let b;",
].flatMap((code) => [2015, 2016, 2026].map((ecmaVersion) => ({ code, path: "file.js", ecmaVersion })));

const rows = readFileSync(join(ROOT, "early-errors.jsonl"), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line));
const diagnostics = new Map(DIAGNOSTIC_FILES.flatMap(diagnosticsOf).map((entry) => [entry.name, entry.patterns]));
const failures = [];
const listed = new Set(rows.map((row) => row.diagnostic));
for (const name of diagnostics.keys()) if (!listed.has(name)) failures.push(`no program for the diagnostic \`${name}\``);
for (const name of listed) if (!diagnostics.has(name)) failures.push(`\`${name}\` is no diagnostic of Oxc anymore`);

const programs = [...rows.filter((row) => row.code !== undefined), ...combinations()].flatMap(variantsOf);
const parsed = runRunner(["--parse-errors"], programs);
const linted = runRunner([], programs.map(({ code, path }) => ({ plugin: "eslint", rule: "no-debugger", code, options: [], path, cwd: "/", eslint_parity: true })));

const accepted = [];
const cases = [];
const stops = [];
let refused = 0;
let lenient = 0;
programs.forEach((program, index) => {
  const { diagnostic, code, path, added } = program;
  const { stopped, messages } = parsed[index];
  const shown = `${diagnostic ?? "combination"} ${path} ${JSON.stringify(code)}`;
  const patterns = diagnostics.get(diagnostic) ?? [];
  if (diagnostic && !added && patterns.length > 0 && !patterns.some((pattern) => messages.some((message) => pattern.test(message)))) {
    failures.push(`does not reach its diagnostic: ${shown}, Oxc says ${JSON.stringify(messages)}`);
  }
  const original = originalReads(program);
  const oxlint = linted[index].fatal === undefined;
  // `accepted_errors.rs` only decides about a program with an error that the parser read to the end.
  // The copy with an `export` adds nothing to that
  if (messages.length > 0 && !stopped && !added && original === oxlint) cases.push({ input: { code, path }, want: original ? "read\n" : "refused\n" });
  if (linted[index].panic !== undefined) failures.push(`panic: ${shown}: ${linted[index].panic}`);
  else if (original && oxlint) accepted.push(program);
  else if (!original && !oxlint) refused += 1;
  else if (original && stopped) stops.push({ ...program, fatal: linted[index].fatal });
  else if (original) failures.push(`only typescript-eslint reads: ${shown}, Oxlint says ${linted[index].fatal}`);
  // Oxc has no error that `eslintParity` could keep or accept here
  else if (!diagnostic && messages.length === 0) lenient += 1;
  else failures.push(`only Oxlint reads: ${shown}, Oxc says ${JSON.stringify(messages)}`);
});

// `--rules` leaves these out, because each needs its own version
const lintedJavaScript = runRunner([], JAVASCRIPT.map(({ ecmaVersion, ...program }) => ({ plugin: "eslint", rule: "no-debugger", ...program, options: [], settings: { languageOptions: { ecmaVersion } }, cwd: "/", eslint_parity: true })));
JAVASCRIPT.forEach((program, index) => {
  const original = originalReads(program);
  if (original === (lintedJavaScript[index].fatal === undefined)) cases.push({ input: program, want: original ? "read\n" : "refused\n" });
  else failures.push(`only ${original ? "ESLint" : "Oxlint"} reads: ${JSON.stringify(program)}`);
});

console.log(`${diagnostics.size} diagnostics, ${programs.length} programs: both read ${accepted.length}, both refuse ${refused}, the parser of Oxc stops in ${stops.length}, Oxc reads without an error what the original refuses in ${lenient}`);
for (const { code, path, fatal } of stops.filter(({ added, diagnostic }) => !added && diagnostic)) console.log(`  stops: ${path} ${JSON.stringify(code)}: ${fatal}`);
for (const failure of failures) console.log(failure);
console.log(`failures: ${failures.length}`);
if (process.argv.includes("--write-cases") && failures.length === 0) {
  const lines = new Set(cases.map((testCase) => JSON.stringify(testCase)));
  writeFileSync(CASES, `${[...lines].join("\n")}\n`);
  console.log(`wrote ${lines.size} cases`);
}

if (process.argv.includes("--rules")) {
  // Each program is a file, as `compare-targets.mjs` reads a repository
  const folder = mkdtempSync(join(tmpdir(), "early-errors-"));
  accepted.forEach(({ code, path }, index) => writeFileSync(join(folder, `${index}-${path}`), code));
  execFileSync("git", ["init", "-q", folder]);
  writeFileSync(join(ROOT, "out/early-errors-programs.json"), JSON.stringify(accepted));
  const run = spawnSync("node", [join(ROOT, "compare-targets.mjs"), "--folder", folder], { stdio: "inherit" });
  if (run.status !== 0) process.exit(1);
}
process.exit(failures.length === 0 ? 0 : 1);
