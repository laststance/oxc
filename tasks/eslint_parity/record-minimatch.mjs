/**
 * Records what both versions of `minimatch` say about random patterns.
 *
 * `node record-minimatch.mjs [--count 1500] [--seed 1]` prints one case per line. The test in
 * `utils/minimatch.rs` reads the output from `crates/oxc_linter/eslint_parity_files/minimatch.jsonl`,
 * or from the file that `MINIMATCH_CASES` names. Run it after an original gets another version.
 */
import { createRequire } from "node:module";
import { join } from "node:path";

const args = process.argv.slice(2);
const flag = (name, fallback) => (args.includes(name) ? Number(args[args.indexOf(name) + 1]) : fallback);
/** Loads the version that a package brings along. */
const minimatchOf = (name) => createRequire(join(import.meta.dirname, "node_modules", name, "package.json"))("minimatch").Minimatch;
const Version3 = minimatchOf("eslint-plugin-import");
const Version11 = minimatchOf("eslint-plugin-import-x");

let state = flag("--seed", 1);
/** The same seed gives the same cases, so the file only changes on purpose. */
const random = () => {
  state = (state + 0x6d2b79f5) | 0;
  let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
  mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
  return ((mixed ^ (mixed >>> 14)) >>> 0) / 2 ** 32;
};
const pick = (from) => from[Math.floor(random() * from.length)];
const list = (max, item) => Array.from({ length: 1 + Math.floor(random() * max) }, item);

// Common segments most of the time, and odd ones to find where the versions differ
const COMMON = ["a", "b", "*", "**", "foo", "*.js", "?", "..", ".", "", "*.{js,ts}", "{a,b}", ".a", "*.*", "@a", "src"];
const ODD = ["a", "b", "ab", ".", "*", "?", "foo", "js", "-", "_", " ", "@", "[ab]", "[!a]", "[^a]", "[a-c]", "[[:alpha:]]", "{a,b}", "{a,b*}", "{1..3}", "{a..c}", "{01..3}", "!(a)", "!(a|b)", "@(a|b)", "*(a|b)", "+(ab)", "?(a)", "!(a).js", "@(!(a)|b)", "*.js", "**", "\\*", "\\", "[", "]", "{", "}", "(", ")", "|", ",", "!", "#", "$", "+", "{a}", "{}", "a{,b}", "{a,{b,c}}", "{{1..3}", "{{a,b}}", "{a..", "..b}", "${a,b}", "{a{1..2}}", "{+1..3}", "{1..5..2}", "{b}..", "{}", ",a}"];
const NAMES = ["a", "b", "ab", "foo", "foo.js", "a.js", "b.ts", ".a", ".a.js", "bar", "..", ".", "", "1", "2", "@a", "src", "c", "aa", "-", "*", "a b", "{a}", "!", "#a", "$a", "(a)", "ba", "a,b", "[a]", "\\"];
const OPTIONS = [{}, { dot: true }, { nocomment: true }, { matchBase: true }, { dot: true, nocomment: true }, { dot: true, matchBase: true }, { dot: true, nocomment: true, nonegate: true }];

const pattern = () => {
  const segments = list(4, () => (random() < 0.7 ? pick(COMMON) : list(3, () => pick(ODD)).join("")));
  const prefix = random() < 0.08 ? "!" : random() < 0.03 ? "#" : "";
  return prefix + (random() < 0.25 ? "/" : "") + segments.join("/");
};
const path = () => (random() < 0.25 ? "/" : "") + list(4, () => pick(NAMES)).join("/");
/** A path that has a chance to match, because random ones rarely do. */
const pathLike = (glob) => glob.replace(/^!/, "").replaceAll("**", () => pick(["a/b", "a", ".a", "b/.a/c"])).replaceAll("*", () => pick(["ab", "a", ""])).replaceAll("?", "a").replace(/\{([^,{}]*),[^{}]*\}/g, "$1").replace(/[!@+](\(|$)/g, "").replace(/\((\w+)(\|\w+)?\)/g, "$1");

/** Gives nothing if the version throws for the pattern. */
const attempt = (run) => {
  try {
    return run();
  } catch {
    return undefined;
  }
};

for (let count = flag("--count", 1500); count > 0; count--) {
  const glob = pattern();
  const options = pick(OPTIONS);
  const paths = [...list(4, path), pathLike(glob), pathLike(glob)];
  const version3 = attempt(() => new Version3(glob, options));
  const regex = attempt(() => version3.makeRe());
  const version11 = attempt(() => new Version11(glob, options));
  console.log(JSON.stringify({
    pattern: glob,
    options,
    paths,
    version_3: attempt(() => paths.map((file) => version3.match(file))),
    regex: attempt(() => paths.map((file) => regex.test(file))),
    version_11: attempt(() => paths.map((file) => version11.match(file))),
  }));
}
