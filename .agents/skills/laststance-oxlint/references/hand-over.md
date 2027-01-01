# Upstream ships a rule or plugin that we ported

## See what moved

```sh
node npm/laststance-oxlint/now-in-oxlint.mjs <commit before the merge>
```

It prints nothing if nothing moved. Else it names each rule, the options that the rule of Oxlint does not take, and a fix that is gone or new. `laststance_release.yml` puts the same text into the release notes, so users read about it. Do not write it a second time.

## What needs no work

- The name means the rule of Oxlint now, and `options.eslintParity` keeps ours. `cargo lintgen` gives our rules the plugin name of upstream.
- `merge-upstream.sh` takes the rule off the list in both READMEs, and writes the data of the rule search and the schema again.
- `jsPlugins` with the name of a plugin that upstream has now is an error that says how to rename it. Upstream does the same.

## Try it

Write a config for each rule that moved, and run `target/debug/oxlint -c <config> <file>` after `cargo build -p oxlint`:

| Config | Good result |
| --- | --- |
| The rule, without `eslintParity` | The message of `crates/oxc_linter/src/rules/<plugin>/<rule>.rs` |
| The same with `"options": { "eslintParity": true }` | The message of our port |
| Another rule of the plugin, which upstream lacks | The config loads, and our rule reports |
| An option from the list above, without `eslintParity` | An error that names the option |

## Delete a port

Our port may only go when the rule of upstream gives the answer of the original in every recorded case and in the generated programs. One command tells, in about two minutes:

```sh
cargo build -p eslint_parity && node tasks/eslint_parity/compare.mjs --no-longer-needed
```

`every port is still needed` is what it says today. Then delete nothing. Upstream reads disable comments in another way than ESLint, so also a rule with equal cases differs there.

If it names a port one day, ask the owner first. `compare.mjs --check` refuses a rule without a port, and two ports can share code, as `import-x/exports-last` uses `import/exports-last`.
