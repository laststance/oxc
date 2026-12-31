/**
 * What `minimatch` says about a pattern and paths, in the words of `port_cases/minimatch.rs`.
 *
 * `eslint-plugin-import`, `eslint-plugin-jsx-a11y` and `eslint-plugin-react` use version 3, `eslint`
 * and `eslint-plugin-import-x` version 11.
 *
 * `library-ports.mjs` calls it.
 */
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const version3 = require("minimatch");
const { Minimatch: Version11, braceExpand } = createRequire(require.resolve("eslint/package.json"))("minimatch");

export function want(input) {
  try {
    return answer(input);
  } catch (error) {
    // Version 3 reads past the end of some patterns with `**`
    if (error instanceof TypeError) return undefined;
    throw error;
  }
}

function answer({ version, pattern, options = {}, paths }) {
  // The port's `nocase` leaves segments without a wildcard alone
  const full = options.nocase ? { ...options, nocaseMagicOnly: true } : options;
  const matcher = version === 3 ? new version3.Minimatch(pattern, full) : new Version11(pattern, full);
  // `[^]` also matches `/`, so `makeRe` with a repeated list can backtrack for hours under the port
  if (/[+*]\(/.test(pattern) && /\[[!^]\]/.test(pattern)) return undefined;
  // Thousands of patterns from braces test nothing new, and take minutes in a debug build
  if ((matcher.globSet?.length ?? 0) > 200) return undefined;
  const lines = [`negate ${Boolean(matcher.negate)}`];
  if (version === 11) lines.push(`braces ${JSON.stringify(braceExpand(pattern))}`);
  // Version 11 expands the braces of a comment or an empty pattern later, if at all
  if (!matcher.comment && !matcher.empty) {
    // Version 11 leaves a long range of numbers as it is in `globSet`, and expands it while it
    // matches. The port expands it at once
    const globs = version === 11 ? [...new Set(braceExpand(matcher.pattern, matcher.options))] : matcher.globSet;
    lines.push(`globs ${JSON.stringify(globs)}`);
  }
  lines.push(`match ${paths.map((path) => Number(matcher.match(path))).join("")}`);
  if (version === 3) {
    const regex = matcher.makeRe();
    lines.push(`regex ${regex ? paths.map((path) => Number(regex.test(path))).join("") : "-"}`);
  }
  return lines.map((line) => `${line}\n`).join("");
}

export const seeds = () =>
  [
    ["a/**/b", ["a/b", "a/x/b", "a/x/y/b", "a/.x/b", "b"]],
    ["**/*.{js,ts}", ["a.js", "x/y.ts", ".a.js", "x/.y/z.js", "a.jsx"]],
    ["!(a|b)/c", ["a/c", "d/c", ".d/c", "ab/c"]],
    ["[[:alpha:]]?", ["a", "ab", "1b", ".b"]],
    ["a{1..3}b{a..c}", ["a1ba", "a4ba", "a2bc", "a{1..3}b{a..c}"]],
    ["{8..10..01}", ["8", "08", "10"]],
    ["#a", ["#a", "a"]],
    ["!!!a", ["a", "b", "!!!a"]],
    ["a/", ["a", "a/", "a/b"]],
    ["", ["", "a"]],
  ].flatMap(([pattern, paths]) => [3, 11].map((version) => ({ version, pattern, paths }))).concat(
    [
      ["a/[X]*.js", ["a/x.js", "a/X.js", "A/x.js"]],
      ["a/[!X]*", ["a/x", "a/y"]],
      ["A/*.JS", ["A/a.js", "a/a.js"]],
      ["[[:upper:]]?", ["ab", "AB", "1b"]],
      ["x/!(A|b)", ["x/a", "x/B", "x/c"]],
      ["[a]/A", ["a/A", "A/a"]],
      ["\\a*", ["a", "A"]],
    ].map(([pattern, paths]) => ({ version: 11, pattern, options: { nocase: true }, paths })),
  );

/** Pieces of one segment of a pattern. */
export function piece(random, depth) {
  const { pick, chance, some } = random;
  const choices = [
    () => pick(["a", "b", "c", "ab", "x", "1", "-", "_", " ", "é", "A"]),
    () => pick(["a", "b", "c", "ab", "x"]),
    () => pick(["*", "*", "?", "**"]),
    () => ".",
    () => pick(["[ab]", "[a-c]", "[!a]", "[^a]", "[]a]", "[a-]", "[-a]", "[[:alpha:]]", "[[:digit:][:upper:]]", "[^[:space:]]", "[[:word:].]", "[\\]a]", "[z-a]", "[.]", "[\\-]", "[a\\]", "[[:nope:]]", "[!]", "[^]", "[", "]", "[/]"]),
    () => pick(["\\*", "\\?", "\\[", "\\{", "\\}", "\\!", "\\(", "\\|", "\\\\", "\\a", "\\.", "\\", "\\#", "\\+", "\\@"]),
    () => pick(["(", ")", "|", "+", "@", "!", "{", "}", ",", "^", "$", "#", "="]),
  ];
  if (depth > 0) {
    choices.push(
      () => `${pick(["!", "?", "+", "*", "@"])}(${some(3, () => sequence(random, depth - 1), 1).join("|")})`,
      () => `{${some(3, () => sequence(random, depth - 1), 1).join(",")}}`,
      () => `{${pick(["1..3", "3..1", "01..03", "a..c", "c..a", "1..9..3", "-2..2", "a..e..2", "1..3..0", "08..11", "Z..a", "1..", "..3", "a..1", "-01..1"])}}`,
      () => (chance(50) ? `{${sequence(random, depth - 1)}/${sequence(random, depth - 1)},${sequence(random, depth - 1)}}` : `$\{${sequence(random, depth - 1)}}`),
    );
  }
  return pick(choices)();
}

const sequence = (random, depth) => random.some(random.chance(60) ? 2 : 4, () => piece(random, depth)).join("");

export function segment(random) {
  const { chance, pick } = random;
  if (chance(20)) return pick(["**", "*", ".", "..", "", "a", "b", ".a", "*.js", ".*", "?*", "a*"]);
  return sequence(random, chance(8) ? 2 : 1);
}

/** A path that is likely to be close to the pattern. */
export function pathFor(random, pattern) {
  const { chance, pick, some, below } = random;
  const word = () => pick(["a", "b", "c", "ab", "abc", "x", ".a", ".", "..", "", "1", "2", "03", "a.js", "A", "é", "-", " ", "aa", "ba", "[", "]", "{a,b}", "(a)", "!", "#a", "\\", "*"]);
  if (chance(30)) return some(3, word, 1).join("/");
  let path = pattern
    .replace(/^!+/, () => (chance(80) ? "" : "!"))
    .replace(/\{([^{}]*)\}/g, (all, inside) => (chance(10) ? all : pick(inside.includes("..") ? inside.split("..") : inside.split(","))))
    .replace(/[!?+*@]\(([^()]*)\)/g, (all, inside) => (chance(10) ? all : some(2, () => pick(inside.split("|")), 0).join("") || pick(["", "b", "x"])))
    .replace(/\[[^\]]*\]/g, () => pick(["a", "b", "c", "1", "A", "-", "]", " ", "."]))
    .replace(/\*\*/g, () => some(3, word, 0).join("/"))
    .replace(/\*/g, () => pick(["", "a", "bc", ".a", "x.js"]))
    .replace(/\?/g, () => pick(["a", ".", "é", ""]))
    .replace(/\\(.)/g, "$1");
  if (chance(25) && path.length > 0) {
    const at = below(path.length);
    path = chance(50) ? path.slice(0, at) + path.slice(at + 1) : path.slice(0, at) + pick(["a", "/", ".", "x"]) + path.slice(at);
  }
  if (chance(8)) path += "/";
  return path;
}

