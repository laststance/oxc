# @laststance/oxlint

One package with [Oxlint](https://oxc.rs/docs/guide/usage/linter) and the ESLint rules that Oxlint does not have yet, all in Rust. It replaces the `oxlint` package. Your config, CLI flags, output and editor setup keep working.

Oxlint takes in more ESLint plugins over time. Until it has the ones that you use, this package runs them next to the rules of Oxlint. Once Oxlint ships a rule, its version becomes the default here too, and an option keeps the behavior of ESLint.

- **Install and use it**: [npm/laststance-oxlint/README.md](../npm/laststance-oxlint/README.md)
- **Find a rule**: https://laststance.github.io/oxc/
- **Report a rule that differs from ESLint**: [open an issue](https://github.com/laststance/oxc/issues) with the code, the config and the version of the plugin

## How this repository relates to Oxc

It holds all of [oxc-project/oxc](https://github.com/oxc-project/oxc) at the newest `oxlint` release, plus our rules. A workflow looks for a new `oxlint` release every 3 hours and merges it. Unreleased commits of Oxc wait for their release, because this package promises the output of the `oxlint` release with the same version.

Please report problems with Oxlint itself, the parser, the formatter or the other tools to Oxc.

| Folder | What we added |
| --- | --- |
| [`crates/oxc_linter/src/eslint_parity`](../crates/oxc_linter/src/eslint_parity) | The rules, their helpers and their test cases. `AGENTS.md` there explains how to port a rule |
| [`crates/oxc_type_aware`](../crates/oxc_type_aware) | Types for the rules, read with [tsrs](https://crates.io/crates/tsrs_checker) |
| [`tasks/eslint_parity`](../tasks/eslint_parity) | Comparisons with the ESLint originals, and [the roadmap](../tasks/eslint_parity/ROADMAP.md) |
| [`npm/laststance-oxlint`](../npm/laststance-oxlint) | The npm package and its release |
| [`website/laststance`](../website/laststance) | The rule search |

## License

MIT, like Oxc. [`ESLINT-RULES-LICENSE`](../ESLINT-RULES-LICENSE) holds the notices of the plugins that the rules come from.
