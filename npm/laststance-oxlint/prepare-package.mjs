/**
 * Builds the folders that go to npm as `@laststance/oxlint` and its native bindings.
 *
 * `laststance_release.yml` runs it after `apps/oxlint` is built. It reads `npm/oxlint` and never
 * changes it, so upstream releases merge without conflicts.
 *
 * `node prepare-package.mjs [out folder]`. Every `*.node` file in `apps/oxlint/src-js` becomes one
 * binding package.
 */
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const HERE = import.meta.dirname;
const ROOT = join(HERE, "../..");
const out = resolve(process.argv[2] ?? join(HERE, "out"));
const { upstream, revision } = JSON.parse(readFileSync(join(HERE, "version.json"), "utf8"));

/** Upstream patch 2 and our revision 3 give patch 203, so both can move on their own. */
const [major, minor, patch] = upstream.split(".").map(Number);
if (revision > 99) throw new Error("100 revisions of one upstream release do not fit the version");
const version = `${major}.${minor}.${patch * 100 + revision}`;

const NAME = "@laststance/oxlint";
const UPSTREAM_BINDING = "@oxlint/binding-";
const BINDING = "@laststance/oxlint-binding-";
const repository = { type: "git", url: "git+https://github.com/laststance/oxc.git" };
const homepage = "https://laststance.github.io/oxc/";
const bugs = "https://github.com/laststance/oxc/issues";

const source = JSON.parse(readFileSync(join(ROOT, "npm/oxlint/package.json"), "utf8"));
if (source.version !== upstream) throw new Error(`npm/oxlint is ${source.version}, version.json says ${upstream}`);
rmSync(out, { recursive: true, force: true });

// Native bindings, one package per platform
const natives = readdirSync(join(ROOT, "apps/oxlint/src-js")).filter((file) => file.endsWith(".node"));
if (natives.length === 0) throw new Error("no native binding, build apps/oxlint first");
const optionalDependencies = {};
for (const file of natives) {
  const platform = file.replace(/^oxlint\./, "").replace(/\.node$/, "");
  const [os, cpu, abi] = platform.split("-");
  const folder = join(out, `binding-${platform}`);
  mkdirSync(folder, { recursive: true });
  cpSync(join(ROOT, "apps/oxlint/src-js", file), join(folder, file));
  cpSync(join(ROOT, "LICENSE"), join(folder, "LICENSE"));
  // The binary contains this Apache-2.0 code
  cpSync(join(ROOT, "TSRS-LICENSE"), join(folder, "TSRS-LICENSE"));
  writeFileSync(join(folder, "README.md"), `# \`${BINDING}${platform}\`\n\nThe ${platform} binary for [\`${NAME}\`](https://www.npmjs.com/package/${NAME}).\n`);
  writeFileSync(join(folder, "package.json"), `${JSON.stringify({
    name: `${BINDING}${platform}`,
    version,
    description: `The ${platform} binary for ${NAME}`,
    license: "MIT",
    author: source.author,
    homepage,
    bugs,
    repository,
    os: [os],
    cpu: [cpu],
    // Only Linux has two C libraries to choose from
    ...(os === "linux" && { libc: [abi.startsWith("musl") ? "musl" : "glibc"] }),
    files: [file, "TSRS-LICENSE"],
    main: file,
    engines: source.engines,
    publishConfig: { access: "public" },
  }, null, 2)}\n`);
  optionalDependencies[`${BINDING}${platform}`] = version;
}

// Main package
const main = join(out, "oxlint");
mkdirSync(main, { recursive: true });
for (const entry of ["bin", "configuration_schema.json"]) cpSync(join(ROOT, "npm/oxlint", entry), join(main, entry), { recursive: true });
cpSync(join(ROOT, "apps/oxlint/dist"), join(main, "dist"), { recursive: true, filter: (path) => !path.endsWith(".node") });
let renamed = 0;
for (const file of readdirSync(join(main, "dist"), { recursive: true })) {
  if (!/\.[cm]?js$/.test(file)) continue;
  const path = join(main, "dist", file);
  const text = readFileSync(path, "utf8");
  if (!text.includes(UPSTREAM_BINDING)) continue;
  writeFileSync(path, text.replaceAll(UPSTREAM_BINDING, BINDING));
  renamed++;
}
// Without this, the package would load the upstream binary and nobody would notice
if (renamed === 0) throw new Error(`no ${UPSTREAM_BINDING} in dist, the binding loader changed`);
cpSync(join(HERE, "README.md"), join(main, "README.md"));
cpSync(join(ROOT, "LICENSE"), join(main, "LICENSE"));
for (const notice of ["THIRD-PARTY-LICENSE", "ESLINT-RULES-LICENSE", "TSRS-LICENSE"]) {
  if (existsSync(join(ROOT, notice))) cpSync(join(ROOT, notice), join(main, notice));
}
const { napi: _napi, funding: _funding, ...manifest } = source;
writeFileSync(join(main, "package.json"), `${JSON.stringify({
  ...manifest,
  name: NAME,
  version,
  description: "Oxlint with Rust ports of popular ESLint plugins. Drop-in replacement for oxlint.",
  homepage,
  bugs,
  repository,
  files: [...source.files, "THIRD-PARTY-LICENSE", "ESLINT-RULES-LICENSE", "TSRS-LICENSE"],
  optionalDependencies,
  publishConfig: { access: "public" },
}, null, 2)}\n`);
console.log(`${NAME}@${version} with ${natives.length} bindings in ${out}`);
