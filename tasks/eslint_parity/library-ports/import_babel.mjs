/**
 * What the import plugins find in a file that Babel reads, in the words of `port_cases/import_file.rs`.
 *
 * The files hold what Babel reads beyond JavaScript: `export a from "b"` and the types of Flow.
 * `library-ports.mjs` calls this.
 */
import { parseForESLint } from "@babel/eslint-parser";
import { BABEL_OPTIONS, want as wantOfFiles } from "./import_file.mjs";

// The plugins write each error of a parser to the terminal
console.warn = console.error = () => {};

/** Oxc lets a file with types export a name twice, as the overloads of a function do. */
function exportsTwice(text) {
  try {
    parseForESLint(text, BABEL_OPTIONS);
  } catch (error) {
    return /already been (declared|exported)|Only one default export/.test(error.message);
  }
  return false;
}

/**
 * Whether the lexer of `eslint-plugin-import-x` takes a comment for code. To it, `/b>; /` in `</b>; /* export a *\/` is a
 * regular expression, and it then reads `export a` as the start of `export async function`.
 */
const readsComment = (text) => /<\/[^]*\/\*[^]*\bexport\b/.test(text);

export const want = (input) => {
  const text = input.runs[0]["b.js"];
  return exportsTwice(text) || readsComment(text) ? undefined : wantOfFiles(input);
};

const NAMES = ["a", "b", "c", "T", "U", "opaque", "type"];
const BARREL = { "avoid-importing-barrel-files": [{ amountOfExportsToConsiderModuleAsBarrel: 0, maxModuleGraphSizeAllowed: 0 }] };
/** Programs that ask for a name of the file, for its default export, for types next to values, and for the size. */
const PROGRAMS = [
  ...["import", "import-x"].flatMap((plugin) => [
    { plugin, rule: "named", code: `import { ${NAMES.join(", ")} } from './b.js';` },
    { plugin, rule: "default", code: "import it from './b.js';" },
    { plugin, rule: "namespace", code: "import * as it from './b.js';\nit.a; it.b.x; it.c.x; it.T;" },
    { plugin, rule: "export", code: `export * from './b.js';\n${NAMES.map((name) => `export const ${name} = 1;`).join("\n")}` },
    { plugin, rule: "export", code: `export * from './b.js';\n${NAMES.slice(0, 5).map((name) => `export type ${name} = 1;`).join("\n")}`, path: "a.ts" },
    { plugin, rule: "no-cycle", code: "import './b.js';", others: { "c.js": "import './a.js'; export default 1; export const c = 1;" } },
  ]),
  { plugin: "import-x", rule: "avoid-importing-barrel-files", code: "import './b.js';" },
];
const OTHERS = { "c.js": "export default 1; export const c = 1; export class K {}" };

/** @param hasBabel - Without it, `eslint-plugin-import-x` still looks for `export a from "b"` in the text. */
const inputOf = ({ plugin, rule, code, path = "a.js", others = OTHERS }, text, hasBabel = true) => ({
  plugin, rule, options: BARREL[rule] ?? [], settings: hasBabel ? { [`${plugin}/parsers`]: { "@babel/eslint-parser": [".js"] } } : {}, path, code, runs: [{ ...others, "b.js": text }],
});

