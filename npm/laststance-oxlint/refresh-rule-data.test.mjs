import assert from "node:assert/strict";
import { test } from "node:test";
import { readPrinted, refresh } from "./refresh-rule-data.mjs";

/** A line of `website_linter rule-data`. */
const line = (name, more) => JSON.stringify({ plugin: "react", name, eslintParity: false, inOxlint: true, description: "From Rust.", docs: "", category: "Perf", version: "1.101.0", recommended: false, docsUrl: null, source: `rules/react/${name}.rs`, ...more });
const ORIGINAL = { package: "eslint-plugin-react", version: "7.37.5", license: "MIT" };
const OLD = [{ plugin: "react", name: "jsx-no-bind", inOxlint: false, description: "Old.", recommended: true, deprecated: null, docsUrl: "https://example.com/original", original: ORIGINAL, otherOriginals: [], parity: "equal", cases: { total: 5, equal: 5 }, notSupported: null }];
const OURS = { eslintParity: true, category: "Style", version: "1.100.0", source: "eslint_parity/rules/react/jsx_no_bind.rs" };

test("a port that Oxlint ships now keeps what its original said, and gets both sources", () => {
  // Arrange
  const printed = readPrinted([line("jsx-no-bind", {}), line("jsx-no-bind", OURS)].join("\n"));

  // Act
  const [rule] = refresh(printed, OLD);

  // Assert
  assert.equal(rule.inOxlint, true);
  assert.equal(rule.category, "perf");
  assert.equal(rule.description, "From Rust.");
  assert.equal(rule.docsUrl, "https://example.com/original");
  assert.equal(rule.parity, "equal");
  assert.deepEqual(rule.cases, { total: 5, equal: 5 });
  assert.deepEqual(rule.source, { upstream: "rules/react/jsx-no-bind.rs", eslintParity: "eslint_parity/rules/react/jsx_no_bind.rs" });
});

test("a rule that only Oxlint has gets a page without an original", () => {
  // Act
  const [rule] = refresh(readPrinted(line("new-rule", { docsUrl: "https://oxc.rs/new-rule" })), OLD);

  // Assert
  assert.equal(rule.name, "new-rule");
  assert.equal(rule.original, null);
  assert.equal(rule.parity, "upstream behavior only");
  assert.equal(rule.docsUrl, "https://oxc.rs/new-rule");
});

test("a new port is an error, because only the npm package of its original knows the rest", () => {
  assert.throws(() => refresh(readPrinted(line("new-port", OURS)), OLD), /react\/new-port is a new port, run node tasks\/eslint_parity\/rule-data\.mjs/);
});
