/**
 * What `RegExp` of JavaScript matches, in the words of `port_cases/ecma_regex.rs`. Rules take such
 * patterns from their options.
 *
 * `library-ports.mjs` calls it.
 */
import escapeStringRegexp from "escape-string-regexp";
import { patternOf, seeds as patterns } from "./regexpp.mjs";

/** A byte index cannot name the middle of an emoji, so texts with one only say whether they match. */
const hasAstral = (text) => [...text].some((char) => char.length > 1);

/** What the `regress` crate under the port reads in another way than V8. No rule option needs these. */
const BEYOND_REGRESS = [
  // Counts beyond any text
  /\{\d{9,}|,\d{9,}\}/,
  // A name of a group with a character of two units
  /\(\?<[^>]*[\u{10000}-\u{10ffff}]/u,
  // Two groups with one name
  /\(\?<([^>=!]+)>.*\(\?<\1>/s,
  // `\uD83D` and `\u{DC4D}` stay two characters
  /\\u[dD][89abAB][0-9a-fA-F]{2}\\u\{/,
];

/** Whether `\P{…}` stands inside of `[…]`. */
function hasNegatedPropertyInClass(pattern) {
  let depth = 0;
  for (const [token] of pattern.matchAll(/\\[^]|[^]/g)) {
    if (token === "[") depth += 1;
    else if (token === "]") depth -= 1;
    else if (token === "\\P" && depth > 0) return true;
  }
  return false;
}

export function want({ pattern, flags = "", texts }) {
  // A name can hold escapes: `(?<\u0061>…)` is a group `a`
  const named = pattern.replace(/\\u\{([0-9a-fA-F]{1,6})\}|\\u([0-9a-fA-F]{4})/g, (all, long, short) => (Number.parseInt(long ?? short, 16) < 0x80 ? String.fromCodePoint(Number.parseInt(long ?? short, 16)) : all));
  if (BEYOND_REGRESS.some((limit) => limit.test(pattern) || limit.test(named))) return undefined;
  // `regress` adds the other case of each letter to a class after it took the complement, not before
  if (/i.*v|v.*i/.test(flags) && hasNegatedPropertyInClass(pattern)) return undefined;
  // V8 also finds `\B` between the two halves of an emoji, in spite of the flag `u`
  if (/[uv]/.test(flags) && pattern.includes("\\B") && texts.some(hasAstral)) return undefined;
  // Set operations and strings in a class of the `v` flag
  if (flags.includes("v") && /--|&&|\\q/.test(pattern)) return undefined;
  let shared;
  try {
    shared = new RegExp(pattern, flags);
  } catch {
    return "error\n";
  }
  let found;
  let tested;
  try {
    found = texts.map((text) => {
      const match = new RegExp(pattern, flags).exec(text);
      if (!match) return "0";
      return hasAstral(text) ? "1" : `1 ${match.index}-${match.index + match[0].length}`;
    });
    // One object remembers where it was with the flags `g` and `y`
    tested = texts.map((text) => Number(shared.test(text))).join("");
  } catch (error) {
    // Some patterns backtrack until the stack of V8 is full
    if (error instanceof RangeError) return undefined;
    throw error;
  }
  const written = [`source ${JSON.stringify(shared.source)}`, `escaped ${JSON.stringify(escapeStringRegexp(pattern))}`];
  return [...found, `test ${tested}`, ...written].map((line) => `${line}\n`).join("");
}

const CHARACTERS = ["a", "b", "c", "A", "B", "z", "Z", "0", "1", "9", "_", "-", " ", "\n", "\r", "\u2028", "\u2029", "\u00a0", "\ufeff", "é", "É", "ß", "ẞ", "ſ", "s", "S", "k", "K", "\u212a", "i", "I", "İ", "ı", "µ", "μ", "Μ", "ǅ", "ǆ", "Σ", "σ", "ς", "ﬁ", "👍", "𝒜", "𐐨", "𐐀", ".", "/", "(", ")", "[", "]", "{", "}", "*", "+", "?", "^", "$", "|", "\\"];

/** Texts close to what a pattern asks for. */
function textFor(random, pattern) {
  const { pick, chance, some } = random;
  const letters = [...pattern];
  const own = () => (letters.length > 0 && chance(70) ? pick(letters) : pick(CHARACTERS));
  const changed = (char) => (chance(30) ? pick([char.toUpperCase(), char.toLowerCase()]) : char);
  if (chance(30)) return some(6, () => pick(CHARACTERS)).join("");
  if (chance(30)) return some(8, () => changed(own())).join("");
  // The pattern without its syntax
  return [...pattern.replace(/\(\?(<?[=!]|<[^>]*>|:)|[()[\]|^$]|\{\d*,?\d*\}|[*+?]|\\(?=\W)/g, "")].map(changed).join("") + (chance(30) ? pick(CHARACTERS) : "");
}

const PROPERTIES = ["\\p{Lu}", "\\P{Lu}", "\\p{Ll}", "\\P{Ll}", "\\P{L}", "\\p{ASCII}", "\\P{ASCII}", "\\P{Script=Greek}", "\\p{Changes_When_Lowercased}", "\\P{Any}"];

const WRITTEN = [
  ["\\w+", "i", ["ſ\u212a", "abc", "é", "-"]],
  ["[^\\W]", "i", ["ſ", "s", "-"]],
  // `ſ` and the Kelvin sign fold to `s` and `k`, so they are word characters
  ["^[é\\W]+$", "iu", ["-É", "k", "S", "ſ", "\u212a", "😀"]],
  ["^[^\\W]+$", "iu", ["kS", "ſ\u212a", "é"]],
  ["^[[\\W]a\\W]$", "iv", ["A", "-", "k", "ſ"]],
  // With `v`, the complement comes after the folding, so it has no letter with two cases
  ["^\\P{Lu}$", "iv", ["P", "p", "-", "ſ"]],
  ["^\\P{Lu}$", "iu", ["P", "p", "-", "ſ"]],
  ["^(?-i:a)b$", "i", ["ab", "aB", "Ab", "AB"]],
  ["^(?i:a)b$", "", ["ab", "aB", "Ab", "AB"]],
  ["ǅ", "i", ["ǆ", "Ǆ", "ǅ"]],
  ["^.$", "", ["👍", "a", "\n", "\u2028"]],
  ["^.$", "u", ["👍", "ab"]],
  ["a", "gy", ["aa", "aa", "ba", "a"]],
  ["\\ud83d", "g", ["👍", "👍", "👍"]],
  ["(?<x>a)\\k<x>", "", ["aa", "a"]],
  ["(?<=a)b(?!c)", "m", ["ab\nabc", "bc"]],
  ["\\b\\d{2,}\\b", "g", ["a 12 b 3", "x99", "12 34"]],
  // Escapes that JavaScript reads as plain characters
  ["\\c*", "i", ["\\c*", "c", "C"]],
  ["\\u00", "i", ["u00", "U00", "\u0000"]],
  ["\\x4[\\u]", "i", ["x4u", "X4U"]],
];

export const seeds = () => [
  ...WRITTEN.map(([pattern, flags, texts]) => ({ pattern, flags, texts })),
  ...patterns().map(({ pattern, flags }) => ({ pattern, flags: flags.replace("d", ""), texts: [pattern.replace(/[\\^$()[\]|*+?{}]/g, ""), "a", "abc123 _-", ""] })),
];

export function generate(random) {
  const { pick, chance, some } = random;
  const flags = pick(["", "", "i", "i", "i", "u", "iu", "iu", "v", "iv", "g", "y", "gi", "m", "s", "giy", "gu", "yu", "gv"]);
  // Simple patterns match more often than the ones of the whole grammar
  const simple = () =>
    some(5, () => `${pick([() => pick(CHARACTERS).replace(/[\\^$.|?*+()[\]{}/-]/, "\\$&"), () => pick(["\\w", "\\W", "\\d", "\\D", "\\s", "\\S", "\\b", "\\B", ".", "^", "$"]), ...(/[uv]/.test(flags) ? [() => pick(PROPERTIES), () => `[${chance(30) ? "^" : ""}${pick(PROPERTIES)}${pick(CHARACTERS).replace(/[\\\]^\-()[{}/|&]/, "\\$&")}]`] : []), () => `[${chance(30) ? "^" : ""}${some(3, () => pick([pick(CHARACTERS).replace(/[\\\]^-]/, "\\$&"), "a-z", "A-Z", "0-9", "\\w", "\\W", "\\s", "é-ë", "α-ω"]), 1).join("")}]`, () => `(${chance(30) ? "?:" : ""}${pick(CHARACTERS).replace(/[\\^$.|?*+()[\]{}/-]/, "\\$&")}|${pick(["a", "\\w", ""])})`, () => pick(["\\u{1F44D}", "\\ud83d\\udc4d", "\\ud83d", "\\x41", "\\cJ", "\\c", "\\c1", "\\u00", "\\x4", "\\k", "\\8", "\\0", "\\n", "\\1"])])()}${chance(25) ? pick(["*", "+", "?", "{2}", "{1,}", "*?"]) : ""}`, 1).join("");
  const pattern = chance(60) ? simple() : patternOf(random, flags.includes("v"));
  return { pattern, flags, texts: Array.from({ length: 4 }, () => textFor(random, pattern)) };
}
