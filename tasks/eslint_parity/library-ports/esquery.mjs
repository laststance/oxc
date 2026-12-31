/**
 * The nodes that ESLint calls listeners with selectors for, in the words of
 * `port_cases/esquery.rs`. ESLint reads the selectors with `esquery`.
 *
 * `library-ports.mjs` calls it.
 */
import * as typescriptParser from "@typescript-eslint/parser";
import { Linter } from "eslint";
import * as espree from "espree";
import { changedProgram } from "./shared/programs.mjs";

const linter = new Linter();
const FILES = { script: "file.js", module: "file.mjs", commonjs: "file.cjs", jsx: "file.jsx", ts: "file.ts", tsx: "file.tsx" };

export function want({ code, type, selectors }) {
  const found = [];
  let ran = false;
  const rule = {
    create() {
      ran = true;
      const listeners = {};
      selectors.forEach((selector, index) => {
        listeners[selector] = (node) => found.push(`${index} ${node.type}@${node.type === "Program" ? "" : `${node.range[0]}-${node.range[1]}`}`);
      });
      return listeners;
    },
  };
  const languageOptions = {
    sourceType: type.endsWith("s") || type.endsWith("sx") ? "module" : type,
    ...(type.endsWith("sx") && { parserOptions: { ecmaFeatures: { jsx: true } } }),
    ...(type.startsWith("ts") && { parser: typescriptParser }),
  };
  let messages;
  try {
    messages = linter.verify(code, { files: ["**/*.{js,mjs,cjs,jsx,ts,tsx}"], plugins: { p: { rules: { select: rule } } }, rules: { "p/select": "error" }, languageOptions }, { filename: FILES[type] });
  } catch (error) {
    // The position that `esquery` gives is where its grammar got furthest, which the port leaves out
    const syntax = /Syntax error in selector "(.*)" at position \d+/s.exec(error.message);
    if (syntax) return `syntax error in ${selectors.findIndex((selector) => selector.replace(/:exit$/, "") === syntax[1].replace(/:exit$/, ""))}`;
    const unknown = /Unknown class name: ([^\n]*)/.exec(error.message);
    if (unknown) return `unknown class ${unknown[1]}`;
    return undefined;
  }
  if (messages.some((message) => message.fatal)) return undefined;
  // Comments of the program can give warnings of their own
  if (!ran) throw new Error(`ESLint did not run the rule: ${messages[0]?.message}`);
  return found.map((line) => `${line}\n`).join("");
}

/** Selectors that ask every one of the first `count` items of a list for a value. */
const eachOf = (list, count, value) => Array.from({ length: count }, (_, at) => `[${list}.${at}.value=${JSON.stringify(value)}]`);

export const seeds = () => [
  { code: "#!/bin/a\na; // b", type: "module", selectors: ["[comments.0.type=Shebang]", ...eachOf("comments", 2, "/bin/a"), ...eachOf("comments", 2, " b")] },
  ...["jsx", "tsx"].flatMap((type) => ["&lt;", "<"].map((value) => ({ code: `<a b="&lt;" c='&lt;'>&lt;{d}&lt;</a>;`, type, selectors: eachOf("tokens", 20, value) }))),
  { code: "&lt;", type: "jsx", selectors: eachOf("tokens", 3, "<") },
];

/** The types, fields and texts that a program has, so that selectors find something. */
function vocabulary({ code, type }) {
  const types = new Set(["Identifier", "Literal", "Program", "Property", "CallExpression"]);
  const fields = new Set(["name", "value", "type", "body", "kind", "operator"]);
  const values = new Set(["a", "1", "null", "true"]);
  let tree;
  try {
    tree = type === "ts" ? typescriptParser.parse(code) : espree.parse(code, { ecmaVersion: "latest", sourceType: type === "ts" ? "module" : type });
  } catch {
    return { types: [...types], fields: [...fields], values: [...values], paths: ["name"] };
  }
  const paths = new Set(["name", "callee.name", "body.length", "body.0.type", "arguments.length", "regex.pattern", "regex.flags", "key.name", "left.type", "value.raw", "parent.type", "range.0", "loc.start.line", "loc.end.column", "comments.length", "comments.0.type", "comments.0.value", "comments.1.range.0", "tokens.length", "tokens.0.type", "tokens.1.value", "tokens.2.loc.start.column", "tokens.3.end"]);
  const visit = (node) => {
    types.add(node.type);
    for (const [field, value] of Object.entries(node)) {
      if (field === "parent" || field === "range" || field === "loc") continue;
      fields.add(field);
      if (Array.isArray(value)) value.forEach((item) => item?.type && visit(item));
      else if (value && typeof value === "object") {
        if (value.type) {
          paths.add(`${field}.type`);
          paths.add(field);
          visit(value);
        }
      } else if (["string", "number", "boolean"].includes(typeof value) || value === null) {
        if (String(value).length < 12) values.add(String(value));
      }
    }
  };
  visit(tree);
  return { types: [...types], fields: [...fields], values: [...values], paths: [...paths] };
}

