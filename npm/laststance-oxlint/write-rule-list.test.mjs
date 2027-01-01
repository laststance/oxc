import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { currentList, READMES, ruleList, withList } from "./write-rule-list.mjs";

test("both READMEs list the rules that the linter adds today", () => {
  for (const file of READMES) {
    const readme = readFileSync(file, "utf8");
    assert.equal(withList(readme, currentList()), readme, `${file} has an old list, run node npm/laststance-oxlint/write-rule-list.mjs`);
  }
});

test("a rule leaves the list once Oxlint has it", () => {
  // Arrange
  const rule = (name, inOxlint) => ({ plugin: "storybook", name, inOxlint, parity: "equal", original: { package: "eslint-plugin-storybook", version: "11.1.2" } });

  // Act
  const list = ruleList({ oxlintVersion: "1.101.0", rules: [rule("csf-component", true), rule("default-exports", false)] });

  // Assert
  assert.match(list, /adds 1 rule that `oxlint` 1\.101\.0 does not have/);
  assert.match(list, /`default-exports`/);
  assert.doesNotMatch(list, /csf-component/);
});

test("a README without the marks is an error, not a README without a list", () => {
  assert.throws(() => withList("# Title", "list"), /marks/);
});