/** Braces, lists and sequences, whole and broken. */
function braces(random, depth) {
  const { pick, chance, some } = random;
  const text = () => pick(["a", "b", "z", "A", "0", "1", "2", "9", "01", "-1", "+1", "10", "", " ", "$", ",", ".", "..", "\\{", "\\}", "\\,", "\\.", "\\\\", "\\a", "\\", "/", "*", "\n", "{}", "x"]);
  const part = () => some(3, () => (depth > 0 && chance(30) ? braces(random, depth - 1) : text())).join("");
  if (chance(8)) return pick(["{", "}", ",", "..", "$", "{}", "},", "{,", "..}"]);
  const inside = pick([
    () => some(4, part, 1).join(","),
    () => some(3, () => pick([text, part])(), 2).join(".."),
    () => `${pick(["1", "01", "-3", "+2", "a", "Z", "z", "A", "0", "10", "008", "x1"])}..${pick(["3", "03", "5", "-1", "c", "a", "A", "z", "12", "+4", "", "b2"])}${chance(30) ? `..${pick(["1", "2", "-2", "0", "+1", "01", "x", ""])}` : ""}`,
    part,
    () => `${part()}${pick(["{", "}", ",", "..", "},{", "}..{"])}${part()}`,
  ])();
  const open = chance(8) ? "${" : "{";
  return `${chance(40) ? text() : ""}${open}${inside}${chance(92) ? "}" : ""}${chance(40) ? text() : ""}`;
}

