import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { differenceList, READMES, ruleList, withCurrentLists, withList } from "./write-rule-list.mjs";

test("both READMEs list the rules that the linter adds today, and the differences that we know", () => {
  for (const file of READMES) {
    const readme = readFileSync(file, "utf8");
    assert.equal(withCurrentLists(readme), readme, `${file} has an old list, run node npm/laststance-oxlint/write-rule-list.mjs`);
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
  assert.throws(() => withList("# Title", "rules", "list"), /marks/);
});

test("the README names a rule that only differs since a merge, without an empty example", () => {
  const rule = { plugin: "react-hooks", name: "use-memo", original: { package: "eslint-plugin-react-hooks" } };
  const list = differenceList([rule], [{ package: "eslint-plugin-react-hooks", rule: "use-memo", code: "", cause: "Some cause." }]);
  assert.match(list, /- `use-memo`\n  - Some cause\.\n/);
});

test("the README names every cause of a rule that differs, and no rule that is equal", () => {
  // Arrange
  const rule = (name) => ({ plugin: "react-hooks", name, original: { package: "eslint-plugin-react-hooks" } });
  const program = (cause) => ({ package: "eslint-plugin-react-hooks", rule: "todo", code: "a", cause });

  // Act
  const list = differenceList([rule("todo"), rule("refs")], [program("One."), program("Two."), program("One.")]);

  // Assert
  assert.match(list, /1 rule of 2 can differ/);
  assert.match(list, /- `todo`\n  - One\. Example: `a`\n  - Two\. Example: `a`\n\n/);
  assert.doesNotMatch(list, /`refs`/);
});
