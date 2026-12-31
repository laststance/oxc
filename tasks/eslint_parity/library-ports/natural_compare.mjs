/**
 * How `natural-compare` orders two names, in the words of `port_cases/natural_compare.rs`.
 *
 * `library-ports.mjs` calls it.
 */
import naturalCompare from "natural-compare";

export function want({ pairs }) {
  if (!pairs.flat().every((text) => text.isWellFormed())) return undefined;
  return `${pairs.map(([a, b]) => Math.sign(naturalCompare(a, b))).join(" ")}\n`;
}

const CHARACTERS = ["a", "b", "z", "A", "B", "Z", "0", "0", "1", "2", "9", "_", "-", ".", "/", " ", "!", ",", ":", "@", "[", "^", "`", "{", "~", "\u007f", "\u0080", "é", "👍", "$", "+", "=", "<", ";", "?", "]", "|", "}"];

export const seeds = () => [
  { pairs: [["a1", "a2"], ["a10", "a9"], ["a01", "a1"], ["a00", "a0"], ["", "a"], ["a", ""], ["a", "a"], ["A", "a"], ["_", "a"], ["1.10", "1.9"], ["x2y10", "x2y9"]] },
];

export function generate(random) {
  const { pick, chance, some } = random;
  const text = () => some(5, () => (chance(25) ? some(3, () => pick("0123456789".split("")), 1).join("") : pick(CHARACTERS))).join("");
  const pair = () => {
    const a = text();
    if (chance(30)) return [a, text()];
    // Two names that share a start reach further into the comparison
    const start = chance(50) ? a : a.slice(0, random.below(a.length + 1));
    return [start + some(2, () => pick(CHARACTERS)).join(""), a + some(2, () => pick(CHARACTERS)).join("")];
  };
  return { pairs: some(3, pair, 1) };
}