/** Classes and extglobs, whole and broken. */
function classes(random) {
  const { pick, some } = random;
  const item = () => pick(["[", "]", "[!", "[^", "-", "[.]", "[a]", "z-a", "[:alpha:]]", "a", "b", "z", "0", "\\", "\\]", "\\-", "[:alpha:]", "[:digit:]", "[:", ":]", "[=a=]", "[.a.]", "(", ")", "|", "*", "?", "+", "@", "!", ".", "/", "{", "}", ",", "^", "$", " ", "é", "👍"]);
  return some(9, item, 1).join("");
}

export function generate(random) {
  const made = anyInput(random);
  // Wildcards in a list that repeats have many places in a long path, and the `regress` of the port tries all
  if (!/[+*]\([^)]*[*(]/.test(made.pattern)) return made;
  return { ...made, paths: made.paths.filter((path) => path.length < 9) };
}

function anyInput(random) {
  const { chance, some, pick } = random;
  if (chance(25)) {
    const pattern = some(3, () => braces(random, 3), 1).join("");
    const paths = [...new Set(Array.from({ length: 3 }, () => pathFor(random, pattern)))];
    return { version: pick([3, 11]), pattern, paths };
  }
  if (chance(15)) {
    const pattern = classes(random);
    const paths = [...new Set(Array.from({ length: 6 }, () => (chance(50) ? pathFor(random, pattern) : some(3, () => pick(["a", "b", "z", "0", "-", "]", "[", "!", "^", ".", "\\", "(", "|", "é", "👍", " ", ":"]), 1).join(""))))];
    return { version: pick([3, 11]), pattern, ...(chance(15) && { options: { dot: true } }), paths };
  }
  if (chance(8)) {
    // Several `**` with a few names between them, and paths that repeat the names
    const name = () => pick(["a", "b", "c", "a", "b"]);
    const pattern = some(4, () => [pick(["**", "**", ""]), some(2, name, 1).join("/")].filter(Boolean).join("/"), 2).join("/") + pick(["", "/**", "/**/a", "/*"]);
    const paths = [...new Set(Array.from({ length: 8 }, () => some(10, () => pick(["a", "b", "c", "a", "b", "x", "", ".x"]), 2).join("/")))];
    return { version: 3, pattern, paths };
  }
  if (chance(12)) {
    // `**` between names that start with dots
    const name = () => pick(["a", "b", ".a", ".", "..", "", "x.js", "c"]);
    const pattern = some(5, () => pick(["**", "**", "*", "a", "b", ".a", ".*", "..", ".", "c", "?"]), 1).join("/");
    const paths = [...new Set(Array.from({ length: 8 }, () => some(5, name, 1).join("/")))];
    const options = { ...(chance(30) && { dot: true }), ...(chance(15) && { matchBase: true }) };
    return { version: pick([3, 11]), pattern, ...(Object.keys(options).length > 0 && { options }), paths };
  }
  let pattern = some(chance(55) ? 2 : 4, () => segment(random), 1).join(chance(5) ? "//" : "/");
  if (chance(10)) pattern = pick(["!", "!!", "#", "/", "./", " ", "../"]) + pattern;
  if (chance(5)) pattern += pick(["/", " ", "/**", "/.."]);
  // Version 3 turns `*(*(a))` into a regular expression that keeps V8 busy for minutes
  const version = /[+*]\([^)]*[+*]\(/.test(pattern) ? 11 : pick([3, 11]);
  const options = {
    ...(chance(20) && { dot: true }),
    ...(chance(8) && { nocomment: true }),
    ...(chance(8) && { nonegate: true }),
    ...(chance(12) && { matchBase: true }),
    ...(version === 11 && chance(20) && { nocase: true }),
  };
  const paths = [...new Set(Array.from({ length: 5 }, () => pathFor(random, pattern)))];
  return { version, pattern, ...(Object.keys(options).length > 0 && { options }), paths };
}
