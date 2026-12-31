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
   The repository is public, so no committed file may hold a path of your computer. The scripts write `/recorded-files` and `/tasks/eslint_parity/originals` instead, and a test in `tests.rs` checks every file.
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

A difference can also come from the harness, for example a case that needs a file on disk. Fix the harness in its own commit, and send the main conversation the commit and its cause right away, so nobody fixes it twice. `tasks/eslint_parity/take-harness.sh` brings your checkout up to the shared harness.

## Rules that read files

The tests of a package with `files` in `originals.json` read other files. `node tasks/eslint_parity/copy-case-files.mjs` puts them in `crates/oxc_linter/eslint_parity_files/<package>/`, with small stand-ins for the npm packages they import. The original, `compare.mjs` and `cargo test` all run there. A case names that folder `/recorded-files`.

A rule must not ask the process for its folder in such a case. `settings.eslintParityCase` has `cwd`, and `resolved` with the answers of import resolvers that are JavaScript code.

## Rules that read types

Some originals of `@typescript-eslint` and `@eslint-react` call the TypeScript checker. `tasks/eslint_parity/TYPE-AWARE.md` says why the checker runs inside `oxlint`, and what it costs. The steps above stay the same. What is new:

- Declare `types` after `tokens`. The rule then runs in the pass with types, and `ctx.types()` gives the services. `rules/typescript/no_for_in_array.rs` is the smallest example, `rules/typescript/no_misused_spread.rs` one with options, suggestions and several type questions.
- `ctx.types().ts_node(kind)` is `esTreeNodeToTSNodeMap.get(node)`, and `type_of(expression)` or `type_at(kind)` is `services.getTypeAtLocation(node)`. They skip parentheses, as ESTree does. `name()`, `parent()`, `parameters()` and the like are methods of the TypeScript node.
- `ctx.types().checker()` is the checker. It is a `RefCell`: a second call panics while the first one is still in use. Get the types first, then borrow the checker, and end the borrow before you call a helper that takes `TypeServices`.
- Look at the helpers first. They have the names of the originals: `utils/ts_api_utils.rs` (`tsutils.*`), `utils/type_utils.rs` (`@typescript-eslint/type-utils`), `utils/typescript.rs` (`src/util/`), `utils/typescript_wrapping_fixer.rs` (`getWrappingFixer`).
- Two functions have the name `is_type_flag_set`. The one in `ts_api_utils` only looks at the type itself, the one in `type_utils` at every part of a union. Check which one the original imports.
- Compare types with `==`. It asks for the same type object, like `===` in the original. A set of types that decides about the order of reports or names has to keep the order of the original.
- Put a type into a message with `checker.type_text(ty)`. It writes quotes like TypeScript 6, which the original runs on. The checker follows version 7.
- To ask the original about one program with types: `node tasks/eslint_parity/add-case.mjs <package> <rule> '<code>' '<options>' --typed`.
- `cargo test` has no npm packages. The declarations that recorded cases need from `node`, `react` and others are in `case_projects/types/`, which stands in for `node_modules`. If a case only fails there, copy the missing declaration in.
- A rule that has to know the whole project computes it once with `ctx.types().project_value(…)`, and every file of the project reads the same result. `rules/laststance_react_next/no_single_use_hook_file/` is the example. A recorded case with `project` brings its own files, and the runner writes them to a temp folder.
- If only some options need types, let `needs_types` in `eslint_parity/mod.rs` say so, as for `naming-convention`. With the others, the rule runs in the regular pass and works without a `tsconfig.json`. `ctx.types()` panics there.
- A program where TypeScript 6 and 7 give a node another type can never match. Write it to `not-supported.jsonl`, and name both types in the cause.

## Rules of the React Compiler

The rules of `eslint-plugin-react-hooks` in `rules/react/` that report errors of the React Compiler run `crates/oxc_react_compiler`. That crate follows the main branch of React and has fixes of its own, so it differs from the compiler in the published plugin. Its option `follow_published_compiler` brings the published behavior back. `utils/react_compiler_lint.rs` sets it, and it is off for everybody else. `crates/oxc_react_compiler/AGENTS.md` says not to pin the crate to a published release. That text is for upstream. Here the published plugin is the truth.