/** Statements of Babel, with the signs that the port looks at in many places. */
const STATEMENTS = [
  // `export a from "b"`
  "export a from './c.js';", "export a from\"./c.js\"", "export  a  from  './c.js';", "export/**/a/**/from/**/'./c.js';", "export // b\n a // c\n from './c.js';", "export\ta\tfrom './c.js'", "/* export a from */",
  "export a, { c } from './c.js';", "export a,{c as b} from './c.js';", "export a /* b */ , /* c */ { c } from './c.js';", "export from from './c.js';", "export é from './c.js';", "export a from './none.js';",
  "const x = 'export a from \"b\"';", "const reexport = 1;", "const x = { export: 1 }.export;", "export { c as from } from './c.js';", "export { c } from './c.js';", "export { none as b } from './c.js';", "export const a = 1;", "export default class b {}", "export * from './c.js';",
  "  export a from './c.js';", "export const b = 1; export a from './c.js';", "export const b = 1; /*\nexport a from './c.js' */", "/*\n\texport a\nfrom\n\"./c.js\" */ export const b = 1;", "/*\nexport a, from './c.js' */ export const b = 1;", "/*\nexport a from */ export const b = 1;", "/*\nexport default from './c.js' */", "/* ;export type T */", "/*\nexport it */", "import('./c.js');",
  // The lexer of `eslint-plugin-import-x` accepts the `return`, and its parser does not
  "/*\nexport a from './c.js' */ export const b = 1; return;", "export const b = 1;\nreturn;", "/* export a from './c.js' */ export const b = 1; return;", "export a from './c.js' // ;\nexport const b = 1;\nreturn;",
  // Words that hold another one
  "export a from './c.js'; import * as itypeof from './c.js'; import * as typeofi from './c.js'; export { itypeof as b, typeofi as c };",
  // `import typeof`
  "import typeof K from './c.js';", "import typeof { K } from './c.js';", "import typeof * as N from './c.js';", "import { typeof K } from './c.js';", "import { typeof K as L, typeof c } from './c.js';", "import type { K } from './c.js';", "import './c.js'; const x = typeof 1;", "const y = () => import('./c.js'); typeof y;",
  // `opaque type`
  "export opaque type T = string;", "export opaque type T: string = string;", "export /* a */ opaque /* b */ type T /* c */ : string = string;", "opaque type T = string;", "opaque type T: string = string; export type U = T;",
  "export opaque type T: { a: 1, b: [2] } = { a: 1, b: [2] };", "export opaque type T: (a: 1) => 2 = (a: 1) => 2;", "export opaque type T: Array<Array<1>> = [1];", "export opaque type T<A>: A = A;", "export opaque type T<A = 1>: A = A;",
  "export opaque type T: { a: () => 1 } = { a: () => 1 };", "export opaque type T = { a: 1 };", "export opaque type T = 1; export const b: 1 = 1;", "export opaque type T = string\nexport const c: number = 1", "declare opaque type T;", "declare opaque type T: string;\nexport const c = 1;",
  "export opaque type T: string = string, U = 1;", "export const b = 1;opaque type LongNameOfType: string = string;", "export opaque type T<A = { a: 1 }>: A = A;", "export opaque type T: { a: 1; b: 2 } = { a: 1; b: 2 };", "export opaque type T = string; export { T as b };", "type T = 1; type U = 2; export { c } from './c.js';", "const a = 1, b = 2; export { c } from './c.js';", "const opaque = 1; export { opaque };", "export const opaque: 1 = 1, type: 2 = 2;", "const opaque = { type: 1 }, b: 1 = opaque.type;",
  // Types that TypeScript also has, or that it reads in spite of an error
  "export type T = 1;", "export type T = {| a: 1 |};", "export type T = {| a: {| b: 2 |} |};", "export type T = ?string;", "export interface U { a: 1 }", "export const a = (b: any) => 1;", "export function a(b: ?string): ?{| c: 1 |} {}",
  "type T = 1; export type { T };", "export type { K } from './c.js';", "export const a = b | c, c = {}, b = 1;", "export const a = {}|{};", "// @flow\nexport type T = 1;", "/* @flow strict */ export const a: 1 = 1;", "export const a = <b>1</b>;", "return;", "export const = 1;",
];

export const seeds = () => PROGRAMS.flatMap((program) => STATEMENTS.flatMap((text) => [inputOf(program, text), inputOf(program, text, false)]));

export const generate = ({ pick, some, chance }) => inputOf(pick(PROGRAMS), some(3, () => pick(STATEMENTS), 1).join(pick(["\n", " ", "\n\n"])), chance(70));
