/**
 * Adds a program that the original tests lack, for example to catch a missed mutant.
 *
 * `node add-case.mjs <package> <rule> '<code>' ['<options JSON>'] [--ts] [--file name.tsx]
 * [--settings '<JSON>']`.
 * The expected result still comes from the original, so this only takes the code.
 */
import { createHash } from "node:crypto";
import { appendFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { lintWithOriginal } from "./lint-original.mjs";

const args = process.argv.slice(2);
const typescript = args.includes("--ts") && args.splice(args.indexOf("--ts"), 1).length > 0;
const flag = (name) => {
  const at = args.indexOf(name);
  return at < 0 ? undefined : args.splice(at, 2)[1];
};
const filename = flag("--file");
const settings = JSON.parse(flag("--settings") ?? "{}");
const [name, rule, code, options = "[]"] = args;
const testCase = {
  rule, code, options: JSON.parse(options), ...(filename && { filename }), settings,
  language: { ...(typescript && { parser: "@typescript-eslint/parser" }), jsx: true, sourceType: "module", globals: {}, parserOptions: {} },
};
const result = await lintWithOriginal(name, testCase);
console.log(JSON.stringify(result, null, 2));
if (!result.reports) process.exit(1);
const id = createHash("sha256").update(JSON.stringify(testCase)).digest("hex").slice(0, 16);
const folder = join(import.meta.dirname, "counterexamples");
mkdirSync(folder, { recursive: true });
appendFileSync(join(folder, `${name.replace("/", "__")}.jsonl`), `${JSON.stringify({ id, ...testCase, kind: "linter", from: "add-case.mjs" })}\n`);
