/**
 * Which paths `picomatch` matches, in the words of `port_cases/picomatch.rs`.
 *
 * Prettier matches `overrides` with a copy of `micromatch` 4 that it brings along. Its `picomatch` is
 * the one that the npm package `micromatch` uses.
 *
 * `library-ports.mjs` calls it.
 */
import { createRequire } from "node:module";

const picomatch = createRequire(createRequire(import.meta.url).resolve("micromatch"))("picomatch");

/** The paths of files that get linted, which the port leaves other paths out for. */
const isLinted = (path) => /[^/]\.\w+$/.test(path) && path.split("/").every((part) => !["", ".", ".."].includes(part)) && !/[\n\r\u2028\u2029]/.test(path);

export function want({ glob, paths }) {
  // The original never ends for these
  if (/\\{4,}$/.test(glob)) return undefined;
  // These need more time than there is, in the original or in the port
  if (/[+*]\([^)]*\*/.test(glob) && glob.length > 25) return undefined;
  if (!paths.every(isLinted)) return undefined;
  try {
    const [byPath, byName] = [false, true].map((basename) => {
      const matches = picomatch(glob, { basename, dot: true });
      return paths.map((path) => Number(matches(path))).join("");
    });
    return `path ${byPath}\nname ${byName}\n`;
  } catch (error) {
    if (error instanceof TypeError) return "broken\n";
    throw error;
  }
}

const PATHS = ["a.js", "src/a.js", "src/b/a.js", ".a.js", "a.ts", "src/a.test.js", "[id].js"];

export const seeds = () =>
  [
    ["*.js", "src/*.js", "src/**", "**/*.js", "src/**/*.js", "**", "*", "./src/*.js", "././src/a.js", "!*.js", "!!*.js", "!./src/a.js", "!!./src/a.js", "./!src/a.js", "", "./", "/a.js", "/**"],
    ["*.(js|ts)", "(a|b).js", "**/*.(js|ts)", "*.@(js|ts)", "*.{js,ts}", "*.{js}", "*.[jt]s", "*.[!t]s", "*.[^t]s", "[id].js", "?.js", "!(a).js", "!(*.test).js", "+(a).js", "a|b.js", "src/!(b)/*.js", "src/!(b/a.js)"],
    ["{a..c}.js", "{1..3}.js", "[[:alpha:]].js", "[^[:digit:]].js", "\"*\".js", "\\*.js", "a\\.js", "+(a|a).js", "+(+(a)).js", "*(*(a)).js", "src/**/**/a.js", "src/***/a.js", "**a.js", "src/a**", "src\\/a.js", "(?:a).js", "(?<=a).js", "a?(b).js"],
  ]
    .flat()
    .map((glob) => ({ glob, paths: PATHS }))
    .concat([
      { glob: "(?<>a).js", paths: ["?<>a.js", "a.js"] },
      { glob: "+(@(\\a)|a).js", paths: ["a.js", "@a.js", "+(@(a)|a).js"] },
      { glob: "a\\**.js", paths: ["a*.js", "a*b.js", "ab.js"] },
      // Three backslashes stand for one, and so do seven
      ...[1, 2, 3, 4, 5, 6, 7, 8].map((count) => ({ glob: `a${"\\".repeat(count)}b/*.js`, paths: ["ab/a.js", "a\\b/a.js", "a\\\\b/a.js", "a/a.js"] })),
    ]);

const SIGNS = ["!", "?", "+", "*", "@"];
const CLASSES = ["alnum", "alpha", "ascii", "blank", "cntrl", "digit", "graph", "lower", "print", "punct", "space", "upper", "word", "xdigit", "nope"];

const word = ({ pick }) => pick(["a", "b", "ab", "a", "b", "c", "1", "x", "_", "-", " ", "é", "👍", "A"]);

function group(random, depth) {
  const { pick, chance, some } = random;
  if (chance(25)) {
    // What the original does not repeat
    const simple = () => pick(["a", "b", "aa", "a ", " b", "\\a", "@(a)", "@(\\a)", "@(aa)", "@(a|b)", "*", "?", "**", "?*", "", "\"a\"", "é", "👍", ".", "\\.", "[a]", "[|]", "[a", "\\", "+(a)", "*(a)", "*(b)", "*(a)*(b)", "*(a)+(b)", "*(.)", "*(ab)", "*(a|b)", "*(@(a))", "*(👍)", "+(a)b", " +(a) ", "(a|b)", "(a|a", "\"|\"", "\\|"]);
    return `${pick(["+", "*", "+", "*", "?", "!", "@"])}(${some(3, simple, 1).join("|")}${chance(95) ? ")" : ""}`;
  }
  const sign = chance(75) ? pick(SIGNS) : pick(["", "", "\\", "!!"]);
  const start = chance(10) ? pick(["?:", "?=", "?!", "?<=", "?<!", "?<x>", "?", "?<", "?<>", "+", "*", "**", "."]) : "";
  return `${sign}(${start}${some(3, () => sequence(random, depth - 1), 1).join("|")}${chance(95) ? ")" : ""}`;
}

