/**
 * What `eslint-plugin-import-x` reads from a JavaScript file with its lexer, in the words of
 * `port_cases/broken_module.rs`.
 *
 * It uses `es-module-lexer`, which goes on where a parser finds a syntax error. `library-ports.mjs`
 * calls it. An import without a path, such as `import a from ;`, is only in the kept cases: next to a
 * second mistake in the same file, the port can read more than the lexer.
 */
import { createRequire } from "node:module";
import { join } from "node:path";

const { lexModule } = createRequire(join(import.meta.dirname, "../node_modules/eslint-plugin-import-x/package.json"))("./lib/core/module-lexer.js");

export function want({ code }) {
  const lexed = lexModule(code, "file.js");
  if (lexed === null) return "refused\n";
  if (lexed.format === "script") return "";
  const lines = code.split("\n");
  const quoted = new Map();
  const edges = lexed.imports.map(({ specifier, loc: { start }, dynamic, starReexport }) => {
    const at = lines.slice(0, start.line - 1).reduce((sum, line) => sum + Buffer.byteLength(line) + 1, 0) + Buffer.byteLength(lines[start.line - 1].slice(0, start.column));
    const text = `${lines[start.line - 1][start.column]}${specifier}${lines[start.line - 1][start.column]}`;
    quoted.set(specifier, text);
    return { at, line: `${dynamic ? "dynamic" : starReexport ? "star" : "import"} ${text} at ${at}` };
  });
  const from = (specifier) => quoted.get(specifier);
  return [
    ...edges.sort((a, b) => a.at - b.at).map(({ line }) => line),
    ...[
      ...lexed.ownExports.map((name) => `own ${name}`),
      ...lexed.reexports.map(({ exported, local, specifier }) => `${exported} is ${local} from ${from(specifier)}`),
      ...lexed.namespaceExports.map(({ exported, specifier }) => `namespace ${exported} from ${from(specifier)}`),
    ].sort(),
  ].map((line) => `${line}\n`).join("");
}

export const seeds = () => [];

const NAMES = ["a", "b", "c", "$d", "_e", "f1", "é", "of", "from", "get"];
const PATHS = ["'./x'", "\"./y\"", "'z'", "'./é'"];
const VALUES = ["1", "'a'", "`t${a}`", "`export const no = 1`", "/re[/]g/g", "a / b / c", "() => { return 1 }", "{ a: 1, b }", "[1, [2]]", "function () { return { a: 1 } }", "import('./dyn')", "import(a)", "import(`./t`)", "(1, 2)", "a ? b : c", "'export { no }'", "class { a() {} }", "async () => { await import(\"./dyn2\") }", "a.import", "a.export", "{ import: 1, export: 2 }", "new A()", "typeof a"];
// Flow types, and code that somebody is still writing
const AFTER_NAME = [": ?string", ": {| a: b |}", ": Array<{ a: number }>", ": number", " a b", " +", ": typeof a", "?: a"];
const AFTER_VALUE = [";", " 1 2", "=", " +", ")", "(", "}", " @@", " = 1 +", ": number = 1", " = (a: any)", " a b", "]"];
const COMMENTS = ["// export const no = 1", "/* export { no } */", "// it's", "/* ' */", "/** @type {a} */", "// re-export", "// export it"];

export function generate({ pick, chance, some }) {
  const name = () => pick(NAMES);
  const names = () => [...new Set(some(3, name, 1))];
  const list = () => names().map((it) => `${it}${chance(30) ? ` as ${name()}` : ""}`).join(", ");
  const value = () => pick(VALUES);
  const typed = () => (chance(25) ? pick(AFTER_NAME) : "");
  const broken = () => (chance(20) ? pick(AFTER_VALUE) : "");
  const statement = () => pick([
    () => `export ${pick(["const", "let", "var"])} ${names().map((it) => `${it}${typed()} = ${value()}`).join(", ")}${broken()}`,
    () => `export ${pick(["const", "let"])} { ${names().map((it) => `${it}${chance(20) ? `: ${name()}` : chance(20) ? " = 1" : ""}`).join(", ")} } = ${value()}${broken()}`,
    () => `export const [${names().join(", ")}] = ${value()}${broken()}`,
    () => `export ${pick(["function", "async function", "function*"])} ${name()}(${chance(40) ? `a${typed()}` : ""}) { ${body()} }`,
    () => `export class ${name()}${chance(30) ? " extends A" : ""} { ${chance(40) ? `a${typed()}; b() { ${body()} }` : ""} }`,
    () => `export default ${pick([value, () => "function named() {}", () => "class Named {}", () => "function () {}", () => "class extends A {}", name])()}${broken()}`,
    () => `export { ${list()}${chance(20) ? ", n1, n2 as n3" : ""} }`,
    () => `export { ${list()} } from ${pick(PATHS)}`,
    () => `export * from ${pick(PATHS)}`,
    () => `export * as ${name()} from ${pick(PATHS)}`,
    () => `import ${pick([name, () => `{ ${list()} }`, () => `* as ${pick(["n1", "n2"])}`, () => `${name()}, { ${list()} }`])()} from ${pick(PATHS)}`,
    () => `import ${pick(PATHS)}`,
    () => `const ${name()}${typed()} = ${value()}${broken()}`,
    () => `export ${pick(["const", "let", "var"])}${pick([" = 1", ": number = 1"])}`,
    () => `if (a) { ${body()} } else ${value()}${broken()}`,
    () => `function ${name()}(a${typed()}) { ${body()} }`,
    () => pick(COMMENTS),
    // The lexer reads these in another way at the start of a line
    () => `${pick(VALUES.filter((it) => !/^(?:\/|typeof|\{)/.test(it)))}${broken()}`,
    ...(chance(10) ? [() => pick(["export type T = 1", "export enum E { a }", "export interface I {}", "import type { T } from './x'", "export const enum F { a }", "export a from './x'", "export default from './x'", "export { type T } from './x'", "export abstract class G {}", "import.meta.url", "import { typeof as t } from './x'"])] : []),
  ])();
  const body = () => some(2, () => `${pick([value, () => `return ${value()}`, () => `const x = ${value()}`, () => `a${broken()}`])()};`).join(" ");
  return { code: some(5, statement, 1).join(pick(["\n", "\n", ";\n", "\n\n", "; "])) + pick(["\n", ""]) };
}
