import assert from "node:assert/strict";
import { test } from "node:test";
import { nowInOxlint } from "./now-in-oxlint.mjs";

const OURS = "crates/oxc_linter/src/eslint_parity/rules";
const OXLINT = "crates/oxc_linter/src/rules";

/** A rule that only this package has. */
const port = (plugin, name, options = null) => ({
  plugin, name, options, inOxlint: false,
  original: { package: `eslint-plugin-${plugin}` },
  source: { upstream: null, eslintParity: `${OURS}/${plugin}/${name}.rs` },
});
/** The same rule after Oxlint shipped one of that name. */
const shipped = (rule) => ({ ...rule, inOxlint: true, source: { ...rule.source, upstream: `${OXLINT}/${rule.plugin}/${rule.name}.rs` } });
const declaration = (...fix) => `declare_oxc_lint!(\n    /// Has a fix, or a suggestion,\n    SomeRule,\n    react,\n    perf,\n${fix.map((kind) => `    ${kind},\n`).join("")}    version = "1.101.0",\n);\n`;

const BIND = port("react", "jsx-no-bind", { type: "object", properties: { allowBind: { type: "boolean" }, ignoreRefs: { type: "boolean" }, mode: { enum: ["strict", "loose"] } } });
const STORIES = port("storybook", "no-stories-of");
const SCHEMA = {
  definitions: {
    AllowWarnDeny: { enum: ["allow", "error"] },
    RuleNoConfig: { anyOf: [{ $ref: "#/definitions/AllowWarnDeny" }] },
    JsxNoBindConfig: { type: "object", properties: { allowBind: { type: "boolean" }, mode: { $ref: "#/definitions/Mode" } } },
    Mode: { enum: ["strict"] },
    DummyRuleMap: {
      properties: {
        "react/jsx-no-bind": { anyOf: [{ $ref: "#/definitions/RuleNoConfig" }, { type: "array", items: [{ $ref: "#/definitions/AllowWarnDeny" }, { $ref: "#/definitions/JsxNoBindConfig" }] }] },
        "storybook/no-stories-of": { $ref: "#/definitions/RuleNoConfig" },
      },
    },
  },
};

test("names the options that the rule of Oxlint does not take, since a config with them does not load any more", () => {
  // Arrange
  const before = { rules: [BIND] };
  const now = { oxlintVersion: "1.101.0", rules: [shipped(BIND)] };

  // Act
  const text = nowInOxlint(before, now, SCHEMA, () => declaration());

  // Assert
  assert.match(text, /Oxlint 1\.101\.0 has its own version/);
  assert.match(text, /^- `react\/jsx-no-bind`: the rule of Oxlint does not take `ignoreRefs`, `loose` as an option or a value$/m);
});

test("says so when nobody can tell from the schema which options the rule of Oxlint takes", () => {
  // Arrange
  const before = { rules: [BIND] };
  const now = { oxlintVersion: "1.101.0", rules: [shipped(BIND)] };
  const schema = { definitions: { DummyRuleMap: { properties: { "react/jsx-no-bind": { $ref: "#/definitions/DummyRule" } } } } };

  // Act
  const text = nowInOxlint(before, now, schema, () => declaration());

  // Assert
  assert.match(text, /^- `react\/jsx-no-bind`: the rule of Oxlint has no schema, so compare its options with the ones of ESLint$/m);
});

test("says when a fix is gone or new", () => {
  // Arrange
  const before = { rules: [BIND, STORIES] };
  const now = { oxlintVersion: "1.101.0", rules: [{ ...shipped(BIND), options: null }, shipped(STORIES)] };
  const files = {
    [`${OURS}/react/jsx-no-bind.rs`]: declaration("fix = conditional_fix"),
    [`${OXLINT}/react/jsx-no-bind.rs`]: declaration("pending"),
    [`${OURS}/storybook/no-stories-of.rs`]: declaration(),
    [`${OXLINT}/storybook/no-stories-of.rs`]: declaration("suggestion"),
  };

  // Act
  const text = nowInOxlint(before, now, SCHEMA, (path) => files[path]);

  // Assert
  assert.match(text, /`react\/jsx-no-bind`: the rule of Oxlint has no fix, ours has a fix/);
  assert.match(text, /`storybook\/no-stories-of`: the rule of Oxlint has a suggestion, ours has none/);
});

test("tells who loads the JavaScript version of a new plugin to give it another name", () => {
  // Arrange
  const before = { rules: [BIND, STORIES, { ...shipped(BIND), name: "jsx-key" }] };
  const now = { oxlintVersion: "1.101.0", rules: [shipped(BIND), shipped(STORIES), { ...shipped(BIND), name: "jsx-key" }] };

  // Act
  const text = nowInOxlint(before, now, SCHEMA, () => declaration());

  // Assert
  assert.match(text, /`storybook` is a plugin of Oxlint now/);
  assert.match(text, /\{ "name": "storybook-js", "specifier": "eslint-plugin-storybook" \}/);
  assert.doesNotMatch(text, /`react` is a plugin of Oxlint now/);
});

test("says nothing when no ported rule moved, also if Oxlint has a new rule that nobody had", () => {
  // Arrange
  const before = { rules: [BIND] };
  const now = { oxlintVersion: "1.101.0", rules: [BIND, { ...shipped(BIND), name: "jsx-new-rule" }] };

  // Act
  const text = nowInOxlint(before, now, SCHEMA, () => declaration());

  // Assert
  assert.equal(text, "");
});
