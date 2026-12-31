import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { portNames } from "../../tasks/eslint_parity/library-ports.mjs";
import { missingNotices } from "./collect-licenses.mjs";

const ROOT = join(import.meta.dirname, "../..");
const notice = (title) => `${"=".repeat(80)}\n${title}\nhttps://github.com/a/b\n${"=".repeat(80)}\n\nMIT License\n`;

test("ESLINT-RULES-LICENSE has a notice for every plugin and for every port of a library", () => {
  // Arrange
  const text = readFileSync(join(ROOT, "ESLINT-RULES-LICENSE"), "utf8");
  const plugins = JSON.parse(readFileSync(join(ROOT, "tasks/eslint_parity/originals.json"), "utf8"));

  // Act
  const missing = missingNotices(text, plugins, portNames());

  // Assert
  assert.deepEqual(missing, [], "run node npm/laststance-oxlint/collect-licenses.mjs");
});

test("names a plugin that came later or in a new version", () => {
  // Arrange
  const plugins = { "eslint-plugin-a": { version: "1.0.0", license: "MIT" }, "eslint-plugin-b": { version: "2.1.0", license: "MIT" }, "eslint-plugin-c": { version: "3.0.0", license: "ISC" } };

  // Act
  const missing = missingNotices(notice("eslint-plugin-a 1.0.0 (MIT)") + notice("eslint-plugin-b 2.0.0 (MIT)"), plugins, []);

  // Assert
  assert.deepEqual(missing, ["eslint-plugin-b 2.1.0", "eslint-plugin-c 3.0.0"]);
});

test("names a new port whose library nobody wrote down, and one whose library has no notice", () => {
  // Act
  const missing = missingNotices(notice("fast-diff 1.3.0 (Apache-2.0)"), {}, ["text_diff", "new_port"]);

  // Assert
  assert.deepEqual(missing, ["library-ports/new_port.mjs is not in LIBRARY_PORTS", "prettier-linter-helpers, for library-ports/text_diff.mjs"]);
});
