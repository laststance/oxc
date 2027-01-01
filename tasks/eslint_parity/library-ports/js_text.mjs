/**
 * The values that the parsers of the originals give strings and JSX text, in the words of
 * `port_cases/js_text.rs`: `espree` reads JavaScript, `typescript-estree` TypeScript. For two texts, as
 * UTF-16 units, what JavaScript says about them.
 *
 * `library-ports.mjs` calls it.
 */
import * as typescriptParser from "@typescript-eslint/parser";
import * as espree from "espree";

const units = (text) => Array.from({ length: text.length }, (_, at) => text.charCodeAt(at).toString(16)).join(",");

function compared([one, other]) {
  const [a, b] = [one, other].map((text) => String.fromCharCode(...text));
  const isAscii = [...one, ...other].every((unit) => unit < 0x80);
  const holds = () => new RegExp(b.replace(/[^\w\0-\x1f]/g, "\\$&"), "i").test(a);
  return `order ${a < b ? -1 : Number(a > b)}\nlower ${a.toLowerCase() === b}\n${isAscii ? `holds ${holds()}\n` : ""}typescript ${units(a)}\nwritten ${units(Buffer.from(a).toString())}\n`;
}

/** A character that Node.js does not know yet. Rust can have a newer Unicode, with a lower case for it. */
const NEWER = /(?!\p{Noncharacter_Code_Point})\p{Unassigned}/u;

export function want({ code, type, texts }) {
  if (texts) return texts.some((text) => NEWER.test(String.fromCharCode(...text))) ? undefined : compared(texts);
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

const unitsOf = (text) => Array.from({ length: text.length }, (_, at) => text.charCodeAt(at));
/** Texts around the places where the order of UTF-8 is another one, and where letters have no pair. */
const TEXTS = ["", "a", "A", "aB", "Ab", "bAb", "ba", "z", "é", "É", "éa", "Éa", "ß", "İ", "ΑΣ", "ας", "ασ", "\ud7ff", "\ud800", "\ud83d", "\ude00", "\udfff", "\ud83d\ude00", "\ude00\ud83d", "\ue000", "\ufdd0", "\ufddf\ufde0", "\ufdef", "\uffff", "\u{10000}", "\u{10efff}"];

export const seeds = () => [
  ...TEXTS.flatMap((one) => TEXTS.map((other) => ({ texts: [one, other].map(unitsOf) }))),
  { code: `<a b="&amp;&#65;\r\n" c='&lt;'>&nbsp;x&#x1F44D;\r\ny</a>;`, type: "jsx" },
  { code: `<a b="&#xD800;&toString;&__proto__;">&#xD800;&#65536;&verylongentityname;</a>;`, type: "jsx" },
  { code: `<a b="&#xD800;&toString;&__proto__;">&#xD800;&#65536;&verylongentityname;</a>;`, type: "tsx" },
  { code: `"\\uD800a\\u{1F44D}"; "\\udc00 "; "&amp;";`, type: "jsx" },
];

export function generate(random) {
  const { pick, some, chance, below } = random;
  if (chance(30)) {
    const letter = () => pick([() => 0x61 + below(3), () => 0x41 + below(3), () => below(0x80), () => below(0x10000), () => 0xd800 + below(0x3fc), () => 0xdc00 + below(0x400), () => 0xfdd0 + below(0x20)])();
    const [one, other] = [some(6, letter), some(3, letter)];
    const lower = unitsOf(String.fromCharCode(...one).toLowerCase());
    const start = below(one.length + 1);
    return { texts: [one, pick([other, one, lower, [...one.slice(0, start), ...other], lower.slice(start, start + 2)])] };
  }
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
