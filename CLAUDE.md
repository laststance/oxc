@AGENTS.md

# This fork: never rewrite Oxlint's core

`@laststance/oxlint` is Oxlint with more ESLint rules built in, until Oxlint has them itself. Following upstream comes before being equal to the original ESLint plugins.

- **Do not replace or change the core.** The core is every crate that Oxlint is built on, such as `oxc_parser`, `oxc_ast`, `oxc_semantic`, `oxc_formatter` and `oxc_react_compiler`. Their files stay the same as in the upstream release.
- **Accept the difference.** If a rule can only be equal to the original after a change to the core, leave the core alone. Write the smallest program that differs, and the cause, into `tasks/eslint_parity/not-supported.jsonl`. The docs then list the rule as not supported.
- **Our code has its own place:** `crates/oxc_linter/src/eslint_parity/`. Elsewhere in `oxc_linter`, only change what it takes to register, configure and run our rules.
- **A merge conflict in the core:** take the file of upstream.
- **A limit for new differences.** A change of the core can change the answers of the rules that run it (`runsCore` in `tasks/eslint_parity/originals.json`: the React Compiler rules and `prettier/prettier`). A merge of upstream accepts up to 50 such recorded cases by itself. With more than 50, publish nothing. Open an issue with the number of cases per rule, and let the owner decide. `npm/laststance-oxlint/push-merge.sh` does that, and `LIMIT` in `tasks/eslint_parity/core-differences.mjs` is the number.
