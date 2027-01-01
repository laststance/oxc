# ESLint parity rules

A rule in `rules/<plugin>/<rule>.rs` reports exactly what its published ESLint original reports. Message, start, end, fix result, suggestions and the range of each edit are all equal. "Close enough" is a failure.

`crate::rules` stays identical to upstream Oxlint. Do not edit files there, and do not edit `src/generated/` or any `mod.rs` in this folder by hand.

## Set up once

Run every command from the repository root.

- In a new clone, install the originals, record their tests, and ask the originals for their answers. It takes a while and needs the network. The CI job "Run the ESLint originals" runs the same commands.
  ```sh
  pnpm --dir tasks/eslint_parity install --ignore-scripts --frozen-lockfile
  pnpm --dir tasks/eslint_parity/type-aware-process install --ignore-scripts --frozen-lockfile
  node tasks/eslint_parity/clone-originals.mjs
  node tasks/eslint_parity/record-tests.mjs
  node tasks/eslint_parity/run-original.mjs
  cargo build -p eslint_parity
  ```
- With such a clone, `tasks/eslint_parity/new-worktree.sh <name>` makes a checkout of its own for each worker, with all of that in it, on the branch `port/<name>`.
- On the owner's Mac, run cargo as `~/.cargo/bin/cargo` with `CARGO_NET_OFFLINE=true`. The plain name goes through a firewall that has killed long builds.
- Several workers share one computer. Put your own files into a new folder from `mktemp -d`, never under a fixed name in `/tmp`, and stop only processes that you started.

## Port one rule

`<package>` is the npm name, such as `eslint` or `@typescript-eslint/eslint-plugin`. `<rule>` has dashes in every command but the test filter of step 6.

1. Read the original: `tasks/eslint_parity/originals/<package with / as __>/`. The code that npm ships, in `tasks/eslint_parity/node_modules/<package>/`, wins if the two differ.
2. Read what its tests expect: `node tasks/eslint_parity/compare.mjs <package> <rule> --show 5`. If upstream has the rule, `got` shows what that one reports.
3. Add `rules/<plugin>/<rule>.rs`, with underscores. Copy `rules/eslint/no_debugger.rs` (AST only) or `rules/eslint/rest_spread_spacing.rs` (tokens, options, fix). Then run `cargo lintgen`, which lists the new file. Run it again when the rule looks at another kind of node or moves between `run` and `run_once`, or the linter does not call it there.
4. Build and compare. A rebuild takes 10 seconds on an idle machine, and minutes on a busy one.
   ```sh
   cargo build -p eslint_parity && node tasks/eslint_parity/compare.mjs <package> <rule> --show 3
   ```
5. When every case is equal, compare 10,000 generated programs with the original:
   ```sh
   node tasks/eslint_parity/property.mjs <package> <rule>
   ```
   It saves each difference to `tasks/eslint_parity/counterexamples/`. Fix the rule, then run it with `--seed 2`, `--seed 3` and so on, until three new seeds find nothing.
   It only uses options of recorded cases. Try the other option shapes in `meta.schema` yourself:
   ```sh
   node tasks/eslint_parity/add-case.mjs <package> <rule> '<code>' '[<options>]'
   ```
6. Ask the original about the new cases. `compare.mjs` does not see them before that. Then write the recorded cases and the snapshot:
   ```sh
   node tasks/eslint_parity/run-original.mjs <package> --rule <rule>
   node tasks/eslint_parity/compare.mjs <package> <rule> --show 3
   node tasks/eslint_parity/write-cases.mjs <package> <rule>
   INSTA_UPDATE=always cargo test -p oxc_linter --lib eslint_parity::rules::<plugin>::<rule_with_underscores>
   INSTA_UPDATE=no cargo test -p oxc_linter --lib eslint_parity
   ```
   With dashes the filter finds 0 tests, and cargo still says `ok`.
   These commands pick the rule without a config. The next one turns it on in `.oxlintrc.json`, by each name that users of ESLint write:
   ```sh
   cargo build -p oxlint && node tasks/eslint_parity/config-names.mjs <rule>
   ```
