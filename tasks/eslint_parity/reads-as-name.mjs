/** Finds programs that TypeScript's parser reads in another way than every other parser. */
import * as typescriptParser from "@typescript-eslint/parser";

/** Whether the child under this key is the name of a property or of another module's export. */
const isPropertyName = (node, key) => (key === "property" || key === "key") ? !node.computed : key === "exported" || key === "imported";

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
export function readsAsName(word, code, options) {
  if (!code.includes(word)) return false;
  const names = (node) => {
    if (Array.isArray(node)) return node.some(names);
    if (typeof node?.type !== "string") return false;
    if (node.type === "Identifier" && node.name === word) return true;
    return Object.entries(node).some(([key, child]) => key !== "parent" && !isPropertyName(node, key) && names(child));
  };
  try {
    return names(typescriptParser.parse(code, options));
  } catch {
    // The linter reports the parse error itself
    return false;
  }
}
