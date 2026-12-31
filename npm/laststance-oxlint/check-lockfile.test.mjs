import assert from "node:assert/strict";
import { test } from "node:test";
import { differences } from "./check-lockfile.mjs";

const lockfile = (...crates) => crates.map(([name, version]) => `[[package]]\nname = "${name}"\nversion = "${version}"\n`).join("\n");

test("names a crate that the fork builds in an older version than upstream", () => {
  // Arrange
  const upstream = lockfile(["unicode-id-start", "1.4.0"], ["url", "2.5.8"]);
  const fork = lockfile(["tsrs_core", "7.1.0"], ["unicode-id-start", "1.1.2"], ["url", "2.5.8"]);

  // Act
  const found = differences(upstream, fork);

  // Assert
  assert.deepEqual(found, ["unicode-id-start 1.4.0, here 1.1.2"]);
});

test("accepts a second version next to the one of upstream", () => {
  // Arrange
  const upstream = lockfile(["unicode-id-start", "1.4.0"]);
  const fork = lockfile(["unicode-id-start", "1.1.2"], ["unicode-id-start", "1.4.0"]);

  // Act
  const found = differences(upstream, fork);

  // Assert
  assert.deepEqual(found, []);
});
