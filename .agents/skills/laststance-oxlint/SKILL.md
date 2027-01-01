---
name: laststance-oxlint
description: "Upkeep of @laststance/oxlint, the fork of Oxlint with more ESLint rules. Use when: a new oxlint release has to go in, or its merge stopped (本家の取り込み, 新しい release); Oxlint now ships a rule or plugin that this fork ported; an ESLint plugin has to be added (plugin を追加)."
---

# Keep @laststance/oxlint up to date

Read the file of your job before you start:

| Job | File |
| --- | --- |
| Take in a release of upstream | [references/take-release.md](references/take-release.md) |
| Upstream ships a rule or plugin that we ported | [references/hand-over.md](references/hand-over.md) |
| Add an ESLint plugin | [references/add-plugin.md](references/add-plugin.md) |

## What holds for every job

- `CLAUDE.md` in the root says what this fork never changes. `npm/laststance-oxlint/check-core.sh` prints nothing if that holds.
- A difference from ESLint that stays is one line in `tasks/eslint_parity/not-supported.jsonl`. `node npm/laststance-oxlint/write-rule-list.mjs` then names it in both READMEs.
- A name in a config means the rule of Oxlint if Oxlint has one. With `options.eslintParity`, it means ours. A rule that a user turned on never disappears.
- Never change an expected value, skip a test, or edit `crates/oxc_linter/src/rules`, `src/generated` or a `mod.rs` in `src/eslint_parity` to get a check green.
- A push to `laststance/oxlint`, and a workflow that publishes, need the word of the owner. Work on a branch in a worktree of its own.

## Before you say that it is done

Run these from the root. Each one ends with exit code 0:

```sh
cargo lintgen && git diff --exit-code
cargo test -p oxc_linter --lib && cargo test -p oxlint && cargo test -p website_linter
npm/laststance-oxlint/check-core.sh
node --test 'npm/laststance-oxlint/*.test.mjs'
cargo build -p eslint_parity -p oxlint && node tasks/eslint_parity/compare.mjs --check
node tasks/eslint_parity/config-names.mjs
```

`compare.mjs` needs the originals. "Set up once" in `crates/oxc_linter/src/eslint_parity/AGENTS.md` installs them, and says how to run cargo on the Mac of the owner. `.github/workflows/laststance_checks.yml` runs all of this and more on GitHub.
