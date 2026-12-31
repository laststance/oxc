/**
 * Records which differences `prettier-linter-helpers` finds between random texts.
 *
 * `node record-text-diff.mjs [--count 1500] [--seed 1]` prints one case per line. The test in
 * `utils/text_diff.rs` reads the output from `crates/oxc_linter/eslint_parity_files/text-diff.jsonl`,
 * or from the file that `TEXT_DIFF_CASES` names. Run it after the package gets another version.
 */
import { createRequire } from "node:module";
import { join } from "node:path";

const { generateDifferences } = createRequire(join(import.meta.dirname, "node_modules/eslint-plugin-prettier/package.json"))("prettier-linter-helpers");
const args = process.argv.slice(2);
const flag = (name, fallback) => (args.includes(name) ? Number(args[args.indexOf(name) + 1]) : fallback);

let state = flag("--seed", 1);
/** The same seed gives the same cases, so the file only changes on purpose. */
const random = () => {
  state = (state + 0x6d2b79f5) | 0;
  let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
  mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
  return ((mixed ^ (mixed >>> 14)) >>> 0) / 2 ** 32;
};
const pick = (from) => from[Math.floor(random() * from.length)];
const list = (max, item) => Array.from({ length: Math.floor(random() * max) }, item);

// Few characters, so that both texts share many parts. The emoji share one half of their pair
const CHARACTERS = [..."ab ab ab\n\n;", "\r\n", "\u2028", "😀", "😁", "🙀", "\t"];
const TOKENS = ["const x = 1;\n", "foo(a, b)", "  ", "\n", "\n\n", ";", '"a"', "'a'", "{ a: 1 }", "{a:1}", "=> ", "(", ")", ",", "return ", "😀", "\t", "\r\n", "// c\n", "x", " "];

/** Changes a text in a few places, the way a formatter does. */
const change = (tokens, from) => {
  const changed = [...tokens];
  for (let count = 1 + Math.floor(random() * 6); count > 0; count--) {
    changed.splice(Math.floor(random() * (changed.length + 1)), Math.floor(random() * 3), ...list(3, () => pick(from)));
  }
  return changed;
};

for (let count = flag("--count", 1500); count > 0; count--) {
  const from = random() < 0.5 ? CHARACTERS : TOKENS;
  const tokens = list(random() < 0.1 ? 120 : 24, () => pick(from));
  const source = tokens.join("");
  const formatted = (random() < 0.2 ? list(24, () => pick(from)) : change(tokens, from)).join("");
  const differences = generateDifferences(source, formatted).map(({ offset, deleteText = "", insertText = "" }) => [offset, deleteText, insertText]);
  console.log(JSON.stringify({ source, formatted, differences }));
}
