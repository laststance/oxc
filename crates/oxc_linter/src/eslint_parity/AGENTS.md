# ESLint parity rules

A rule in `rules/<plugin>/<rule>.rs` reports exactly what its published ESLint original reports. Message, start, end, fix result and suggestions are all equal. "Close enough" is a failure.

`crate::rules` stays identical to upstream Oxlint. Do not edit files there, and do not edit `src/generated/` or any `mod.rs` in this folder by hand.

## Port one rule

Run everything from the repository root. Run cargo as `~/.cargo/bin/cargo` with `CARGO_NET_OFFLINE=true`. The `cargo` alias goes through a firewall that has killed long builds, and offline mode keeps unchecked packages out.

1. Read the original: `tasks/eslint_parity/originals/<package with / as __>/`. The code that npm ships, in `tasks/eslint_parity/node_modules/<package>/`, wins if the two differ.
2. Read what the tests expect: `node tasks/eslint_parity/compare.mjs <package> <rule> --show 5`.
3. Add `rules/<plugin>/<rule>.rs`. Use `rules/eslint/no_debugger.rs` (AST only) or `rules/eslint/rest_spread_spacing.rs` (tokens, options, fix) as the pattern. Then run `cargo lintgen`, which lists the new file.
4. Build and compare. A rebuild takes about 10 seconds on an idle machine, and minutes on a busy one.
   ```sh
   cargo build -p eslint_parity && node tasks/eslint_parity/compare.mjs <package> <rule> --show 3
   ```
5. When every case is equal, compare 10,000 generated programs with the original:
   ```sh
   node tasks/eslint_parity/property.mjs <package> <rule>
   ```
   Half of the programs are read as TypeScript, also for rules whose tests are all JavaScript, because the rule runs there too. Changes add types and `eslint-disable` comments.
   Each difference is printed and saved to `tasks/eslint_parity/counterexamples/`. Fix the rule, then run it again with `--seed 2` and `--seed 3`. Repeat until three new seeds find nothing. If a saved program can never match, take its line out of `counterexamples/` and write it to `not-supported.jsonl` with the cause.
   The property test only reuses options of recorded cases. Try the other option shapes yourself with `node tasks/eslint_parity/add-case.mjs <package> <rule> '<code>' '<options>'`, which asks the original and keeps the case. Look at `meta.schema` and its `default` values, which ESLint fills in.
6. Write the fixed cases and the snapshot:
   ```sh
   node tasks/eslint_parity/run-original.mjs <package> --rule <rule>
   node tasks/eslint_parity/write-cases.mjs <package> <rule>
   INSTA_UPDATE=always cargo test -p oxc_linter --lib eslint_parity::rules::<plugin>::<rule>
   INSTA_UPDATE=no cargo test -p oxc_linter --lib eslint_parity
   ```
   `<rule>` in the test filter is the module name with underscores. With dashes it runs 0 tests and still says `ok`.
7. `cargo fmt`, and `cargo clippy -p oxc_linter` without a warning in your files. Then commit that one rule. `cargo lintgen` lists every rule file in the folder, so move unfinished ones aside first: `feat(linter): add <plugin>/<rule> ESLint parity rule`.

`cargo mutants --in-place` leaves a changed binary in `target/debug`. Run `touch` on the rule file and build again before you trust `compare.mjs`.

## What counts as done

A rule is done when steps 4, 5 and 6 pass. Never delete a case, change an expected value, add a skip, or special-case a test's exact text. If a rule cannot match, write the smallest program that shows it, and the cause, as one line to `tasks/eslint_parity/not-supported.jsonl`: `{"package","rule","code","options","cause"}`. "Hard" is not a cause. A parser difference that no rule code can reach is one.

`neverEqual` in `originals.json` names a rule that differs on programs nobody can list one by one. `prettier/prettier` is the only one: `oxc_formatter` differs from Prettier on purpose. CI runs no property test for it and only counts its differences on real repositories. Its cause in `not-supported.jsonl` has the measured rate.

A difference can also come from the harness, for example a case that needs a file on disk. Fix the harness in its own commit, and send the main conversation the commit and its cause right away, so nobody fixes it twice. `tasks/eslint_parity/take-harness.sh` brings your checkout up to the shared harness.

## Rules that read files

The tests of a package with `files` in `originals.json` read other files. `node tasks/eslint_parity/copy-case-files.mjs` puts them in `crates/oxc_linter/eslint_parity_files/<package>/`, with small stand-ins for the npm packages they import. The original, `compare.mjs` and `cargo test` all run there. A case names that folder `/recorded-files`.

