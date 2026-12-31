/**
 * Tests the scripts that take an upstream release into this fork, without GitHub, npm or a Rust build.
 *
 * `laststance_checks.yml` runs it, by hand it is `node --test 'npm/laststance-oxlint/*.test.mjs'`. Every test gets a
 * Git repository of its own, and a folder in front of `PATH` with stand-ins for `gh` and `cargo`.
 */
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, beforeEach, test } from "node:test";

const SCRIPTS = ["find-release.sh", "open-issue.sh", "take-merge.sh", "merge-upstream.sh"];

/** Keeps issues and started workflows in `gh.json`, and runs `--jq` through the real `jq`. */
const FAKE_GH = `#!/usr/bin/env node
const { readFileSync, writeFileSync } = require("node:fs");
const { execFileSync } = require("node:child_process");
const args = process.argv.slice(2);
const state = JSON.parse(readFileSync(process.env.GH_STATE, "utf8"));
const flag = (name) => args[args.indexOf(name) + 1];
const print = (value) => {
  const text = JSON.stringify(value);
  process.stdout.write(args.includes("--jq") ? execFileSync("jq", ["-r", flag("--jq")], { input: text, encoding: "utf8" }) : text);
};
const command = args.slice(0, 2).join(" ");
if (state.down) {
  console.error("HTTP 502");
  process.exit(1);
} else if (command === "api repos/oxc-project/oxc/releases?per_page=50") print(state.releases);
else if (command === "issue list") print(state.issues.filter(({ open }) => open));
else if (command === "issue create") state.issues.push({ number: state.issues.length + 1, title: flag("--title"), open: true, comments: [] });
else if (command === "issue comment") state.issues[args[2] - 1].comments.push(flag("--body"));
else if (command === "workflow run") state.started.push(args.slice(2).join(" "));
else throw new Error("unknown command: gh " + args.join(" "));
writeFileSync(process.env.GH_STATE, JSON.stringify(state));
`;

let place;
let fork;
let env;

