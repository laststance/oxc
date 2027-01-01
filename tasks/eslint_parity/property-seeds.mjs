/**
 * Writes the programs that the property test of a rule starts from.
 *
 * `property.mjs` calls it, and `kill-mutants.mjs` for the rule of each missed mutant.
 */
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parse } from "@typescript-eslint/parser";
import { filesFolderOf } from "./case-files.mjs";
import { NEVER_REPORT, isFlow, readNotSupported, toRunnerCase } from "./runner-case.mjs";

const ROOT = import.meta.dirname;

/**
 * Takes the newest version of ESLint's own parser for rules that read other files.
 *
 * Babel gives another tree: another start of `Program`, and `importKind` in plain JavaScript. With an
 * old `ecmaVersion`, the original refuses to read some of the files, and Oxlint has no such option.
 * The recorded cases still use both.
 */
function withNewestParser(name, testCase) {
  if (!filesFolderOf(name)) return testCase;
  const { ecmaVersion: _ecmaVersion, parser, ...language } = testCase.language;
  // The settings can name a parser for the imported files
  const settings = Object.fromEntries(Object.entries(testCase.settings ?? {}).map(([key, value]) => [
    key,
    /^import(?:-x)?\/parsers$/.test(key) ? Object.fromEntries(Object.entries(value).filter(([name]) => !/babel/.test(name))) : value,
  ]));
  return { ...testCase, settings, language: /babel/.test(parser ?? "") ? language : { ...language, parser } };
}

/** Comments and a line break, which a rule has to step over wherever they stand. */
const FILLERS = ["/* c */", " /* é */ ", "\n", "/** @x */"];
/** Keys under which a node is a name or a pattern, so that parentheses around it change the program. */
const NAME_KEYS = new Set(["key", "id", "property", "name", "label", "local", "imported", "exported", "typeName", "left", "param", "params"]);
/** Keys under which a type stands, where it can have parentheses. */
const TYPE_KEYS = new Set(["typeAnnotation", "returnType", "types", "elementType", "objectType", "indexType", "params"]);

/**
 * @returns A function that gives a number below `limit`. The same text gives the same numbers.
 */
function randomNumbers(text) {
  let state = createHash("sha256").update(text).digest().readUInt32LE(0);
  return (limit) => {
    state = (state + 0x6d2b79f5) | 0;
    let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
    mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
    return Math.floor((((mixed ^ (mixed >>> 14)) >>> 0) / 4294967296) * limit);
  };
}

/** Whether parentheses around a node keep the program the same. */
function takesParentheses(node, parent, key) {
  if (node.type.startsWith("TS") && /(Type|Keyword|TypeReference|TypeLiteral|TypeQuery|TypeOperator)$/.test(node.type)) {
    return parent.type === "TSTypeAnnotation" || TYPE_KEYS.has(key);
  }
  if (!/Expression$|^Identifier$|^Literal$|^TemplateLiteral$/.test(node.type)) return false;
  return !NAME_KEYS.has(key) && !/^TS|Pattern|Specifier|Declaration$/.test(parent.type);
}

/**
 * Puts parentheses around some expressions and types of a program, and comments between some
 * tokens. ESTree has no node for either and the tree of Oxc has, so a rule can tell them apart where
 * its original does not.
 *
 * @returns The new program, or `undefined` if the parser of typescript-eslint refuses it.
 */
function dress(code, jsx, random) {
  const options = { range: true, tokens: true, comment: true, ecmaFeatures: { jsx } };
  try {
    const tree = parse(code, options);
    const ranges = [];
    const walk = (node, parent, key) => {
      if (Array.isArray(node)) return node.forEach((child) => walk(child, parent, key));
      if (typeof node?.type !== "string") return;
      if (parent && takesParentheses(node, parent, key)) ranges.push(node.range);
      for (const [childKey, child] of Object.entries(node)) {
        if (!["parent", "tokens", "comments"].includes(childKey) && child && typeof child === "object") walk(child, node, childKey);
      }
    };
    walk(tree, null, "");
    const inserts = [];
    for (let count = 1 + random(3); count > 0 && ranges.length > 0; count -= 1) {
      const [start, end] = ranges[random(ranges.length)];
      inserts.push([start, "("], [end, ")"]);
    }
    if (random(2) === 0) {
      for (let count = 1 + random(4); count > 0 && tree.tokens.length > 0; count -= 1) {
        inserts.push([tree.tokens[random(tree.tokens.length)].range[0], FILLERS[random(FILLERS.length)]]);
      }
    }
    // From the end, so that earlier places stay where they are
    const dressed = inserts.sort(([a], [b]) => b - a).reduce((text, [at, insert]) => text.slice(0, at) + insert + text.slice(at), code);
    parse(dressed, options);
    return dressed === code ? undefined : dressed;
  } catch {
    return undefined;
  }
}

