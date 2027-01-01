# Take in a release of upstream

GitHub does this by itself: `.github/workflows/laststance_follow_upstream.yml` looks for a release every three hours, merges it, runs every check and publishes. Help it if it stopped, or if the owner does not want to wait. It can only publish once npm has the package. As long as `npm view @laststance/oxlint version` says E404, the owner has to publish first, with `npm/laststance-oxlint/stage-first-release.sh`.

`<tag>` is the tag of upstream, such as `oxlint_v1.101.0`.

## 1. See where it stands

Run this in a checkout that has the newest `laststance/oxlint`:

```sh
GITHUB_REPOSITORY=laststance/oxc npm/laststance-oxlint/find-release.sh
gh issue list --repo laststance/oxc --state open --search "was not published in:title"
```

| Script | Issue | What to do |
| --- | --- | --- |
| `already at …` | none | Nothing. The fork has the newest release |
| a tag | none | The next run takes it. To be faster, go to 2 |
| `<tag> failed before` | `<tag> was not published` | Go to 3 |
| `already at …` | `<tag> was not published` | The merge is in, but npm does not have it. Go to 3 |

## 2. Start the workflow

```sh
gh workflow run laststance_follow_upstream.yml --repo laststance/oxc --ref laststance/oxlint -f dry_run=true
```

With `dry_run=true` it merges and checks. `upstream/<tag>` then has the result, and nothing else changes. Without it, the run also moves `laststance/oxlint` and publishes to npm, so ask the owner first. `-f tag=<tag>` also takes a release that has an open issue.

After a green dry run, step 7 of "Finish a merge by hand" takes that merge. A dry run that fails opens no issue. Read its log as in 3.

## 3. Read the issue

Look at the newest comment. It names the workflow that stopped, the result of each job, and the run. The log: `gh run view <run> --repo laststance/oxc --log-failed`.

| Workflow | Failed job | What to do |
| --- | --- | --- |
| Follow upstream oxlint | `merge` | Finish the merge by hand |
| | `push`, and the issue has a number of cases per rule | The release changed the answers of more recorded cases than `CLAUDE.md` allows. See "Too many new differences" |
| | `push`, without such numbers | The log names a file that a merge must leave alone. Merge by hand without that change |
| | `checks` | See below |
| | `release` | The checks passed. Step 7 of "Finish a merge by hand" |
| Release @laststance/oxlint | any | `laststance/oxlint` has the merge already. Fix the cause there, or if it was outside of this repository, ask the owner and run `gh run rerun <run> --repo laststance/oxc --failed` |

If `checks` failed, look at the last run of `laststance_checks.yml` on `laststance/oxlint`:

- The same job fails there: the merge is not the cause. Fix it on `laststance/oxlint` and close the issue. The next run merges again from the start.
- It passes there: fix the merge. Make the worktree of step 1 below from `origin/upstream/<tag>`, commit the fix on top, and go on with step 5.

The workflow leaves the release alone while the issue is open. Once you close it, the next run overwrites `upstream/<tag>`.

### Too many new differences

`upstream/<tag>` has the merge. In a worktree of it, `git diff HEAD^1 -- crates/oxc_linter/src/eslint_parity/cases/react crates/oxc_linter/src/eslint_parity/cases/prettier` shows the cases that left. Ask the original and our rule about some of each rule, and tell the owner in plain words what users will see: reports that are gone, new ones, or only other words. Fix on our side what a whole class of programs needs. If the owner accepts the rest, go on with step 5 of "Finish a merge by hand". If not, leave the issue open.

## Finish a merge by hand

An open issue `<tag> was not published` keeps the workflow away. If there is none, open it: `GITHUB_REPOSITORY=laststance/oxc npm/laststance-oxlint/open-issue.sh "<tag> was not published" "Somebody merges it by hand."`

1. Get the release and a worktree. Run this in the main checkout, with the newest `laststance/oxlint`. It has the originals, see "Set up once" in `crates/oxc_linter/src/eslint_parity/AGENTS.md`:
   ```sh
   git fetch https://github.com/oxc-project/oxc.git refs/tags/<tag>:refs/tags/<tag>
   git fetch origin
   tasks/eslint_parity/new-worktree.sh <tag> upstream/<tag> origin/laststance/oxlint
   ```
   It prints the new folder. Go there.
2. `npm/laststance-oxlint/merge-upstream.sh <tag>`. It needs Docker. It takes our side for workflows, scripts and this skill, and the side of upstream for the core, and writes generated files again. Leave all of those alone.
   - Exit code 0: it made the commit. Go to step 5.
   - Exit code 2: a conflict is left, or the build broke. The end of the output says which.
   - Exit code 1: git could not start, or a check refused the result. The output says which. After a fix, go to step 4.
3. Resolve what `git diff --name-only --diff-filter=U` names. `git diff <tag>...HEAD -- <file>` shows what this fork added there. Keep that, and take the rest from upstream.
   - `defined multiple times` in `config/plugins.rs`: upstream has a plugin of ours now. Delete our constant there and our lines for it in `from_config_name`, `From` and `LintPluginOptionsSchema`. Keep the ones of upstream.
   - Upstream changed an API that our rules call: change our rules. Do not add a copy of the old API.
   - A rule can only match its original with another core: accept the difference, as `CLAUDE.md` says. The workflow refuses that line in `not-supported.jsonl`, so it only goes in by hand.

   Run cargo as `npm/laststance-oxlint/upstream-cargo.sh`, for example `npm/laststance-oxlint/upstream-cargo.sh check -p oxc_linter`.
4. `git add` the files, then run `npm/laststance-oxlint/merge-upstream.sh --finish`. It commits and prints `chore: merge upstream <tag>`. If it refuses, the end of its output says what to change.
5. Run the checks in `SKILL.md`, and push. If the release brought new crates, cargo needs the network once: `cargo fetch`. If the release changed `oxc_formatter` or `oxc_react_compiler`, rules in `runsCore` of `originals.json` can differ in other cases than before. The script has moved those into `tasks/eslint_parity/core-differences.json` and says how many in the commit message. If the number is high, look at some of them, and fix on our side what a whole class of programs needs. The branch only holds attempts, so an older one may go:
   ```sh
   git push --force origin upstream/<tag>
   gh workflow run laststance_checks.yml --repo laststance/oxc --ref upstream/<tag> -f deep=false
   ```
6. `node npm/laststance-oxlint/now-in-oxlint.mjs origin/laststance/oxlint` names the rules of ours that upstream ships now. If it prints something, go on with [hand-over.md](hand-over.md).
7. When the run of step 5 is green, ask the owner. This moves `laststance/oxlint` to the checked commit and starts the release, which publishes:
   ```sh
   GITHUB_REPOSITORY=laststance/oxc npm/laststance-oxlint/take-merge.sh <tag> <commit> laststance/oxlint
   ```
   If it prints `moved on`, run `git merge origin/laststance/oxlint` and go back to step 5. Never squash or rebase the merge, or the next one conflicts everywhere.
8. When `npm view @laststance/oxlint version` shows the new version, close the issue and remove the worktree.