function selector(random, words, depth) {
  const { pick, chance, some } = random;
  const { types, fields, values, paths } = words;
  const name = () => (chance(8) ? pick(types).toLowerCase() : pick(types));
  const path = () => (chance(55) ? pick(fields) : pick(paths));
  const text = (value) => pick([`"${value.replaceAll(/["\\\n]/g, "")}"`, `'${value.replaceAll(/['\\\n]/g, "")}'`, /^[\w$]+$/.test(value) ? value : `"a"`]);
  const attribute = () => {
    const spaces = () => (chance(15) ? " " : "");
    const operator = pick(["=", "!=", "=", "!=", "<", "<=", ">", ">="]);
    const value = pick([
      () => text(pick(values)),
      () => pick(["0", "1", "2", "1.5", ".5", "10"]),
      () => `/${pick(["a", "^a", "a$", ".", "[A-Z]", "\\/", "^.{2}$", "I", "\\u0061", "\\w+"])}/${pick(["", "i", "u", "s", "m", "g", "y", "iu"])}`,
      () => `type(${pick(["string", "number", "boolean", "object", "undefined", "function", "symbol", "bigint"])})`,
      () => text(`${pick(["a", "b\\\"", "a\\\\n", "a\\\\t", "\\\\x"])}`),
    ])();
    return pick([`[${spaces()}${path()}${spaces()}]`, `[${path()}${spaces()}${operator}${spaces()}${value}${spaces()}]`, `[${path()}${operator}${value}]`]);
  };
  const atom = () => {
    const choices = [name, name, name, () => "*", attribute, attribute, () => `.${path()}`, () => `#${name()}`, () => pick([":first-child", ":last-child", ":nth-child(1)", ":nth-child(2)", ":nth-last-child(1)", ":nth-last-child(2)", ":nth-child( 3 )"]), () => pick([":statement", ":expression", ":declaration", ":pattern", ":function", ":Statement", ":EXPRESSION"])];
    if (depth > 0) {
      const inner = () => some(2, () => selector(random, words, depth - 1), 1).join(pick([",", ", "]));
      choices.push(() => `:not(${inner()})`, () => `:matches(${inner()})`, () => `:is(${inner()})`, () => `:has(${some(2, () => `${chance(40) ? pick(["> ", "~ ", "+ ", ">"]) : ""}${selector(random, words, depth - 1)}`, 1).join(", ")})`);
    }
    return pick(choices)();
  };
  const sequence = () => `${chance(6) ? "!" : ""}${some(chance(75) ? 1 : 3, atom, 1).join("")}`;
  let result = sequence();
  if (depth > 0) for (let count = chance(60) ? 0 : random.below(3); count > 0; count--) result += `${pick([" ", " > ", " ~ ", " + ", ">", "~", "+", "  "])}${sequence()}`;
  return result;
}

export function generate(random) {
  const { chance, some, pick, below } = random;
  const program = changedProgram(random);
  const words = vocabulary(program);
  const selectors = some(chance(60) ? 1 : 4, () => {
    let text = selector(random, words, 2);
    if (chance(10)) text += ", " + selector(random, words, 1);
    if (chance(12)) text += ":exit";
    // Broken text reaches the errors
    if (chance(4)) {
      const at = below(text.length);
      text = chance(50) ? text.slice(0, at) + text.slice(at + 1) : text.slice(0, at) + pick([" ", "[", "]", "(", ")", ":", ".", ",", ">", "=", "!", "\"", "/"]) + text.slice(at);
    }
    return text;
  }, 1);
  return { ...program, selectors };
}
