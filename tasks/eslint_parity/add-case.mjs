/**
 * Adds a program that the original tests lack, for example to catch a missed mutant.
 *
 * `node add-case.mjs <package> <rule> '<code>' ['<options JSON>'] [--ts] [--script] [--typed] [--file name.tsx] [--project '<files JSON>'] [--parser <name>] [--ecma-version <number>] [--lib '<names JSON>']`.
 * `--script` makes the code a script, where top-level names are globals. Without it, it is a module, or
 * CommonJS in a `.cjs` file, as ESLint and Oxlint read that extension.
 * `--typed` puts the code into the TypeScript project of the original's own tests. `--project` gives the
 * case a project of its own: the text of each file by its path, such as `{"tsconfig.json": "{}"}`.
 * `--parser` names another parser, such as `@babel/eslint-parser`. `--ecma-version` is the option of ESLint.
 * `--lib` is `parserOptions.lib` of typescript-eslint, such as `["dom"]`.
 * The expected result still comes from the original, so this only takes the code. If the original refuses
 * the options, the case checks that Oxlint refuses them too.
 */
import { join } from "node:path";
import { addCounterexample } from "./case-files.mjs";
import { lintWithOriginal } from "./lint-original.mjs";
import { PROJECTS } from "./runner-case.mjs";

const args = process.argv.slice(2);
const typescript = args.includes("--ts") && args.splice(args.indexOf("--ts"), 1).length > 0;
const script = args.includes("--script") && args.splice(args.indexOf("--script"), 1).length > 0;
const typed = args.includes("--typed") && args.splice(args.indexOf("--typed"), 1).length > 0;
const at = args.indexOf("--file");
const filename = at < 0 ? undefined : args.splice(at, 2)[1];
const projectAt = args.indexOf("--project");
const files = projectAt < 0 ? undefined : JSON.parse(args.splice(projectAt, 2)[1]);
const parserAt = args.indexOf("--parser");
const parser = parserAt < 0 ? typescript && "@typescript-eslint/parser" : args.splice(parserAt, 2)[1];
const versionAt = args.indexOf("--ecma-version");
const ecmaVersion = versionAt < 0 ? undefined : Number(args.splice(versionAt, 2)[1]);
const libAt = args.indexOf("--lib");
const lib = libAt < 0 ? undefined : JSON.parse(args.splice(libAt, 2)[1]);
const [name, rule, code, options = "[]"] = args;
/** The folder that `lint-original.mjs` replaces with the one it writes the files to. */
const PROJECT = "/recorded-project";
const testCase = files ? {
  rule, code, cwd: PROJECT, options: JSON.parse(options), filename: join(PROJECT, filename), settings: {},
  language: { parser: "@typescript-eslint/parser", globals: {}, env: {}, typed: true, parserOptions: { projectService: true, tsconfigRootDir: PROJECT } },
  project: { ...files, [filename]: code },
} : {
  rule, code, options: JSON.parse(options), ...(filename && { filename }), settings: {},
  language: typed ? {
    parser: "@typescript-eslint/parser", globals: {}, env: {}, typed: true,
    parserOptions: { projectService: true, tsconfigRootDir: join(import.meta.dirname, "originals", name.replace("/", "__"), PROJECTS[name]) },
  } : { ...(parser && { parser }), ...(ecmaVersion && { ecmaVersion }), jsx: true, sourceType: script ? "script" : /\.cjs$/.test(filename ?? "") ? "commonjs" : "module", globals: {}, parserOptions: { ...(lib && { lib }) } },
};
const result = await lintWithOriginal(name, testCase);
console.log(JSON.stringify(result, null, 2));
if (!result.reports && !result.refused) process.exit(1);
addCounterexample(name, testCase, "add-case.mjs");
