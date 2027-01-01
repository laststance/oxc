/**
 * Which paths `path.matchesGlob` of Node matches, in the words of `port_cases/matches_glob.rs`.
 *
 * `library-ports.mjs` calls it.
 */
import { createRequire } from "node:module";
import { matchesGlob, posix } from "node:path";
import { pathFor, segment } from "./minimatch.mjs";

const require = createRequire(import.meta.url);
const { braceExpand } = createRequire(require.resolve("eslint/package.json"))("minimatch");

export function want({ pattern, paths }) {
  // Thousands of patterns from braces test nothing new, and take minutes in a debug build
  if (braceExpand(pattern).length > 100) return undefined;
  try {
    return `${paths.map((path) => Number(matchesGlob(path, pattern))).join("")}\n`;
  } catch (error) {
    // Node writes `[[:alpha:]],` as a regular expression that is none
    if (error instanceof SyntaxError) return undefined;
    throw error;
  }
}

/** macOS and Windows give `A.js` and `a.js` the same answer. */
export const ignoresCasing = ({ pattern, paths }) => [pattern, ...paths].some((text) => text !== text.toLowerCase());

/** The path of a file, as the rules ask for it. */
const relative = (path) => posix.relative("/x/y", posix.join("/x/y", path.toLowerCase()));
/** More paths that many patterns are about. */
const PATHS = ["a", "b", "ab", ".a", "a/b", "../a", "../a/b", "c/a/b", "a/a/b"];

const KINDS = [..."!?+*@"];

export const seeds = () =>
  [
    // Lists in lists, which `minimatch` joins where it can
    ...KINDS.flatMap((outer) => KINDS.flatMap((inner) => [`${outer}(a|${inner}(b))c`, `${outer}(${inner}(a|b))c`, `${outer}(${inner}(a)b)c`].map((pattern) => [pattern, ["c", "ac", "bc", "abc", "bbc", "aac", "ababc", "a", "xc"]]))),
    ["./a", []],
    ["a/./b", []],
    ["a/.", []],
    ["a\\*", ["a*"]],
    ["#a", ["#a"]],
    ["!a", ["!a"]],
    ["", []],
    ["**/../a/b", []],
    ["a/../**", []],
    ["{**/a,a/b}", []],
    ["{a/*,*/b}", []],
    ["!(a)*", ["ba"]],
    ["!(a)b", ["cb", "abb"]],
    ["!(a|)b", ["cb", ".b"]],
    ["!(!(a))b", ["cb"]],
    ["@(!(a))b", ["cb"]],
    ["*(a", ["*(a", "b(a"]],
    ["?", ["é", "👍"]],
    ["[[:alpha:]]", ["é", "1"]],
    ["[[:graph:]b]", ["\u0085", "1"]],
    ["[.].", [".."]],
    ["{1..}{1..2}", ["{1..}1", "{1..}{1..2}"]],
    ["{8..10..01}", ["8", "08"]],
    ["{+1..2}", ["1", "{+1..2}"]],
    ["${a}{a,b}", ["${a}a"]],
    ["{a},b}", ["a}"]],
    ["{{a,b}}", ["{a}"]],
  ].map(([pattern, paths]) => ({ pattern, paths: [...paths, ...PATHS] }));

/** Lists in lists. */
function lists(random, depth) {
  const { pick, chance, some } = random;
  const choice = () => some(chance(75) ? 1 : 3, () => (depth > 0 && chance(55) ? lists(random, depth - 1) : pick(["a", "b", "ab", ".a", "*", "?", "[ab]", "[[:alpha:]]", ".", ""]))).join("");
  return `${pick(["!", "?", "+", "*", "@"])}(${some(3, choice, 1).join("|")}${chance(96) ? ")" : ""}`;
}

export function generate(random) {
  const { pick, some, chance } = random;
  const step = () => pick(["**", "**", "..", "..", ".", "*", "a", "b", ".a", "a?", ""]);
  const steps = () => some(6, step, 1).join(pick(["/", "/", "/", "\\"]));
  const made = pick([
    () => some(4, () => segment(random), 1).join("/"),
    steps,
    () => `${chance(30) ? "a/" : ""}{${some(3, steps, 2).join(",")}}${chance(30) ? "/b" : ""}`,
    () => some(2, () => some(3, () => (chance(60) ? lists(random, 3) : pick(["a", "b", "*", "?", ".", "[ab]"])), 1).join(""), 1).join("/"),
  ])().toLowerCase();
  // A list that repeats around another list, such as `*(*(a|b)|a)`, takes V8 seconds and a debug build of the port
  // minutes. The seeds have such lists
  const pattern = /[+*]\(.*\(/.test(made) ? made.replace(/[+*]\(/g, "@(") : made;
  // Many places for each list take V8 minutes, too
  const isNested = /\(.*\(/.test(pattern);
  const word = () => some(3, () => pick(["a", "b", "ab", "x", ".", "é", "1", "(a", ")", "👍"]), 1).join("");
  const paths = [...Array.from({ length: 5 }, () => pathFor(random, pattern)), ...Array.from({ length: 5 }, () => some(2, word, 1).join("/"))].map(relative);
  return { pattern, paths: [...new Set([...paths, ...PATHS])].filter((path) => path !== "" && (!isNested || path.length < 9)) };
}