7. Run `cargo fmt`, and `cargo clippy -p oxc_linter` until it has no warning in your files.
8. Check that the recorded cases notice changes in your code:
   ```sh
   checkout="$(mktemp -d)/oxc"
   node tasks/eslint_parity/mutants.mjs --file rules/<plugin>/<rule>.rs --jobs 2 --checkout "$checkout"
   git worktree remove --force "$checkout"
   ```
   It needs `cargo-mutants`, and builds the linter once in that folder. For each missed mutant, add a case that catches it. If none can, write the mutant and the cause to `tasks/eslint_parity/equivalent-mutants.jsonl`: `{"mutant","why"}`.
9. Commit that one rule: `feat(linter): add <plugin>/<rule> ESLint parity rule`. `cargo lintgen` lists every rule file in the folder, so move unfinished ones away before you run it for the commit.

## What counts as done

A rule is done when steps 4 to 8 pass. Never delete a case, change an expected value, add a skip, or special-case a test's exact text.

If a program can never match, write the smallest one that shows it as one line to `tasks/eslint_parity/not-supported.jsonl`: `{"package","rule","code","options","cause"}`. Take it out of `counterexamples/` if the property test saved it there. "Hard" is not a cause. A parser difference that no rule code can reach is one. `tasks/eslint_parity/KNOWN-DIFFERENCES.md` lists those that concern all rules.

The repository is public. No committed file may hold a path of your computer. The scripts write `/recorded-files` and `/tasks/eslint_parity/originals` instead, and a test in `tests.rs` looks through every file.

A difference can also come from the harness in `tasks/eslint_parity/` or `case.rs`. Fix it in a commit of its own, and tell the others right away, so nobody fixes it twice. `tasks/eslint_parity/take-harness.sh` brings your checkout up to the shared harness.

## Writing the rule

- Oxlint lints files in several threads. What a rule keeps for the next file has to be right for every file, so put all that the answer depends on into the key: the folder that asks, the parser, the settings. After a change to such a cache: `cargo build -p oxlint && node tasks/eslint_parity/same-every-run.mjs`. Originals often get this wrong. We give the answer that a file gets when it is linted first.
The declaration:

- `RuleEnum` stays at 16 bytes, so a rule struct has at most 8. Put options into `Box<Config>`.
- Accept every option shape that the original's schema accepts, with its `default` values. Use `config = Config` with a `JsonSchema` type.
- Declare `tokens` to call `ctx.source_code()`, which mirrors ESLint's `SourceCode`. A debug build stops with a clear text if it is missing. Declare `fix`, `suggestion` or `fix_suggestion` for what the rule offers.
- The doc comment has these headings, in your own words: `### What it does`, `### Why is this bad?`, `### Examples` with one **incorrect** and one **correct** block. The search page shows it.

Reports:

- Follow the control flow of the original. Rebuild its quirks and bugs too, and mark a surprising one with a one-line comment, like any branch or loop that is not obvious.
- Message text is the original's, with the same quotes: `OxcDiagnostic::warn(text).with_label(span)`, without help or extra labels.
- A fix covers the range of the original, from the first edit to the last, also where an edit there is empty. In one pass, `--fix` leaves out a fix that touches another, so a shorter one can break code together with another rule. Suggestions, and fixes with several edits, need `with_message`.
- `ctx.diagnostic` hides a report by a disable comment exactly like ESLint. A rule never looks at those comments itself.
- ESLint counts columns in UTF-16 units. Use `source_code.column_of` when a rule compares columns.

The tree and names:

