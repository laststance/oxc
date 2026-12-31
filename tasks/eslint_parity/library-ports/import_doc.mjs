/**
 * What `doctrine` and `comment-parser` read in a doc comment, in the words of `port_cases/import_doc.rs`.
 *
 * `eslint-plugin-import` uses the first package, and `eslint-plugin-import-x` the second. The answer has
 * only what the plugins look at: the text of `@deprecated`, whether there is a `@module`, and the names
 * that `@typedef` and `@callback` give.
 *
 * `library-ports.mjs` calls it.
 */
import { createRequire } from "node:module";
import { join } from "node:path";

const requireOf = (name) => createRequire(join(import.meta.dirname, "../node_modules", name, "package.json"));
const doctrine = requireOf("eslint-plugin-import")("doctrine");
const { availableDocStyleParsers } = requireOf("eslint-plugin-import")("./lib/exportMap/doc.js");
const { parseComment } = requireOf("eslint-plugin-import-x")("./lib/core/module-doc.js");

/** @param input - A block comment for one of the plugins, or the comments of the TomDoc style. */
export function want({ comment, comments, plugin }) {
  // Nothing inside of a comment can end it
  if ((comment ?? "").includes("*/")) return undefined;
  if (comments) {
    const [tag] = availableDocStyleParsers.tomdoc(comments.map((value) => ({ value })))?.tags ?? [];
    return tag ? `${tag.title} ${JSON.stringify(tag.description)}\n` : "none\n";
  }
  let tags;
  try {
    ({ tags } = plugin === "import" ? doctrine.parse(comment, { unwrap: true }) : parseComment(comment));
  } catch {
    // The plugins go on without the comment
    return "";
  }
  return tags.map(({ title, tag = title, name, description }) => {
    if (tag === "deprecated") return `${tag} ${JSON.stringify(description ?? "")}\n`;
    if (plugin === "import-x" && ["typedef", "callback"].includes(tag)) return `${tag} ${JSON.stringify(name)}\n`;
    return tag === "module" ? "module\n" : "";
  }).join("");
}

export const seeds = () => [];

const TYPES = ["{string}", "{Foo}", "{a|b}", "{(a|b)}", "{?a}", "{a=}", "{...a}", "{a[]}", "{a[][]}", "{Array<a, b>}", "{Array.<a>}", "{{a: b}}", "{{a?: b}}", "{{a: b, c}}", "{import('./x').Foo}", "{function(a, b=): c}", "{function(new: a)}", "{() => void}", "{'a'|\"b\"}", "{1}", "{*}", "{}", "{a", "{typeof a}", "{a & b}", "{module:a}", "{[a, b]}", "{Record<string, {a: b}>}", "{!a}", "{0x1f}", "{a.b}", "{ }", "{(a)}", "{a|b|c}"];
const NAMES = ["a", "[a]", "[a=1]", "a.b", "a-b", "module:a/b", "a b", "", "- text", "\"a b\"", "a=b", "a[]", "[a", "1a", "`a`", "{a}", "<caption>x</caption> y", "[a='b ]']", "[a='b]", "'['", "`[ ]` x", "'a [b'"];
const TITLES = ["deprecated", "deprecated", "deprecated", "deprecated", "param", "param", "returns", "return", "type", "typedef", "typedef", "callback", "module", "module", "class", "private", "function", "example", "since", "this", "throws", "property", "access", "kind", "variation", "custom", "Deprecated", "alias", "const", "namespace", "a/b", "enum", "global", "author"];
const TEXTS = ["use b instead", "since 2.0", "", "x", "- use b", "see {@link b}", "b", "- b\n   more", "`a` and `b`", "a@b.c", "\"b\" now", "[b] c", "*b*", "```\n * @x\n * ```"];
const TOMDOC = ["Deprecated: x", "Deprecated:", "Deprecated: ", " Public: a", "Internal: b", "Deprecated : x", "deprecated: x", "", " ", "text", "Deprecated:\n x\n y", "x Deprecated: y", "Deprecated:x", "Internal"];

export function generate({ pick, chance, some }) {
  if (chance(8)) return { comments: some(3, () => pick(TOMDOC), 1) };
  const list = (max, item) => some(max, item);
  const tag = () => `@${pick(TITLES)}${pick([" ", " ", " ", "  ", "", "\t"])}${chance(35) ? `${pick(TYPES)} ` : ""}${chance(40) ? `${pick(NAMES)} ` : ""}${pick(TEXTS)}`;
  const plugin = pick(["import", "import-x"]);
  if (chance(15)) return { comment: pick(["* ", " ", "** ", "*"]) + tag() + pick([" ", "", "  "]), plugin };
  const lines = [...list(2, () => pick(["text", "", "a @b c", "more `text`"])), ...list(4, tag)].flatMap((line) => [line, ...list(1, () => pick(["more", "", "  more"]))]);
  const start = pick([" * ", " * ", " * ", " *", "   ", "\t* "]);
  const end = pick(["\n", "\n", "\n", "\r\n"]);
  return { comment: `*${end}${lines.join("\n").split("\n").map((line) => start + line).join(end)}${end} `, plugin };
}
