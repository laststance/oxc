/**
 * Adds a program that the original tests lack, for example to catch a missed mutant.
 *
 * `node add-case.mjs <package> <rule> '<code>' ['<options JSON>'] [--ts] [--script] [--typed] [--file name.tsx]`.
 * `--script` makes the code a script, where top-level names are globals. Without it, it is a module.
 * `--typed` puts the code into the TypeScript project of the original's own tests.
 * The expected result still comes from the original, so this only takes the code.
 */
import { createHash } from "node:crypto";
import { appendFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { lintWithOriginal } from "./lint-original.mjs";
import { PROJECTS } from "./runner-case.mjs";

const args = process.argv.slice(2);
const typescript = args.includes("--ts") && args.splice(args.indexOf("--ts"), 1).length > 0;
const script = args.includes("--script") && args.splice(args.indexOf("--script"), 1).length > 0;
const typed = args.includes("--typed") && args.splice(args.indexOf("--typed"), 1).length > 0;
const at = args.indexOf("--file");
const filename = at < 0 ? undefined : args.splice(at, 2)[1];
const [name, rule, code, options = "[]"] = args;
const testCase = {
  rule, code, options: JSON.parse(options), ...(filename && { filename }), settings: {},
  language: typed ? {
    parser: "@typescript-eslint/parser", globals: {}, env: {}, typed: true,
    parserOptions: { projectService: true, tsconfigRootDir: join(import.meta.dirname, "originals", name.replace("/", "__"), PROJECTS[name]) },
  } : { ...(typescript && { parser: "@typescript-eslint/parser" }), jsx: true, sourceType: script ? "script" : "module", globals: {}, parserOptions: {} },
};
const result = await lintWithOriginal(name, testCase);
console.log(JSON.stringify(result, null, 2));
if (!result.reports) process.exit(1);
const id = createHash("sha256").update(JSON.stringify(testCase)).digest("hex").slice(0, 16);
const folder = join(import.meta.dirname, "counterexamples");
mkdirSync(folder, { recursive: true });
appendFileSync(join(folder, `${name.replace("/", "__")}.jsonl`), `${JSON.stringify({ id, ...testCase, kind: "linter", from: "add-case.mjs" })}\n`);