- ESTree and Oxc trees differ. Oxc has nodes for parentheses around values and types, splits `Property` and `MethodDefinition`, and names assignment targets apart from patterns. `utils/estree_nodes.rs` has the ESTree view: `parent` skips parentheses, and `estree_span` reaches to the end of a type, as in `a?: string`. `key_span` gives the place of `a` in `{ [(a)]: b }`, where `key.span()` has the parentheses.
- Look names up with `ctx.scope_manager()`, never with `ctx.scoping()`, which has other scopes for scripts, blocks and TypeScript names. `utils/variables.rs` has the usual steps from a name to its value.
- Oxc keeps entities such as `&amp;` in JSX strings and text. ESLint's two parsers decode them, each in its own way. Read such text with `jsx_attribute_text` and `jsx_child_text` of `utils/js_text.rs`, and other strings with `js_text`.
- A pattern from an option is a JavaScript regular expression. Use `utils/ecma_regex.rs`, never the `regex` crate, which has no lookaround and other meanings for `\w`.
- `context.cwd` and `process.cwd()` are `ctx.cwd()`, never `std::env::current_dir()`. An editor starts one process for several projects.
- With `eslintParity`, rules also run on TypeScript that only `tsc` refuses, such as `class A { foo() {} foo() {} }`. `accepted_errors.rs` lists those errors, and `node tasks/eslint_parity/early-errors.mjs` compares the list with the original.

Speed counts. The goal is 100 times ESLint. Match on the node type first and leave early. `cargo lintgen` reads the node types from the start of `run` and only calls the rule for those. If the rule has `NODE_TYPES: None` in `src/generated/rule_runner_impls.rs`, it runs on every node, so begin with `if !matches!(node.kind(), AstKind::A(_) | AstKind::B(_)) { return; }`. Never build something for the whole file per node. These views are built once per file for all rules: `ctx.source_code()`, `ctx.scope_manager()`, `ctx.estree_json()` (ESTree, for `utils/esquery.rs`), and `ctx.react()` (components of `eslint-plugin-react`). They cost the most, so leave a file that cannot have a report before you ask for one, as with `ctx.may_have_components()`. Such a check must never be wrong when it says no. Compare the reports of the build before and after on every target too: 10,000 generated programs missed a wrong check that one real file showed.

Look for a helper before you write one. The first lines of each file in `utils/` say what it has:

- `ast_utils`, `eslint_tokens`, `automatic_semicolons`, `constant_expressions`, `same_reference` and `comments` have the functions of ESLint's `astUtils`.
- `scope_manager`, `code_path`, `regexpp`, `reference_tracker` and `static_value` (`getStaticValue`) are ports of the libraries that rules import. After a change to one, see "Ports of libraries".
- `typescript` has `src/util/` of `@typescript-eslint/eslint-plugin`, and `member_names` its names of members.
- `typescript_extends`, `magic_numbers`, `restricted_imports` and others have the check of a core rule that `eslint/<rule>` and `typescript/<rule>` both call.
- `rule_options`, `minimatch`, `matches_glob` (`path.matchesGlob`), `node_path` and `collation` (`localeCompare`) are for options, paths and sorting.
- `text_diff` (`prettier-linter-helpers`), `prettier_config`, `picomatch` (the globs of its `overrides`) and `prettier_format` are for `prettier/prettier`.

Put a helper into the file of its topic, or into `utils/<plugin>.rs`, once two rules need it. If upstream has the rule already, leave that one alone and add yours under the same name. `options.eslintParity` then prefers yours.

## Rules that read files

The tests of a package with `files` in `originals.json` read other files. `node tasks/eslint_parity/copy-case-files.mjs` puts them in `crates/oxc_linter/eslint_parity_files/<package>/`, with small stand-ins for the npm packages they import. The original, `compare.mjs` and `cargo test` all run there. A case names that folder `/recorded-files`.

A rule must not ask the process for its folder in such a case. `settings.eslintParityCase` has `cwd`, and `resolved` with the answers of import resolvers that are JavaScript code.

