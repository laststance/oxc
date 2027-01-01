# Take in a release of upstream

GitHub does this by itself: `.github/workflows/laststance_follow_upstream.yml` looks for a release every three hours, merges it, runs every check and publishes. Help it only if it stopped, or if the owner does not want to wait.

## See where it stands

```sh
GITHUB_REPOSITORY=laststance/oxc npm/laststance-oxlint/find-release.sh
```

| It prints | Meaning |
| --- | --- |
| `already at 1.100.0` | The fork has the newest release. Nothing to do |
| `oxlint_v1.101.0` | The next run takes this one |
| `… failed before, close its issue to try again` | Read that issue |

## Start the workflow

```sh
gh workflow run laststance_follow_upstream.yml --repo laststance/oxc --ref laststance/oxlint -f dry_run=true
```

With `dry_run=true` it merges and checks, and the branch `upstream/<tag>` has the result. Without it, the run also moves `laststance/oxlint` and publishes to npm. `-f tag=oxlint_v1.101.0` picks a release, also one with an open issue.

## Read the issue

A run that stopped opens the issue `<tag> was not published`. The line `Results:` names the job that failed, and `Run:` has its log.

| Failed job | What to do |
| --- | --- |
| `merge` | Claude could not end it. Finish the merge by hand, see below |
| `push` | The log names a file that a merge must leave alone. Merge by hand without that change |
| `checks` | The branch `upstream/<tag>` has the merge. Fix it there |
| `build`, `package`, `publish` | `laststance/oxlint` has the merge already. Choose "Re-run failed jobs" in that run |

The workflow leaves the release alone while the issue is open. Once it is closed, the next run merges again from the start and overwrites `upstream/<tag>`. So close it after a fix on `laststance/oxlint`, or if the cause was outside of this repository.

## Finish a merge by hand

Do this while the issue is open, or a scheduled run works on the same branch. It needs Docker, because the code of upstream only runs in a container.

1. Get the release and a branch:
   ```sh
   git fetch https://github.com/oxc-project/oxc.git refs/tags/<tag>:refs/tags/<tag>
   git fetch origin laststance/oxlint
   git worktree add -b upstream/<tag> ../oxc-worktrees/<tag> origin/laststance/oxlint
   ```
2. In that folder, run `npm/laststance-oxlint/merge-upstream.sh <tag>`. Exit code 0: it made the commit, go to step 5. Exit code 2: a conflict or a broken build is left.
   It has already taken our side for workflows, scripts and this skill, and upstream's side for the core. It writes generated files again. Leave all of those alone.
3. Resolve what `git diff --name-only --diff-filter=U` names. `git diff <tag>...HEAD -- <file>` shows what this fork added there. Keep that, and take the rest from upstream.
   - `defined multiple times` in `config/plugins.rs`: upstream has a plugin of ours now. Delete our constant there and our lines for it in `from_config_name`, `From` and `LintPluginOptionsSchema`. Keep the ones of upstream.
   - Upstream changed an API that our rules call: change our rules. Do not add a copy of the old API.
   - A rule can only match its original with another core: accept the difference, as `CLAUDE.md` says.

   Run cargo as `npm/laststance-oxlint/upstream-cargo.sh`, for example `npm/laststance-oxlint/upstream-cargo.sh check -p oxc_linter`.
4. `git add` the files, then run `npm/laststance-oxlint/merge-upstream.sh --finish`. It commits and prints `chore: merge upstream <tag>`. If it refuses, its last lines name the file and the fix.
5. Run the checks in `SKILL.md`.
6. `node npm/laststance-oxlint/now-in-oxlint.mjs HEAD^1` names the rules of ours that upstream ships now. If it prints something, go on with [hand-over.md](hand-over.md).
7. Push the branch and let GitHub check it:
   ```sh
   git push origin upstream/<tag>
   gh workflow run laststance_checks.yml --repo laststance/oxc --ref upstream/<tag> -f deep=false
   ```
   When that run is green, ask the owner. Then this moves `laststance/oxlint` to the merge and starts the release, which publishes:
   ```sh
   GITHUB_REPOSITORY=laststance/oxc npm/laststance-oxlint/take-merge.sh <tag> <commit> laststance/oxlint
   ```
   Never squash or rebase the merge. Git would then not know that the fork has the release, and the next one would conflict everywhere.
