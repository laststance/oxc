/**
 * Where `prettier-linter-helpers` cuts the differences between two texts, in the words of
 * `port_cases/text_diff.rs`.
 *
 * `library-ports.mjs` calls it. The original has `fast-diff` find the edits.
 */
import { createRequire } from "node:module";
import { join } from "node:path";

const { generateDifferences, showInvisibles } = createRequire(join(import.meta.dirname, "../node_modules/eslint-plugin-prettier/package.json"))("prettier-linter-helpers");

export function want({ source, formatted }) {
  return generateDifferences(source, formatted).map(({ offset, deleteText = "", insertText = "" }) =>
    `${offset}+${deleteText.length} ${[deleteText, insertText].map((text) => JSON.stringify(text.toWellFormed())).join(" to ")} shown as ${showInvisibles(deleteText).toWellFormed()} to ${showInvisibles(insertText).toWellFormed()}\n`).join("");
}

// Few characters, so that both texts share many parts. The emoji share one half of their pair
const CHARACTERS = [..."ab ab ab\n\n;", "\r\n", "\u2028", "\u2029", "😀", "😁", "🙀", "\t"];
/** Two letters give the most ways to cut, and each has to be the original's. */
const LETTERS = ["a", "b"];
/** The first two share the first half of their surrogate pairs, and the first and the last the second. */
const EMOJI = ["😀", "😁", "🨀", "a", "\n"];
const TOKENS = ["const x = 1;\n", "foo(a, b)", "  ", "\n", "\n\n", ";", '"a"', "'a'", "{ a: 1 }", "{a:1}", "=> ", "(", ")", ",", "return ", "😀", "\t", "\r\n", "// c\n", "x", " "];

/** Texts with so little in common that the search for the middle has to look far. */
const FAR_APART = Array.from({ length: 90 }, (_, index) => String.fromCharCode(0x4e00 + index)).join("");

export const seeds = () => [
  { source: "", formatted: "" },
  { source: "a", formatted: "a" },
  { source: "", formatted: "a" },
  { source: "a", formatted: "" },
  { source: "a b\t\r\n", formatted: "ab" },
  // A deletion and an insertion that start with the same characters, in the middle and at the start
  { source: "aaaab", formatted: "babaaaaaa" },
  { source: " baba", formatted: "babbabab a baab" },
  { source: "bdbdcdcbbcdcbb", formatted: "babcbabcbdcdcbbcdcbbbdcdcbbbd" },
  { source: "😀😀😀😀😀a😀aa😀😀😀a😀aa", formatted: "😀a🨀aa😀a😀aa😀😀" },
  { source: `x${FAR_APART}y`, formatted: `z${[...FAR_APART].reverse().join("")}w` },
  { source: `x${FAR_APART}y`, formatted: `z${FAR_APART.replaceAll(/./gu, "b")}w` },
];

export function generate({ pick, chance, some, below }) {
  const from = pick([CHARACTERS, LETTERS, LETTERS, EMOJI, EMOJI, TOKENS]);
  const tokens = some(chance(10) ? 120 : chance(50) ? 10 : 24, () => pick(from));
  const source = tokens.join("");
  if (chance(30)) return { source, formatted: some(24, () => pick(from)).join("") };
  // A formatter changes a text in a few places
  const changed = [...tokens];
  for (let count = 1 + below(6); count > 0; count--) changed.splice(below(changed.length + 1), below(3), ...some(2, () => pick(from)));
  return { source, formatted: changed.join("") };
}
