/**
 * The values that the parsers of the originals give strings and JSX text, in the words of
 * `port_cases/js_text.rs`: `espree` reads JavaScript, `typescript-estree` TypeScript.
 *
 * `library-ports.mjs` calls it.
 */
import * as typescriptParser from "@typescript-eslint/parser";
import * as espree from "espree";

const units = (text) => Array.from({ length: text.length }, (_, at) => text.charCodeAt(at).toString(16)).join(",");

export function want({ code, type }) {
  let tree;
  try {
    tree = type === "tsx" ? typescriptParser.parse(code, { jsx: true, range: true }) : espree.parse(code, { ecmaVersion: "latest", sourceType: "module", range: true, ecmaFeatures: { jsx: true } });
  } catch {
    return undefined;
  }
  const found = [];
  const visit = (node) => {
    if ((node.type === "Literal" && typeof node.value === "string") || node.type === "JSXText") found.push(node);
    for (const [field, value] of Object.entries(node)) {
      // The TypeScript parser hangs its tokens on the tree, which have types too
      if (field === "parent" || field === "tokens" || field === "comments") continue;
      for (const child of Array.isArray(value) ? value : [value]) if (child && typeof child.type === "string") visit(child);
    }
  };
  visit(tree);
  return found
    .sort((a, b) => a.range[0] - b.range[0])
    .map((node) => `${node.type === "JSXText" ? "text" : "string"} ${units(node.value)} trimmed ${units(node.value.trim())}\n`)
    .join("");
}

const PIECES = ["a", "b", " ", "  ", "é", "👍", "&", "&amp;", "&amp", "&lt;", "&gt;", "&quot;", "&apos;", "&nbsp;", "&hearts;", "&Alpha;", "&foo;", "& amp;", "&;", "&#;", "&#x;", "&#65;", "&#x41;", "&#X41;", "&#xg;", "&#12a;", "&#0;", "&#xD800;", "&#xdc00;", "&#x1F44D;", "&#128077;", "&#x10FFFF;", "&#x110000;", "&#65536;", "&#4294967297;", "&#000000000065;", "&constructor;", "&toString;", "&valueOf;", "&hasOwnProperty;", "&__proto__;", "&verylongentityname;", "&thetasym;", "&upsilon;", "\n", "\r\n", "\r", "\t", "\u00a0", "\ufeff", "\u2028", "\u180e", "\u0085", "\v", "\f", "#", ";", "x"];
const ESCAPES = ["\\n", "\\t", "\\u0041", "\\uD800", "\\udc00", "\\uD83D\\uDC4D", "\\u{1F44D}", "\\x41", "\\0", "\\\\", "\\ "];

export const seeds = () => [
  { code: `<a b="&amp;&#65;\r\n" c='&lt;'>&nbsp;x&#x1F44D;\r\ny</a>;`, type: "jsx" },
  { code: `<a b="&#xD800;&toString;&__proto__;">&#xD800;&#65536;&verylongentityname;</a>;`, type: "jsx" },
  { code: `<a b="&#xD800;&toString;&__proto__;">&#xD800;&#65536;&verylongentityname;</a>;`, type: "tsx" },
  { code: `"\\uD800a\\u{1F44D}"; "\\udc00 "; "&amp;";`, type: "jsx" },
];

export function generate(random) {
  const { pick, some, chance } = random;
  const text = () => some(6, () => pick(PIECES)).join("");
  // A string cannot hold a line break as it is
  const string = () => `"${some(5, () => (chance(30) ? pick(ESCAPES) : pick(PIECES).replace(/[\r\n\u2028]/g, ""))).join("")}"`;
  // Behind a space or a comment, TypeScript reads a string with escapes
  const gap = () => pick([" ", "\n", "/* c */", " // c\n", " /* = */ "]);
  const attribute = () => `${pick(["a", "b", "c"])}${pick([`="${text()}"`, `='${text()}'`, `={${string()}}`, `=${string()}`, `=${gap()}${string()}`, ""])}`;
  const element = (depth) => {
    const attributes = some(2, attribute).map((found) => ` ${found}`).join("");
    const children = some(3, () => pick([text, text, () => `{${string()}}`, () => (depth > 0 ? element(depth - 1) : text())])()).join("");
    return chance(10) ? `<>${children}</>` : `<p${attributes}>${children}</p>`;
  };
  return { code: `${some(2, () => `${chance(25) ? string() : element(2)};`, 1).join("\n")}`, type: pick(["jsx", "tsx"]) };
}
