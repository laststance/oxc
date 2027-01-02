/** Builds the npm packages from a small stand-in for the repository, without a build of Oxlint. */
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, beforeEach, test } from "node:test";

const LICENSES = ["ESLINT-RULES-LICENSE", "LICENSE", "THIRD-PARTY-LICENSE", "TSRS-LICENSE"];
let root;

const write = (path, text) => {
  mkdirSync(dirname(join(root, path)), { recursive: true });
  writeFileSync(join(root, path), text);
};
const prepare = () => spawnSync(process.execPath, [join(root, "npm/laststance-oxlint/prepare-package.mjs"), join(root, "out")], { encoding: "utf8" });
/** The files that `npm pack` puts into the tarball of a package. */
const packedFiles = (folder) => {
  // npm 12 answers with an object by package name, older versions with a list
  const [{ files }] = Object.values(JSON.parse(execFileSync("npm", ["pack", "--dry-run", "--json"], { cwd: join(root, "out", folder), encoding: "utf8" })));
  return files.map(({ path }) => path).sort();
};

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "prepare-package-"));
  write("npm/laststance-oxlint/version.json", '{ "upstream": "1.100.0", "revision": 2 }');
  write("npm/laststance-oxlint/README.md", "# @laststance/oxlint\n\nOne package.\n");
  cpSync(join(import.meta.dirname, "prepare-package.mjs"), join(root, "npm/laststance-oxlint/prepare-package.mjs"));
  write("npm/oxlint/package.json", JSON.stringify({ name: "oxlint", version: "1.100.0", files: ["bin", "configuration_schema.json", "dist"], engines: { node: ">=20" } }));
  write("npm/oxlint/bin/oxlint", "#!/usr/bin/env node\n");
  write("npm/oxlint/configuration_schema.json", "{}");
  write("apps/oxlint/dist/bindings.js", 'require("@oxlint/binding-linux-x64-musl");\n');
  write("apps/oxlint/src-js/oxlint.linux-x64-musl.node", "binary");
  for (const file of LICENSES) write(file, `text of ${file}\n`);
});

afterEach(() => rmSync(root, { recursive: true, force: true }));

test("every package on npm has the notices of all code inside the binary", () => {
  // Act
  const result = prepare();

  // Assert
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(packedFiles("binding-linux-x64-musl"), ["ESLINT-RULES-LICENSE", "LICENSE", "README.md", "THIRD-PARTY-LICENSE", "TSRS-LICENSE", "oxlint.linux-x64-musl.node", "package.json"]);
  assert.deepEqual(packedFiles("oxlint").filter((file) => file.endsWith("LICENSE")), ["ESLINT-RULES-LICENSE", "LICENSE", "THIRD-PARTY-LICENSE", "TSRS-LICENSE"]);
  assert.equal(readFileSync(join(root, "out/binding-linux-x64-musl/ESLINT-RULES-LICENSE"), "utf8"), "text of ESLINT-RULES-LICENSE\n");
});

test("no package is built while a file of notices is missing", () => {
  // Arrange
  rmSync(join(root, "THIRD-PARTY-LICENSE"));

  // Act
  const result = prepare();

  // Assert
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /THIRD-PARTY-LICENSE/);
});

test("the page on npm starts with the version of upstream that is inside", () => {
  // Act
  const result = prepare();

  // Assert
  assert.equal(result.status, 0, result.stderr);
  const readme = readFileSync(join(root, "out/oxlint/README.md"), "utf8");
  assert.equal(readme, "# @laststance/oxlint\n\nVersion 1.100.2 is `oxlint` 1.100.0 with more rules. The last number counts our own releases, see [Versions](#versions).\n\nOne package.\n");
});
