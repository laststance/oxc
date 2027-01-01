/** Finds programs in which the parser of an original reads a word as a name, and Oxc does not. */
import { createRequire } from "node:module";
import * as typescriptParser from "@typescript-eslint/parser";

/** ESLint's own parser, in the version that ESLint uses. */
const espree = createRequire(createRequire(import.meta.url).resolve("eslint"))("espree");

/** Whether the child under this key is the name of a property or of another module's export. */
const isPropertyName = (node, key) => (key === "property" || key === "key") ? !node.computed : key === "exported" || key === "imported";

/**
 * Whether a tree has a node that fits. It does not look at the names of properties.
 *
 * @param node - A node, or a list of nodes.
 * @param fits - Gets each node.
 */
function someNode(node, fits) {
  if (Array.isArray(node)) return node.some((child) => someNode(child, fits));
  if (typeof node?.type !== "string") return false;
  return fits(node) || Object.entries(node).some(([key, child]) => key !== "parent" && !isPropertyName(node, key) && someNode(child, fits));
}

/** Like `someNode` for the tree that `parse` makes, and `false` for a program that it refuses. */
function someNodeOf(parse, fits) {
  try {
    return someNode(parse(), fits);
  } catch {
    // The linter reports the parse error itself
    return false;
  }
}

/**
 * Whether TypeScript's parser read `await` or `yield` as the name of a variable.
 *
 * `lint-original.mjs` asks it for `await`. The library port `code_path` asks it for `yield`, which that
 * parser takes for a name in the parameters of an arrow function, as in `([a = (yield* b)]) => a`. JavaScript
 * has no `yield` there, and Oxc keeps reading it as one.
 *
 * @param word - `await` or `yield`.
 * @param options - Options of the parser.
 */
export const readsAsName = (word, code, options) =>
  code.includes(word) && someNodeOf(() => typescriptParser.parse(code, options), (node) => node.type === "Identifier" && node.name === word);

/**
 * Whether espree reads `let` as a name where Oxc reads a declaration, as in `let [a] = b`.
 *
 * With an `ecmaVersion` below 6, that program writes to a member of a variable called `let`. Oxc always reads the
 * newest JavaScript. If espree refuses the program in the old version, TypeScript's parser reads it, and that one
 * sees the declaration too.
 */
function readsLetAsName(code, { ecmaVersion, sourceType, globalReturn, parser }, jsx) {
  if (parser || !(ecmaVersion < 6) || !code.includes("let")) return false;
  const parseAs = (version) => espree.parse(code, { ecmaVersion: version, sourceType, ecmaFeatures: { jsx, globalReturn } });
  const isProgram = (node) => node.type === "Program";
  return someNodeOf(() => parseAs(ecmaVersion), isProgram) && someNodeOf(() => parseAs("latest"), (node) => node.type === "VariableDeclaration" && node.kind === "let");
}

/** These have no place for a `this` parameter in the tree of Oxc. Functions and methods have one. */
const LOSES_THIS = new Set(["ArrowFunctionExpression", "TSConstructorType", "TSConstructSignatureDeclaration"]);

/** Whether TypeScript's parser reads `this` as a parameter that the tree of Oxc loses, as in `(this: T) => 1`. */
const losesThisParameter = (code, sourceType, jsx) =>
  /\bthis\b/.test(code) && someNodeOf(() => typescriptParser.parse(code, { sourceType, ecmaFeatures: { jsx } }), (node) => LOSES_THIS.has(node.type) && node.params[0]?.name === "this");

/**
 * Whether TypeScript's parser drops what a type parameter extends, as in `<T extends delete[]>`.
 *
 * It reads an expression there, which its tree has no place for. Oxc reads a type with the name `delete`.
 * `differsByParser` asks it, and the library port `scope_manager` for its own programs.
 */
export const losesConstraint = (code, options) =>
  /\bextends\s+(?:delete|super)\b/.test(code) &&
  someNodeOf(() => typescriptParser.parse(code, { ...options, range: true }), (node) => node.type === "TSTypeParameter" && !node.constraint && /\bextends\b/.test(code.slice(...node.range)));

/** The nodes in which a list such as `<T>` stands behind an expression or a JSX name. */
const TAKES_TYPE_ARGUMENTS = new Set(["CallExpression", "NewExpression", "TaggedTemplateExpression", "TSInstantiationExpression", "JSXOpeningElement"]);

/**
 * Whether TypeScript's parser reads two comparisons where the case runner reads type arguments, as in `f<T>(x)`.
 *
 * It does so in a `.js` or `.jsx` file. Oxlint does too, but the runner reads such a file as TypeScript if the
 * original needed the TypeScript parser for it.
 */
function readsComparisons(code, { parser, sourceType, globalReturn }, filename) {
  if (!/\.[cm]?jsx?$/.test(filename) || !code.includes("<")) return false;
  // ESLint's own parser comes first if the case names none
  if (!parser && someNodeOf(() => espree.parse(code, { ecmaVersion: "latest", sourceType, ecmaFeatures: { jsx: true, globalReturn } }), ({ type }) => type === "Program")) return false;
  return someNodeOf(() => typescriptParser.parse(code, { sourceType, ecmaFeatures: { jsx: true } }), (node) => TAKES_TYPE_ARGUMENTS.has(node.type) && node.typeArguments !== undefined);
}

/**
 * Whether a program differs because of its parser, for a cause that `KNOWN-DIFFERENCES.md` accepts.
 *
 * `oracle-server.mjs` and `kill-mutants.mjs` ask it for generated programs, which they leave out then.
 * `lint-original.mjs` does not ask, because recorded cases with such code stay, and most of them are equal.
 *
 * @param testCase - A case as `lintWithOriginal` reads it.
 */
export function differsByParser({ code, filename = "", language }) {
  const jsx = language.jsx ?? (language.parser || /\.[cm]?tsx?$/.test(filename) ? /x$/.test(filename) : true);
  return readsLetAsName(code, language, jsx) || losesThisParameter(code, language.sourceType, jsx) || losesConstraint(code, { sourceType: language.sourceType, ecmaFeatures: { jsx } }) || readsComparisons(code, language, filename);
}
