/**
 * Records what the import plugins read as `@deprecated` in random doc comments.
 *
 * `node record-doc-comments.mjs [--count 1000] [--seed 1]` prints one case per line. The test in
 * `utils/import_doc.rs` reads the output from
 * `crates/oxc_linter/eslint_parity_files/doc-comments.jsonl`, or from the file that
 * `DOC_COMMENT_CASES` names.
 */
import { createRequire } from "node:module";
import { join } from "node:path";

const args = process.argv.slice(2);
const flag = (name, fallback) => (args.includes(name) ? Number(args[args.indexOf(name) + 1]) : fallback);
const requireOf = (name) => createRequire(join(import.meta.dirname, "node_modules", name, "package.json"));
const doctrine = requireOf("eslint-plugin-import")("doctrine");
const { parseComment } = requireOf("eslint-plugin-import-x")("./lib/core/module-doc.js");

let state = flag("--seed", 1);
const random = () => {
  state = (state + 0x6d2b79f5) | 0;
  let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
  mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
  return ((mixed ^ (mixed >>> 14)) >>> 0) / 2 ** 32;
};
const pick = (from) => from[Math.floor(random() * from.length)];
const list = (max, item) => Array.from({ length: Math.floor(random() * (max + 1)) }, item);

const TYPES = ["{string}", "{Foo}", "{a|b}", "{(a|b)}", "{?a}", "{a=}", "{...a}", "{a[]}", "{a[][]}", "{Array<a, b>}", "{Array.<a>}", "{{a: b}}", "{{a?: b}}", "{{a: b, c}}", "{import('./x').Foo}", "{function(a, b=): c}", "{function(new: a)}", "{() => void}", "{'a'|\"b\"}", "{1}", "{*}", "{}", "{a", "{typeof a}", "{a & b}", "{module:a}", "{[a, b]}", "{Record<string, {a: b}>}", "{!a}", "{0x1f}", "{a.b}", "{ }", "{(a)}", "{a|b|c}"];
const NAMES = ["a", "[a]", "[a=1]", "a.b", "a-b", "module:a/b", "a b", "", "- text", "\"a b\"", "a=b", "a[]", "[a", "1a", "`a`", "{a}", "<caption>x</caption> y", "[a='b ]']", "[a='b]", "'['", "`[ ]` x", "'a [b'"];
const TITLES = ["deprecated", "deprecated", "deprecated", "deprecated", "param", "param", "returns", "return", "type", "typedef", "module", "class", "private", "function", "example", "since", "this", "throws", "property", "access", "kind", "variation", "custom", "Deprecated", "alias", "const", "namespace", "a/b", "enum", "global", "author"];
const TEXTS = ["use b instead", "since 2.0", "", "x", "- use b", "see {@link b}", "b", "- b\n   more", "`a` and `b`", "a@b.c", "\"b\" now", "[b] c", "*b*", "```\n * @x\n * ```"];
const tag = () => `@${pick(TITLES)}${pick([" ", " ", " ", "  ", "", "\t"])}${random() < 0.35 ? `${pick(TYPES)} ` : ""}${random() < 0.4 ? `${pick(NAMES)} ` : ""}${pick(TEXTS)}`;
const comment = () => {
  if (random() < 0.15) return pick(["* ", " ", "** ", "*"]) + tag() + pick([" ", "", "  "]);
  const lines = [...list(2, () => pick(["text", "", "a @b c", "more `text`"])), ...list(4, tag)].flatMap((line) => [line, ...list(1, () => pick(["more", "", "  more"]))]);
  const start = pick([" * ", " * ", " * ", " *", "   ", "\t* "]);
  const end = pick(["\n", "\n", "\n", "\r\n"]);
  return `*${end}${lines.join("\n").split("\n").map((line) => start + line).join(end)}${end} `;
};
const attempt = (run) => {
  try {
    return run();
  } catch {
    return undefined;
  }
};

for (let count = flag("--count", 1000); count > 0; count--) {
  const text = comment();
  // Nothing inside of a comment can end it
  if (text.includes("*/")) continue;
  console.log(JSON.stringify({
    comment: text,
    doctrine: attempt(() => { const found = doctrine.parse(text, { unwrap: true }).tags.find(({ title }) => title === "deprecated"); return found && (found.description ?? ""); }),
    comment_parser: attempt(() => parseComment(text).tags.find(({ tag: title }) => title === "deprecated")?.description),
  }));
}