const git = (cwd, ...args) => execFileSync("git", args, { cwd, env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
const write = (root, path, text) => {
  mkdirSync(dirname(join(root, path)), { recursive: true });
  writeFileSync(join(root, path), text);
};
const commit = (root, message) => {
  git(root, "add", "-A");
  git(root, "commit", "-q", "-m", message);
  return git(root, "rev-parse", "HEAD");
};
/** Runs a script of the fork, and never throws, because tests look at the exit code. */
const run = (script, ...args) => spawnSync(join(fork, "npm/laststance-oxlint", script), args, { cwd: fork, env, encoding: "utf8" });
const readState = () => JSON.parse(readFileSync(env.GH_STATE, "utf8"));
const setState = (change) => writeFileSync(env.GH_STATE, JSON.stringify({ ...readState(), ...change }));
const fakeProgram = (name, text) => {
  write(place, `bin/${name}`, text);
  chmodSync(join(place, "bin", name), 0o755);
};
const release = (tag_name, more = {}) => ({ tag_name, draft: false, prerelease: false, ...more });

beforeEach(() => {
  place = mkdtempSync(join(tmpdir(), "follow-upstream-"));
  fork = join(place, "fork");
  env = {
    ...process.env,
    PATH: `${join(place, "bin")}:${process.env.PATH}`,
    GH_STATE: join(place, "gh.json"),
    GITHUB_REPOSITORY: "laststance/oxc",
    GIT_CONFIG_GLOBAL: "/dev/null",
    GIT_AUTHOR_NAME: "test",
    GIT_AUTHOR_EMAIL: "test@example.com",
    GIT_COMMITTER_NAME: "test",
    GIT_COMMITTER_EMAIL: "test@example.com",
  };
  writeFileSync(env.GH_STATE, JSON.stringify({ releases: [], issues: [], started: [] }));
  fakeProgram("gh", FAKE_GH);
  fakeProgram("cargo", "#!/bin/bash\nexit 0\n");

  // The fork starts from oxlint_v1.100.0 and adds its own files
  mkdirSync(fork);
  git(fork, "init", "-q", "-b", "laststance/oxlint");
  write(fork, ".github/workflows/ci.yml", "upstream: 1.100.0\n");
  write(fork, "crates/oxc_linter/src/rules.rs", "rules of 1.100.0\n");
  write(fork, "crates/oxc_linter/src/config.rs", "a\nb\nc\n");
  commit(fork, "release: oxlint_v1.100.0");
  git(fork, "branch", "upstream-main");
  for (const script of SCRIPTS) {
    mkdirSync(join(fork, "npm/laststance-oxlint"), { recursive: true });
    cpSync(join(import.meta.dirname, script), join(fork, "npm/laststance-oxlint", script));
  }
  write(fork, "npm/laststance-oxlint/version.json", '{ "upstream": "1.100.0", "revision": 2 }\n');
  write(fork, ".github/workflows/laststance.yml", "ours\n");
  commit(fork, "feat: our additions");
});

afterEach(() => rmSync(place, { recursive: true, force: true }));

/** Commits `files` on top of the last upstream release and tags them as `oxlint_v1.101.0`. */
const releaseUpstream = (files) => {
  git(fork, "switch", "-q", "upstream-main");
  for (const [path, text] of Object.entries(files)) write(fork, path, text);
  commit(fork, "release: oxlint_v1.101.0");
  git(fork, "tag", "oxlint_v1.101.0");
  git(fork, "switch", "-q", "laststance/oxlint");
};

test("find-release.sh names the newest stable oxlint release that the fork does not have", () => {
  // Arrange
  setState({ releases: [
    release("oxfmt_v0.86.0"),
    release("oxlint_v1.102.0", { draft: true }),
    release("oxlint_v1.102.0-beta.1", { prerelease: true }),
    release("oxlint_v1.101.0"),
    release("oxlint_v1.100.0"),
  ] });

  // Act
  const result = run("find-release.sh");

  // Assert
  assert.equal(result.stdout, "oxlint_v1.101.0\n");
  assert.equal(result.status, 0);
});

test("find-release.sh names nothing when the fork has the newest release", () => {
  // Arrange
  setState({ releases: [release("oxlint_v1.100.0")] });

  // Act
  const result = run("find-release.sh");

  // Assert
  assert.equal(result.stdout, "");
  assert.equal(result.status, 0);
});

test("find-release.sh never goes back to an older version, such as a late patch of 1.99", () => {
  // Arrange
  setState({ releases: [release("oxlint_v1.99.1"), release("oxlint_v1.100.0")] });

  // Act
  const result = run("find-release.sh");

  // Assert
  assert.equal(result.stdout, "");
  assert.equal(result.status, 0);
});

test("find-release.sh takes the tag that a person asked for, even after a failure", () => {
  // Arrange
  setState({ issues: [{ number: 1, title: "oxlint_v1.101.0 was not published", open: true, comments: [] }] });

  // Act
  const result = run("find-release.sh", "oxlint_v1.101.0");

  // Assert
  assert.equal(result.stdout, "oxlint_v1.101.0\n");
});

test("find-release.sh names nothing for a tag that the fork took while the run waited", () => {
  // Arrange: the fork stands on 1.100.0

  // Act
  const result = run("find-release.sh", "oxlint_v1.100.0");

  // Assert
  assert.equal(result.stdout, "");
  assert.equal(result.status, 0);
});

test("find-release.sh fails when upstream has no oxlint release, so a changed tag name does not stay unseen", () => {
  // Arrange
  setState({ releases: [release("oxfmt_v0.86.0")] });

  // Act
  const result = run("find-release.sh");

  // Assert
  assert.equal(result.status, 1);
});

test("find-release.sh fails when GitHub does not answer", () => {
  // Arrange
  setState({ down: true });

  // Act
  const result = run("find-release.sh");

  // Assert
  assert.notEqual(result.status, 0);
  assert.equal(result.stdout, "");
});

test("a release that failed is left alone until a person closes its issue", () => {
  // Arrange
  setState({ releases: [release("oxlint_v1.101.0")] });
  run("open-issue.sh", "oxlint_v1.101.0 was not published", "Results: checks failure");

  // Act
  const whileOpen = run("find-release.sh");
  setState({ issues: readState().issues.map((issue) => ({ ...issue, open: false })) });
  const afterClose = run("find-release.sh");

  // Assert
  assert.equal(whileOpen.stdout, "");
  assert.equal(afterClose.stdout, "oxlint_v1.101.0\n");
});

test("a second failure of one release adds a comment, not a second issue", () => {
  // Arrange
  run("open-issue.sh", "oxlint_v1.101.0 was not published", "first run");

  // Act
  const result = run("open-issue.sh", "oxlint_v1.101.0 was not published", "second run");

  // Assert
  assert.equal(result.status, 0);
  assert.deepEqual(readState().issues, [{ number: 1, title: "oxlint_v1.101.0 was not published", open: true, comments: ["second run"] }]);
});

/** Gives the fork a remote, and returns a checked merge that waits to be taken. */
const makeCheckedMerge = () => {
  const origin = join(place, "origin.git");
  git(place, "init", "-q", "--bare", origin);
  git(fork, "remote", "add", "origin", origin);
  git(fork, "push", "-q", "origin", "laststance/oxlint");
  git(fork, "switch", "-q", "-c", "upstream/oxlint_v1.101.0");
  write(fork, "merged.txt", "1.101.0\n");
  const merge = commit(fork, "chore: merge upstream oxlint_v1.101.0");
  git(fork, "switch", "-q", "laststance/oxlint");
  return { origin, merge };
};
const RELEASE = "laststance_release.yml --repo laststance/oxc --ref upstream/oxlint_v1.101.0 -f publish=true";

test("take-merge.sh moves the branch to the checked merge and starts the release of that commit", () => {
  // Arrange
  const { origin, merge } = makeCheckedMerge();

  // Act
  const result = run("take-merge.sh", "oxlint_v1.101.0", merge, "laststance/oxlint");

  // Assert
  assert.equal(result.status, 0, result.stderr);
  assert.equal(git(origin, "rev-parse", "laststance/oxlint"), merge);
  assert.deepEqual(readState().started, [RELEASE]);
});

test("take-merge.sh publishes nothing when the branch got a commit that no check saw", () => {
  // Arrange
  const { origin, merge } = makeCheckedMerge();
  write(fork, "other.txt", "a commit of somebody else\n");
  const other = commit(fork, "fix: something");
  git(fork, "push", "-q", "origin", "laststance/oxlint");

  // Act
  const result = run("take-merge.sh", "oxlint_v1.101.0", merge, "laststance/oxlint");

  // Assert
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /::warning::laststance\/oxlint moved on/);
  assert.equal(git(origin, "rev-parse", "laststance/oxlint"), other);
  assert.deepEqual(readState().started, []);
});

test("take-merge.sh still starts the release when a first run stopped after the push", () => {
  // Arrange
  const { merge } = makeCheckedMerge();
  setState({ down: true });
  const first = run("take-merge.sh", "oxlint_v1.101.0", merge, "laststance/oxlint");
  setState({ down: false });

  // Act
  const second = run("take-merge.sh", "oxlint_v1.101.0", merge, "laststance/oxlint");

  // Assert
  assert.notEqual(first.status, 0);
  assert.equal(second.status, 0, second.stderr);
  assert.deepEqual(readState().started, [RELEASE]);
});

test("merge-upstream.sh takes the release but keeps our workflows, which Actions may not change", () => {
  // Arrange
  releaseUpstream({
    ".github/workflows/ci.yml": "upstream: 1.101.0\n",
    ".github/workflows/new.yml": "a new workflow of upstream\n",
    "crates/oxc_linter/src/rules.rs": "rules of 1.101.0\n",
  });

  // Act
  const result = run("merge-upstream.sh", "oxlint_v1.101.0");

  // Assert
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.equal(git(fork, "diff", "--name-only", "HEAD^1", "HEAD", "--", ".github/workflows"), "");
  assert.equal(existsSync(join(fork, ".github/workflows/new.yml")), false);
  assert.equal(readFileSync(join(fork, "crates/oxc_linter/src/rules.rs"), "utf8"), "rules of 1.101.0\n");
  assert.deepEqual(JSON.parse(readFileSync(join(fork, "npm/laststance-oxlint/version.json"), "utf8")), { upstream: "1.101.0", revision: 0 });
  assert.equal(git(fork, "rev-parse", "HEAD^2"), git(fork, "rev-parse", "oxlint_v1.101.0"));
  assert.equal(git(fork, "status", "--porcelain"), "");
});

test("merge-upstream.sh asks for help with a conflict, also when a workflow has one, and --finish commits it", () => {
  // Arrange
  write(fork, "crates/oxc_linter/src/config.rs", "a\nour line\nc\n");
  write(fork, ".github/workflows/ci.yml", "ours\n");
  commit(fork, "feat: more of ours");
  releaseUpstream({ "crates/oxc_linter/src/config.rs": "a\nupstream line\nc\n", ".github/workflows/ci.yml": "upstream: 1.101.0\n" });

  // Act
  const started = run("merge-upstream.sh", "oxlint_v1.101.0");
  const conflicts = git(fork, "diff", "--name-only", "--diff-filter=U");
  const tooEarly = run("merge-upstream.sh", "--finish");
  write(fork, "crates/oxc_linter/src/config.rs", "a\nour line\nupstream line\nc\n");
  git(fork, "add", "crates/oxc_linter/src/config.rs");
  const finished = run("merge-upstream.sh", "--finish");

  // Assert
  assert.equal(started.status, 2);
  assert.equal(conflicts, "crates/oxc_linter/src/config.rs");
  assert.equal(tooEarly.status, 1);
  assert.equal(finished.status, 0, finished.stdout + finished.stderr);
  assert.equal(git(fork, "rev-parse", "HEAD^2"), git(fork, "rev-parse", "oxlint_v1.101.0"));
});

test("merge-upstream.sh asks for help when only the code generator breaks", () => {
  // Arrange
  releaseUpstream({ "crates/oxc_linter/src/rules.rs": "rules of 1.101.0\n" });
  fakeProgram("cargo", '#!/bin/bash\nif [ "$1" = run ]; then exit 101; fi\n');

  // Act
  const result = run("merge-upstream.sh", "oxlint_v1.101.0");

  // Assert
  assert.equal(result.status, 2);
});

test("merge-upstream.sh --finish refuses a rule of upstream that the merge changed", () => {
  // Arrange
  releaseUpstream({ "crates/oxc_linter/src/rules.rs": "rules of 1.101.0\n" });
  fakeProgram("cargo", "#!/bin/bash\nexit 101\n");
  run("merge-upstream.sh", "oxlint_v1.101.0");
  fakeProgram("cargo", "#!/bin/bash\nexit 0\n");
  write(fork, "crates/oxc_linter/src/rules.rs", "rules of 1.101.0, with our change\n");

  // Act
  const result = run("merge-upstream.sh", "--finish");

  // Assert
  assert.equal(result.status, 1);
  assert.match(result.stdout, /rules differs from oxlint_v1\.101\.0/);
});

test("merge-upstream.sh stops when the tag does not exist", () => {
  // Arrange: no release of upstream

  // Act
  const result = run("merge-upstream.sh", "oxlint_v9.9.9");

  // Assert
  assert.equal(result.status, 1);
  assert.match(result.stdout, /could not start a merge/);
});
