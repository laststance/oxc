/**
 * Which name `eslint-plugin-import-x` finds for a default export in the text of a file, in the words of
 * `port_cases/import_default_name.rs`.
 *
 * `library-ports.mjs` calls it.
 */
import { createRequire } from "node:module";
import { join } from "node:path";

const { lexModule } = createRequire(join(import.meta.dirname, "../node_modules/eslint-plugin-import-x/package.json"))("./lib/core/module-lexer.js");

export function want({ expression }) {
  const lexed = lexModule(`export default ${expression}`, "file.js");
  // `export { a as default }` and `function a() {}` take their name from the lexer
  if (lexed?.format !== "module" || /^(?:async|function|class)\b/.test(expression)) return undefined;
  return `${lexed.defaultExportSourceName?.name ?? "no name"}\n`;
}

export const seeds = () => [];

const NAMES = ["Foo", "foo", "$a", "_b", "Café", "new", "await", "this", "typeof", "true", "a1", "x"];
const VALUES = ["1", "'a'", "\"b, c\"", "`t`", "`${a}`", "/r/", "a / b", "() => {}", "{ a: 1 }", "[1, 2]", "function () {}", "'it\\'s'", "'(' ", "// c\n1", "/* ) */ 1", "f(1, 2)", "a.b"];

export function generate(random) {
  const { pick, chance, some } = random;
  const blank = () => pick(["", "", "", " ", "\n", " /* c */ ", " // c\n", "/* ( */"]);
  const name = () => pick(NAMES);
  const callee = () => `${name()}${chance(30) ? `${pick([".", " . "])}${name()}` : ""}`;
  const expression = (depth) => {
    if (depth <= 0) return chance(75) ? name() : pick(VALUES);
    const inner = expression(depth - 1);
    const more = () => some(2, () => `,${blank()}${chance(50) ? pick(VALUES) : name()}`).join("");
    return pick([
      () => `${callee()}(${blank()}${inner}${blank()}${more()}${blank()})`,
      () => `${callee()}(${blank()}${inner}${blank()}${more()}${blank()})`,
      () => `(${blank()}${inner}${blank()})`,
      () => `${callee()}(${name()}${more()})(${blank()}${inner}${more()})`,
      () => `(${name()}${more()})`,
      () => `(${name()} = ${inner}${more()})`,
      () => `((${name()} = ${inner}))`,
      () => `${name()}${blank()}=${blank()}${inner}`,
      () => `(${inner}) => {}`,
      () => inner,
    ])();
  };
  const end = pick(["", "", ";", "\n", "\nconst a = 1", ".b", "()", " + 1", " in a", " instanceof A", "\ninstanceof A", " ? a : b", "[0]", "`t`", ", b", " == 1", " => 1", "\\u0041", "/ 2", " /* c */", " // c", ")", "\n(1)", " = 1", "?.a", "!"]);
  const long = chance(3) ? `(${" ".repeat(random.below(3) + 509)}Foo)` : undefined;
  return { expression: `${blank()}${long ?? expression(random.below(4))}${end}`.trimStart() };
}
