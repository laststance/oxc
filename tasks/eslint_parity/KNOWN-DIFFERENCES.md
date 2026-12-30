# Known differences from ESLint

These come from the parser or the CLI, so no rule can remove them. Differences of single rules are in `not-supported.jsonl`. The comparison counts programs that Oxc cannot parse apart, never as a pass.

| What | ESLint | `@laststance/oxlint` with `eslintParity` |
| --- | --- | --- |
| A file with a byte order mark | Columns on line 1 count from behind the mark | Columns on line 1 are one higher in the CLI output. The comparison corrects for this. |
| A report that ends at column 0, or behind the last line | Prints that position | Prints the same place as the end of the line before, or the end of the file |
| A report on line 0, which some rules give without `strictNullChecks` | Prints line 0 | Prints line 1, column 1 |
| `await (x)` at the top of a TypeScript file without imports, linted with types | TypeScript reads a call of `await`. Another `await x` in the file does not change that. | Reads a call too, but not if the file also has an `await x`. The comparison counts such a program as one that Oxc cannot parse. |
| Flow syntax | Works with the Babel or Hermes parser | Not supported, Oxc does not parse Flow |
| Code that TypeScript rejects but typescript-eslint parses, such as `<div style={} />` | Runs the rules | Reports the parse error |
| `languageOptions.sourceType: "script"` for a `.js` file | Reads a script | Reads a module first, and a script only if that fails |
| `languageOptions.ecmaVersion` | Some rules follow it | Rules read `settings.languageOptions.ecmaVersion` |
| Top-level `await (` before other statements in a TypeScript file without imports | The TypeScript parser can list a statement twice, so a rule reports it twice | Reports it once |
| `await` as a name in a TypeScript file that also has a top-level `await` | Reads both | Reads the whole file as a script, so `await (x)` is a call |