- Each difference is one small `if` with that name at its place in the crate, so that merges with upstream stay easy. Do not move or format the code around it.
- With the option off, nothing may change: `cargo test -p oxc_react_compiler` passes with its snapshots as they are.
- With the option on, `lint` also writes the new code and drops it, because the published compiler finds a few errors only there. One of them stands at `Math.floor(date.getTime())`, and the component then loses all its other reports.
- The published compiler also throws errors without a place. The plugin cannot report those, so `process_fn` drops an error without a label.
- `utils/react_compiler_printer.rs` puts the errors into the words of the original.
- After a merge from upstream, look for new differences: search `crates/oxc_react_compiler` for "Unlike the TS implementation", and run its `fixtures/` through both linters. Compare the place with the same function in `tasks/eslint_parity/node_modules/eslint-plugin-react-hooks/cjs/eslint-plugin-react-hooks.development.js`, add the `if`, and record the program with `add-case.mjs`.
- If a place would need a second copy of a whole pass, write the smallest program to `not-supported.jsonl`.

## Ports of libraries

`utils/` ports `code_path`, `ecma_regex`, `esquery`, `js_text`, `minimatch`, `natural_compare`, `node_ignore`, `reference_tracker`, `regexpp`, `scope_manager` and `static_value` from libraries. The cases of rules reach only a part of such a file, so it has cases of its own in `cases/utils/<port>.jsonl`, with the answers of the library.

- `tasks/eslint_parity/library-ports/<port>.mjs` makes inputs and asks the library. `port_cases/<port>.rs` says the same about the port, in the same words.
- After a change to a port: `cargo build -p eslint_parity && node tasks/eslint_parity/library-ports.mjs <port> --seed 2`.
- For the missed mutants of a port: `node tasks/eslint_parity/mutants.mjs --file utils/<port>.rs --jobs 2`, then `node tasks/eslint_parity/library-ports.mjs <port> --kill`.
- To add an input by hand, put it into `library-ports/<port>.kept.jsonl` and run `library-ports.mjs <port> --write`.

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
- Speed counts. The goal is 100 times ESLint. Match on the node type first and leave early. Never build something for the whole file per node. These views are built once per file and shared by all rules: `ctx.source_code()` (tokens, comments, lines), `ctx.scope_manager()` (scopes like `eslint-scope`), `ctx.estree_json()` (ESTree, for `utils/esquery.rs`), `ctx.react()` (components of `eslint-plugin-react` with their props, and the file as ESTree nodes, see `utils/react.rs`).
- ESTree and Oxc trees differ. Oxc has `ParenthesizedExpression` nodes, splits `Property` and `MethodDefinition`, and names assignment targets apart from patterns. Unwrap parentheses where the original would not see them.
- Look names up with `ctx.scope_manager()`, never with `ctx.scoping()`. `utils/variables.rs` has the usual steps from a name to its value. Oxc puts a `var` and a function of a block with the same name in one symbol, and has other scopes for scripts and TypeScript names.
- A name with a type is one `Identifier` in ESTree, up to the end of the type: `a?: string`. Report declared names and parameters with `utils/estree_nodes.rs` (`estree_span`), or with the spans of `ctx.scope_manager()`.
- With `eslintParity`, rules also run on TypeScript that only `tsc` refuses, such as `class A { foo() {} foo() {} }`. `accepted_errors.rs` lists those errors.
- `ctx.diagnostic` hides a report by a disable comment exactly like ESLint. A rule never looks at those comments itself.
- Oxc keeps entities such as `&amp;` in JSX strings and text. ESLint's two parsers decode them, each in its own way. Read such text with `jsx_attribute_text` and `jsx_child_text` of `utils/js_text.rs`, and other strings with `js_text`. Oxc can put a block's function and a `var` of the same name in one binding, ESLint does not. `ctx.scope_manager()` follows ESLint there.
- A fix with several edits needs `with_message`, or debug builds panic. Run `cargo lintgen` again when a rule moves between `run` and `run_once`.
- Look for a helper before writing one: `crate::ast_util`, `crate::utils`, and `utils/` here. It has ports of ESLint's own parts: `scope_manager` (eslint-scope), `code_path` (code path analysis), `esquery` (selectors), `ast_utils` (`astUtils`), `eslint_tokens` (its functions about tokens), `variables` (what a name stands for), `estree_nodes` (ESTree view of a node), `comments`, `static_value` (`getStaticValue` of `@eslint-community/eslint-utils`). After a change to a port of a library, compare it with the library (see below).
- A pattern from a rule option is a JavaScript regular expression. Use `utils/ecma_regex.rs`, never the `regex` crate, which has no lookaround and other meanings for `\w`. Put helpers that several rules of a plugin share in `utils/<plugin>.rs`. `cargo lintgen` lists that file too.
- Upstream may have the same rule already. Leave it alone and add the parity version here under the same name. `options.eslintParity` then prefers yours. Read the upstream rule for how it walks the tree, and call its helpers where they fit, but match the original instead of it.

Doc comment on the rule, in your own words, with these headings: `### What it does`, `### Why is this bad?`, `### Examples` with one **incorrect** and one **correct** block. The search page shows it. Add single-line comments where a branch or loop is not obvious.