/**
 * Whether a comment such as `/* eslint semi: 0 *\/` sets up the rule. Oxlint only reads the config, so
 * every other option that the property test gives such a program would look like a difference.
 */
const isConfiguredInCode = (code, rule) => [...code.matchAll(/\/\*\s*eslint\s([\s\S]*?)\*\//g)].some(([, settings]) => settings.includes(`${rule}:`) || settings.includes(`${rule}":`));

/**
 * Whether a report shows a type of more than about 160 characters. TypeScript 6 and 7 shorten the parts of
 * such a type at different places, so many programs made from this one would differ.
 */
const showsLongType = ({ language, expected }) =>
  // Every second part stands between two backticks
  language.typed && expected.reports.some(({ message }) => message.split("`").some((part, index) => index % 2 === 1 && part.length > 160));

/** Languages whose order the port of `localeCompare` has. `auto` is English where the originals run. */
const PORTED_LANGUAGES = new Set(["auto", "en", "cs", "sk"]);

/**
 * Whether an option asks for the order of another language, such as `{ locale: "sv" }`.
 *
 * The port sorts by English rules then, see `not-supported.jsonl`. The recorded cases have names that
 * both languages sort in one way. A program made from them can have others.
 */
const sortsByUnportedLanguage = (options) => options.some((option) => {
  const language = typeof option?.locale === "string" ? option.locale.split(/[-_]/)[0].toLowerCase() : "auto";
  return !PORTED_LANGUAGES.has(language);
});

/**
 * @param name - npm name of the original plugin.
 * @param rule - Name of the rule in that plugin.
 * @param seed - Number of the run, which picks the parentheses and comments.
 * @returns Path of the file for `eslint_parity_property`.
 */
export function writeSeeds(name, rule, seed = "1", parity = true) {
  const fileName = name.replace("/", "__");
  const { plugin } = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"))[name];
  const isNotSupported = readNotSupported(name);
  const seeds = readFileSync(join(ROOT, "out/expected", `${fileName}.jsonl`), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line))
    // Huge programs make the search slow and add little
    .filter((testCase) => testCase.rule === rule && !isNotSupported(testCase) && testCase.expected?.reports && !isFlow(testCase) && testCase.code.length < 4000 && !isConfiguredInCode(testCase.code, rule) && !showsLongType(testCase) && !sortsByUnportedLanguage(testCase.options))
    // A rule that never reports shows what it does in the reports of the rule that it helps
    .filter((testCase) => !testCase.also || NEVER_REPORT.has(rule))
    // Babel's parser makes no references for JSX names like `<Comp />`. The parsers of ESLint and
    // typescript-eslint do, and Oxlint stands for those two. Recorded cases keep their own parser.
    .map((testCase) => (/babel|hermes/.test(testCase.language.parser ?? "") ? { ...testCase, language: { ...testCase.language, parser: undefined } } : testCase))
    // Most rules also run on TypeScript, but few of their tests do. The original says what is right there
    .flatMap((testCase) => {
      const { language } = testCase;
      // The parser of typescript-eslint gives a CommonJS file no scope of its own, and a Rust rule cannot
      // know which parser a project uses
      if (language.parser || testCase.filename || testCase.expected.typescript || language.sourceType === "commonjs") return [testCase];
      return [testCase, { ...testCase, language: { ...language, parser: "@typescript-eslint/parser" } }];
    })
    // Each program once more with parentheses and comments. The number of generated programs stays
    // the same, they start from twice as many
    .flatMap((testCase) => {
      const { language, filename = "" } = testCase;
      const jsx = language.jsx ?? (/typescript/.test(language.parser ?? "") || /\.[cm]?ts$/.test(filename) ? /x$/.test(filename) : true);
      const code = dress(testCase.code, jsx, randomNumbers(`${seed}\0${testCase.code}`));
      return code === undefined ? [testCase] : [testCase, { ...testCase, code }];
    })
    .map((testCase) => {
      const newest = withNewestParser(name, testCase);
      const { expected: _expected, ...original } = newest;
      // `plain` is the path for a program that the original's own parser can read
      return { original, runner: { ...toRunnerCase(name, plugin, newest), eslint_parity: parity }, plain: toRunnerCase(name, plugin, original).path };
    });
  if (seeds.length === 0) throw new Error(`no recorded cases for ${rule}`);
  mkdirSync(join(ROOT, "out/property"), { recursive: true });
  const seedFile = join(ROOT, "out/property", `${fileName}__${rule.replaceAll("/", "_")}.json`);
  writeFileSync(seedFile, JSON.stringify({ package: name, seeds }));
  return seedFile;
}
