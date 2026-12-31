/**
 * Writes the programs that the property test of a rule starts from.
 *
 * `property.mjs` calls it, and `kill-mutants.mjs` for the rule of each missed mutant.
 */
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { filesFolderOf } from "./case-files.mjs";
import { isFlow, readNotSupported, toRunnerCase } from "./runner-case.mjs";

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

/**
 * Whether a comment such as `/* eslint semi: 0 *\/` sets up the rule. Oxlint only reads the config, so
 * every other option that the property test gives such a program would look like a difference.
 */
const isConfiguredInCode = (code, rule) => [...code.matchAll(/\/\*\s*eslint\s([\s\S]*?)\*\//g)].some(([, settings]) => settings.includes(`${rule}:`) || settings.includes(`${rule}":`));

/**
 * @param name - npm name of the original plugin.
 * @param rule - Name of the rule in that plugin.
 * @returns Path of the file for `eslint_parity_property`.
 */
export function writeSeeds(name, rule) {
  const fileName = name.replace("/", "__");
  const { plugin } = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"))[name];
  const isNotSupported = readNotSupported(name);
  const seeds = readFileSync(join(ROOT, "out/expected", `${fileName}.jsonl`), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line))
    // Huge programs make the search slow and add little
    .filter((testCase) => testCase.rule === rule && !isNotSupported(testCase) && testCase.expected?.reports && !isFlow(testCase) && testCase.code.length < 4000 && !isConfiguredInCode(testCase.code, rule))
    // Babel's parser makes no references for JSX names like `<Comp />`. The parsers of ESLint and
    // typescript-eslint do, and Oxlint stands for those two. Recorded cases keep their own parser.
    .map((testCase) => (/babel|hermes/.test(testCase.language.parser ?? "") ? { ...testCase, language: { ...testCase.language, parser: undefined } } : testCase))
    // A recorded resolver only knows the paths in the program of its test
    .filter((testCase) => !testCase.resolved)
    // Most rules also run on TypeScript, but few of their tests do. The original says what is right there
    .flatMap((testCase) => {
      const { language } = testCase;
      // The parser of typescript-eslint gives a CommonJS file no scope of its own, and a Rust rule cannot
      // know which parser a project uses
      if (language.parser || testCase.filename || testCase.expected.typescript || language.sourceType === "commonjs") return [testCase];
      return [testCase, { ...testCase, language: { ...language, parser: "@typescript-eslint/parser" } }];
    })
    .map((testCase) => {
      const seed = withNewestParser(name, testCase);
      const { expected: _expected, ...original } = seed;
      // `plain` is the path for a program that the original's own parser can read
      return { original, runner: toRunnerCase(name, plugin, seed), plain: toRunnerCase(name, plugin, original).path };
    });
  if (seeds.length === 0) throw new Error(`no recorded cases for ${rule}`);
  mkdirSync(join(ROOT, "out/property"), { recursive: true });
  const seedFile = join(ROOT, "out/property", `${fileName}__${rule.replaceAll("/", "_")}.json`);
  writeFileSync(seedFile, JSON.stringify({ package: name, seeds }));
  return seedFile;
}
