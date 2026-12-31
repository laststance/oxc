/**
 * Which paths the npm package `ignore` ignores, in the words of `port_cases/node_ignore.rs`. ESLint
 * reads patterns in the style of `.gitignore` with it.
 *
 * `library-ports.mjs` calls it.
 */
import ignore from "ignore";

export function want({ patterns, ignoreCase = true, paths }) {
  let matcher;
  try {
    matcher = ignore({ ignoreCase }).add(patterns);
    return `${paths.map((path) => Number(matcher.ignores(path))).join("")}\n`;
  } catch (error) {
    // The original refuses paths that are not relative to a folder
    return error instanceof SyntaxError ? "error\n" : undefined;
  }
}

const WRITTEN = [
  [["a", "!a/b"], ["a/b", "a", "b/a"]],
  [["a/**/b"], ["a/b", "a/x/y/b", "a/bc", "x/a/b"]],
  [["a/**"], ["a", "a/", "a/b"]],
  [["**/a"], ["a", "x/a", "xa"]],
  [["*.js", "!b.js"], ["a.js", "b.js", "x/b.js"]],
  [["a/"], ["a", "a/", "a/b", "b/a/c"]],
  [["/a"], ["a", "b/a"]],
  [["[a-z]", "[z-a]b", "[", "\\[a]"], ["a", "zb", "b", "[a]", "["]],
  [["a\\ ", "b   ", "c\\", "\\#d", "\\!e", "#f", " ", ""], ["a ", "a", "b", "c", "#d", "!e", "#f"]],
  [["a*b", "c?d", "***", "e**f"], ["ab", "axxb", "a/b", "cxd", "exf", "e/x/f"]],
  // Blank lines and byte order marks as JavaScript sees them
  [["\ufeff ", "\ufeff\ufeffa", "\u0085", "\ufeffb"], ["a", "b", "x", "\u0085"]],
];

export const seeds = () => WRITTEN.map(([patterns, paths]) => ({ patterns, paths }));

const NAMES = ["a", "b", "c", "ab", "A", "x.js", ".a", "node_modules", "é", "-", "1"];

function segment(random) {
  const { pick, chance, some } = random;
  if (chance(35)) return pick([...NAMES, "*", "**", "***", "*.js", ".*", "?", "a*", "*a", "a?"]);
  return some(4, () => pick(["a", "b", "c", ".", "*", "*", "**", "?", "[ab]", "[a-c]", "[c-a]", "[b-b]", "[!a]", "[^a]", "[", "]", "[]", "\\", "\\\\", "\\*", "\\?", "\\[", "\\]", " ", "\\ ", "!", "#", "$", "|", "+", "(", ")", "{", "}", "^", "\t"]), 1).join("");
}

function pathFor(random, patterns) {
  const { pick, chance, some } = random;
  const word = () => pick([...NAMES, "xab", "abc", " ", "a ", "[a]", "*", "?", "\\", "!a", "#a", "a.b", "$", "(", "{a}"]);
  let path = chance(35) || patterns.length === 0
    ? some(4, word, 1).join("/")
    : pick(patterns).replace(/^!|^\/|\/$/g, "")
      .replace(/\[[^\]]*\]/g, () => pick(["a", "b", "c", "d"]))
      .replace(/\*\*/g, () => some(3, word, 0).join("/"))
      .replace(/\*/g, () => pick(["", "a", "bc", "x.js"]))
      .replace(/\?/g, () => pick(["a", ".", "", "/"]))
      .replace(/\\(.)/g, "$1");
  if (chance(20)) path = `${word()}/${path}`;
  if (chance(20)) path += pick(["/", "/a", "x", " "]);
  path = path.replace(/\/+/g, "/").replace(/^(\.*\/)+/, "");
  return /^\.*$/.test(path) ? "a" : path;
}

export function generate(random) {
  const { chance, some, pick } = random;
  const patterns = some(chance(50) ? 1 : 4, () => {
    let pattern = some(chance(60) ? 1 : 3, () => segment(random), 1).join("/");
    if (chance(15)) pattern = `/${pattern}`;
    if (chance(15)) pattern = `${pattern}${pick(["/", "/**", "/*", " ", "  ", "\\ ", "\\"])}`;
    if (chance(15)) pattern = `${pick(["!", "!", "#", "\\!", "\\#", "**/", "\ufeff", " "])}${pattern}`;
    return pattern;
  }, 1);
  const paths = [...new Set(Array.from({ length: 6 }, () => pathFor(random, patterns)))];
  return { patterns, ...(chance(10) && { ignoreCase: false }), paths };
}