A rule must not ask the process for its folder in such a case. `settings.eslintParityCase` has `cwd`, and `resolved` with the answers of import resolvers that are JavaScript code.

## Writing the rule

- Follow the control flow of the original. Rebuild its quirks and bugs too, and mark a surprising one with a one-line comment.
- Message text is the original's, with the same quotes. `OxcDiagnostic::warn(text).with_label(span)`, without help or extra labels.
- `RuleEnum` must stay 16 bytes, so a rule struct with options holds `Box<Config>`.
- Accept every option shape that the original's schema accepts. Use `config = Config` with a `JsonSchema` type.
- `with_fix` output is compared after it is applied, so cover the same range as the original when text can sit in between.
- Suggestions need `with_message` with the original's text. Declare `suggestion`, or `fix_suggestion` for rules that do both.
- Declare `tokens` to call `ctx.source_code()`. It mirrors ESLint's `SourceCode`. Without that keyword the parser collects no tokens and no other rule pays for them.
- ESLint counts columns in UTF-16 units. Use `source_code.column_of` when a rule compares columns.
- `context.cwd` and `process.cwd()` are `ctx.cwd()`, never `std::env::current_dir()`. An editor starts one process for several projects.
- Speed counts. The goal is 100 times ESLint. Match on the node type first and leave early. Never build something for the whole file per node. These views are built once per file and shared by all rules: `ctx.source_code()` (tokens, comments, lines), `ctx.scope_manager()` (scopes like `eslint-scope`), `ctx.estree_json()` (ESTree, for `utils/esquery.rs`).
- ESTree and Oxc trees differ. Oxc has `ParenthesizedExpression` nodes, splits `Property` and `MethodDefinition`, and names assignment targets apart from patterns. Unwrap parentheses where the original would not see them.
- Look names up with `ctx.scope_manager()`, never with `ctx.scoping()`. Oxc puts a `var` and a function of a block with the same name in one symbol, and has other scopes for scripts and TypeScript names.
- A name with a type is one `Identifier` in ESTree, up to the end of the type: `a?: string`. Report declared names and parameters with `utils/estree.rs` (`estree_span`), or with the spans of `ctx.scope_manager()`.
- With `eslintParity`, rules also run on TypeScript that only `tsc` refuses, such as `class A { foo() {} foo() {} }`. `accepted_errors.rs` lists those errors.
- `ctx.diagnostic` hides a report by a disable comment exactly like ESLint. A rule never looks at those comments itself.
- Oxc keeps entities such as `&amp;` in JSX strings and text. ESLint's two parsers decode them, each in its own way. Read such text with `jsx_attribute_text` and `jsx_child_text` of `utils/js_text.rs`, and other strings with `js_text`. Oxc can put a block's function and a `var` of the same name in one binding, ESLint does not. `ctx.scope_manager()` follows ESLint there.
- A fix with several edits needs `with_message`, or debug builds panic. Run `cargo lintgen` again when a rule moves between `run` and `run_once`.
- Look for a helper before writing one: `crate::ast_util`, `crate::utils`, and `utils/` here. It has ports of ESLint's own parts: `scope_manager` (eslint-scope), `code_path` (code path analysis), `esquery` (selectors), `ast_utils` (`astUtils`), `estree_nodes` and `estree` (ESTree view of a node), `comments`, `static_value` (`getStaticValue` of `@eslint-community/eslint-utils`), `text_diff` (`prettier-linter-helpers`), `prettier_config` (`resolveConfig` and `getFileInfo` of `prettier`), `prettier_format` (`oxc_formatter` with embedded languages). After a change to that one, `node tasks/eslint_parity/static-value.mjs --seed 2` compares it with the original on generated programs.
- A pattern from a rule option is a JavaScript regular expression. Use `utils/ecma_regex.rs`, never the `regex` crate, which has no lookaround and other meanings for `\w`. Put helpers that several rules of a plugin share in `utils/<plugin>.rs`. `cargo lintgen` lists that file too.
- Upstream may have the same rule already. Leave it alone and add the parity version here under the same name. `options.eslintParity` then prefers yours. Read the upstream rule for how it walks the tree, and call its helpers where they fit, but match the original instead of it.

Doc comment on the rule, in your own words, with these headings: `### What it does`, `### Why is this bad?`, `### Examples` with one **incorrect** and one **correct** block. The search page shows it. Add single-line comments where a branch or loop is not obvious.