Oxlint lints files in several threads. What a rule keeps for the next file has to be right for every file, so put all that the answer depends on into the key: the folder that asks, the parser, the settings. After a change to such a cache: `cargo build -p oxlint && node tasks/eslint_parity/same-every-run.mjs`. Originals often get this wrong. We give the answer that a file gets when it is linted first.

## Rules that read types

Some originals of `@typescript-eslint` and `@eslint-react` call the TypeScript checker. `tasks/eslint_parity/TYPE-AWARE.md` says why the checker runs inside `oxlint`, and what it costs. The steps above stay the same. What is new:

- Declare `types` after `tokens`. The rule then runs in the pass with types, and `ctx.types()` gives the services. `rules/typescript/no_for_in_array.rs` is the smallest example, `rules/typescript/no_misused_spread.rs` one with options, suggestions and several type questions.
- `ctx.types().ts_node(kind)` is `esTreeNodeToTSNodeMap.get(node)`, and `type_of(expression)` or `type_at(kind)` is `services.getTypeAtLocation(node)`. They skip parentheses, as ESTree does. `name()`, `parent()`, `parameters()` and the like are methods of the TypeScript node.
- `ctx.types().checker()` is the checker. It is a `RefCell`: a second call panics while the first one is still in use. Get the types first, then borrow the checker, and end the borrow before you call a helper that takes `TypeServices`.
- Look at the helpers first. They have the names of the originals: `utils/ts_api_utils.rs` (`tsutils.*`), `utils/type_utils.rs` (`@typescript-eslint/type-utils`), `utils/typescript.rs` (`src/util/`), `utils/typescript_wrapping_fixer.rs` (`getWrappingFixer`).
- Two functions have the name `is_type_flag_set`. The one in `ts_api_utils` only looks at the type itself, the one in `type_utils` at every part of a union. Check which one the original imports.
- List the properties of a type with `get_properties` of `utils/ts_api_utils.rs`. For a union, the checker follows version 7 and leaves out some that version 6 has, such as those of `a` in `a ?? {}`.
- Compare types with `==`. It asks for the same type object, like `===` in the original. A set of types that decides about the order of reports or names has to keep the order of the original.
- Put a type into a message with `checker.type_text(ty)`. It writes quotes like TypeScript 6, which the original runs on. The checker follows version 7.
- To ask the original about one program with types: `node tasks/eslint_parity/add-case.mjs <package> <rule> '<code>' '<options>' --typed`.
- `cargo test` has no npm packages. The declarations that recorded cases need from `node`, `react` and others are in `case_projects/types/`, which stands in for `node_modules`. If a case only fails there, copy the missing declaration in.
- A rule that has to know the whole project computes it once with `ctx.types().project_value(…)`, and every file of the project reads the same result. That takes long, so `type_aware.rs` does it on one thread before the rule runs. Name the rule in `needs_project` in `eslint_parity/mod.rs`, and in the visitor of `type_aware.rs`. `rules/laststance_react_next/no_single_use_hook_file/` is the example. A recorded case with `project` brings its own files, and the runner writes them to a temp folder.
- If only some options need types, let `needs_types` in `eslint_parity/mod.rs` say so, as for `naming-convention`. With the others, the rule runs in the regular pass and works without a `tsconfig.json`. `ctx.types()` panics there.
- `type_aware.rs` runs the rules for the CLI and the language server. A recorded case takes a shorter way, so test what depends on the run in `project_runs.rs`: several files, disable comments, the text of an editor, syntax errors, `--threads`. Both `cargo test` and `mutants.mjs` run those tests.
- A program where TypeScript 6 and 7 give a node another type can never match. Write it to `not-supported.jsonl`, and name both types in the cause.

## Rules that run a core crate

The rules of `eslint-plugin-react-hooks` in `rules/react/` that report errors of the React Compiler run `crates/oxc_react_compiler`, and `prettier/prettier` runs `crates/oxc_formatter`. Both crates belong to upstream and differ from the published compiler and from Prettier on purpose. `CLAUDE.md` forbids a change to them, so the rules that can differ are in `runsCore` of `tasks/eslint_parity/originals.json`.

