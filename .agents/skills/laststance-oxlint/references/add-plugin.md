# Add an ESLint plugin

`tasks/eslint_parity/ROADMAP.md` says which plugin comes next, and what its license has to allow. `crates/oxc_linter/src/eslint_parity/AGENTS.md` says how to port one rule. This file has what a new plugin needs around that.

`<package>` is the npm name, such as `eslint-plugin-no-only-tests`. `<folder>` is the name in Rust, such as `no_only_tests`.

## 1. Record what the original says

1. Run `tasks/eslint_parity/new-worktree.sh <name>` from the main checkout. Its `node_modules` is a link to the one of the main checkout, so give the new worktree its own before you install:
   ```sh
   rm tasks/eslint_parity/node_modules
   cp -Rc <main checkout>/tasks/eslint_parity/node_modules tasks/eslint_parity/node_modules
   pnpm --dir tasks/eslint_parity add <package>@<version> --save-exact --ignore-scripts
   ```
2. Add a line to `tasks/eslint_parity/originals.json`. Copy one that is there. `tests` are the test files in the repository of the plugin.
3. Record the tests and ask the original:
   ```sh
   node tasks/eslint_parity/clone-originals.mjs <package>
   node tasks/eslint_parity/record-tests.mjs <package>
   node tasks/eslint_parity/run-original.mjs <package>
   ```
   Good: `recorded` is about the number of its tests, and `report` is above 0. `recorded 0` means that `tests` match the wrong files.

## 2. Tell the linter about the plugin

In `crates/oxc_linter/src/`:

- `config/plugins.rs`: a constant on the next free bit below ours, and a line in `from_config_name`, `From` and `LintPluginOptionsSchema`. Put each next to ours at the start of the list, never at the end, where upstream adds its own.
- `eslint_parity/disable_comments.rs`: a line in `known_plugin`.
- `config/oxlintrc.rs`: the name in the test that lists all plugins.

A name with `@` also needs a line in `SCOPED` in `tasks/eslint_parity/runner-case.mjs`, and one in `plugin_name` in `tasks/linter_codegen/src/rules_enum.rs`.

After the first rule is there, this names each place that you forgot:

```sh
cargo test -p oxc_linter --lib -- config:: eslint_parity::tests
```

## 3. Port the rules

Take one rule through every step of "Port one rule" in `AGENTS.md`, then the others. `compare.mjs <package>` says `Unknown plugin` until `from_config_name` has the name.

## 4. Write the files that list rules

```sh
node npm/laststance-oxlint/collect-licenses.mjs
cargo build -p eslint_parity -p website_linter
node tasks/eslint_parity/compare.mjs --check && node tasks/eslint_parity/rule-data.mjs
node npm/laststance-oxlint/write-rule-list.mjs
target/debug/website_linter schema-json
pnpm --filter oxlint-app generate-config-types
INSTA_UPDATE=always cargo test -p website_linter
```

They write the license notices, the rule search, the lists in both READMEs, the schema and the types of a config. Then run the checks in `SKILL.md`.