function brackets(random) {
  const { pick, chance, some } = random;
  const item = () => pick(["a", "b", "a-c", "1", "-", "]", "\\]", "\\", "[", ":", "[:", ":]", "!", "^", "/", ".", ",", "|", "*", "?", "(", ")", "{", "}", "\"", " ", "é", ...(chance(60) ? [`[:${pick(CLASSES)}:]`, `[:${pick(CLASSES)}:]`, `[${pick(CLASSES)}:]`, `[[:${pick(CLASSES)}:]`, `:[x${pick(CLASSES)}:]`] : [])]);
  return `[${chance(20) ? pick(["!", "^"]) : ""}${some(4, item, chance(5) ? 0 : 1).join("")}${chance(93) ? "]" : ""}`;
}

function braces(random, depth) {
  const { pick, chance, some } = random;
  if (chance(35)) return `{${some(3, () => pick(["a", "c", "1", "3", "z", "", ".", "x", "\\", "]", "é", "+", "$", "*", "**", "ab", ",", "-", "[", "}", "(", "a/", "\"b\""]), 1).join(pick(["..", "..", "..", "..."]))}${chance(95) ? "}" : ""}`;
  return `{${some(3, () => sequence(random, depth - 1), chance(20) ? 1 : 2).join(",")}${chance(95) ? "}" : ""}`;
}

function piece(random, depth) {
  const { pick, chance } = random;
  const choices = [
    () => word(random),
    () => word(random),
    () => word(random),
    () => pick(["*", "**", "?", "***", "*", "??", "****"]),
    () => pick([".", ".", "..", "/", "/**/", "/**"]),
    () => pick(["\\*", "\\?", "\\??", "\\**", "\\.", "\\..", "\\/", "\\;", "\\\\", "\\\\\\", "\\\\\\\\", "\\\\\\\\\\", "\\a", "\\d", "\\w", "\\(", "\\)", "\\[", "\\]", "\\{", "\\}", "\\!", "\\+", "\\|", "\\\"", "\\-", "\\", "\\$"]),
    () => pick(["(", ")", "[", "]", "{", "}", "|", "||", "+", "++", "@", "!", "^", "$", ",", ";", ":", "=", "&", "#", "%", "\"", "\"", "\0", "--", "  "]),
    () => pick(["\"*\"", "\"a\"", "\"a.b\"", "\"/\"", "\"(\"", "\"\"", "\"a\\*\"", "\"{\""]),
  ];
  if (depth > 0) choices.push(() => group(random, depth), () => group(random, depth), () => braces(random, depth), () => brackets(random));
  return pick(choices)();
}

const sequence = (random, depth) => random.some(random.chance(60) ? 2 : 4, () => piece(random, depth)).join("");

/** A path that is likely to be close to the glob. */
function pathFor(random, glob) {
  const { chance, pick, some, below } = random;
  const name = () => pick(["a", "b", "c", "ab", "aa", "abc", "1", "x", ".a", "-", "é", "👍", " ", "[a]", "{a}", "(a)", "a.b", "*", "+", "\"", "|", "\\", "$", "!a", "?"]);
  if (chance(20)) return `${some(3, name, 1).join("/")}${pick([".js", ".ts"])}`;
  let path = glob
    .replace(/^(\.\/)?!*(\.\/)*/, () => (chance(85) ? "" : "!"))
    .replace(/\[\[:\w+:\]\]/g, () => pick(["a", "1", "A", " ", "-", ".", "_"]))
    .replace(/\[\^?([^\]]*)\]/g, (all, inside) => (chance(20) ? all : pick([inside[0] ?? "a", "a", "b", "z"])))
    .replace(/\{([^{}]*)\}/g, (all, inside) => (chance(20) ? all : pick(inside.split(/,|\.\./))))
    .replace(/[!?+*@]?\(([^()]*)\)/g, (all, inside) => (chance(12) ? all : some(2, () => pick(inside.split("|"))).join("") || pick(["", "b", "x"])))
    .replace(/[!?+*@]?\(([^()]*)\)/g, (all, inside) => some(2, () => pick(inside.split("|"))).join(""))
    .replace(/\/\*\*\/|\*\*\//g, () => ["", ...some(2, name), ""].join("/"))
    .replace(/\*+/g, () => pick(["", "a", "b.c", ".a", "x", "a/b", "ab"]))
    .replace(/\?/g, () => pick(["a", ".", "é", "?", ""]))
    .replace(/\\(.)/g, "$1")
    .replace(/["\0]/g, "");
  if (chance(25) && path.length > 0) {
    const at = below(path.length);
    path = chance(50) ? path.slice(0, at) + path.slice(at + 1) : path.slice(0, at) + pick(["a", "/", ".", "x", "|"]) + path.slice(at);
  }
  path = path.split("/").filter((part) => !["", ".", ".."].includes(part)).join("/");
  return /[^/]\.\w+$/.test(path) ? path : `${path || "a"}.js`;
}

export function generate(random) {
  const { chance, pick, some } = random;
  const depth = chance(15) ? 2 : 1;
  let glob = some(chance(60) ? 1 : 3, () => (chance(25) ? pick(["**", "*", "a", "b", ".a", "a*", "***", "?"]) : sequence(random, depth)), 1).join("/");
  if (chance(80)) glob += pick([".js", ".js", ".ts", ".*", ".{js,ts}", ".(js|ts)", ".[jt]s", ".?s", "/*.js", "/**", "/**/*.js", "/a.js"]);
  if (chance(12)) glob = pick(["!", "!!", "./", "././", "!./", "!!./", "./!", "/", "!!!", "\"a\"", "!(?", "!?", ")"]) + glob;
  const paths = [...new Set(Array.from({ length: 6 }, () => pathFor(random, glob)))];
  return { glob, paths };
}