- Handle a difference on our side if that works for a whole class of programs. The files `utils/react_compiler_*.rs` do that for the React Compiler, see below. `utils/prettier_layout.rs` changes the formatted text where Prettier has another layout.
- Do not write a second copy of a pass of the compiler or of a printer.
- `node tasks/eslint_parity/compare.mjs <package> --accept` writes the recorded cases that still differ to `core-differences.json`. Every other case has to stay equal. Write one line per cause, with the smallest program, to `not-supported.jsonl`. Both READMEs list these causes.
- After a merge of upstream that changed one of the crates, run `--accept` again and look at the number of ids in the diff.

### The React Compiler

`crates/oxc_react_compiler` follows the main branch of React and has fixes of its own, so it differs from the compiler in the published plugin. Here the published plugin is the truth, and the files `utils/react_compiler_*.rs` close the gap from our side:

- `_lint.rs` reads the options, and knows the programs that the parsers of the original refuse.
- `_runs.rs` runs the crate. One run is enough for most files. `Compiler::finish` has the other runs in their order.
- `_rewrite.rs` changes a copy of the program for a run. Each node keeps its range, so an error of the copy is right for the file. To refuse syntax that the crate reads, put `yield` in its place: both compilers report that, and `Rewrites::restore` writes the message of the original. `find_refused_units` has the code at which the published compiler stops, so a function loses its other errors.
- `_refs.rs`, `_dependencies.rs` and `_memoization.rs` have the checks that differ most, for refs, missing dependencies and memoized values.
- `_places.rs` goes from the places of the crate to the ones of the original, which are often longer.
- `_printer.rs` puts the errors into the words of the original.

What to know:

- `oxc_react_compiler::lint` stops before it writes the new code. The published compiler finds a few errors only there, and the component then loses all its other reports. So we call `compile_with_outcomes` with `no_emit`. If the crate fails there and the original does not, `place_lost_errors` takes the errors of `lint`.
- The published compiler also throws errors without a place. The plugin cannot report those, and the function then has no report at all.
- Never copy a pass of the compiler. Let the crate answer for another program, or find the code in the tree.
- A check has to hold for every program. Ask the original about more programs than the recorded ones, with `property.mjs` and on real code with `compare-targets.mjs`.
- After a merge from upstream, look for new differences: search the crate for "Unlike the TS implementation", and run `compare.mjs eslint-plugin-react-hooks`. Two messages have the number of a kind of instruction in them, see `START_MEMOIZE` in `_places.rs`.

## Ports of libraries

`utils/` ports `code_path`, `collation`, `config_comment`, `ecma_regex`, `esquery`, `js_date`, `js_number`, `js_text`, `json_error`, `matches_glob`, `minimatch`, `natural_compare`, `node_ignore`, `picomatch`, `prettier_config`, `prettier_format`, `reference_tracker`, `regexpp`, `scope_manager`, `static_value` and `text_diff`. The cases of rules reach only a part of such a file, so it has cases of its own in `cases/utils/<port>.jsonl`, with the answers of the library.

- `tasks/eslint_parity/library-ports/<port>.mjs` makes inputs and asks the library. `port_cases/<port>.rs` says the same about the port, in the same words.
- After a change to a port: `cargo build -p eslint_parity && node tasks/eslint_parity/library-ports.mjs <port> --seed 2`.
- For the mutants of a port: `node tasks/eslint_parity/mutants.mjs --file utils/<port>.rs --jobs 2 --build-only`, then `node tasks/eslint_parity/library-ports.mjs <port> --screen`, then `mutants.mjs` again without `--build-only`.
- To add an input by hand, put it into `library-ports/<port>.kept.jsonl` and run `library-ports.mjs <port> --write`.
