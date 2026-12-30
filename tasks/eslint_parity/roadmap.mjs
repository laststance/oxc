/**
 * Writes ROADMAP.md: which ESLint plugins to port next, by weekly downloads and missing rules.
 *
 * `pnpm run roadmap` calls it, and the scheduled workflow runs it once a month. It installs each
 * candidate in `out/roadmap/`, because only the loaded plugin knows its real rule list.
 */
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const ROOT = import.meta.dirname;
const CANDIDATES = 60;
/** Popular plugins that the npm search does not return. */
const ALWAYS = ["@stylistic/eslint-plugin", "eslint-plugin-jsdoc", "@tanstack/eslint-plugin-query", "eslint-plugin-perfectionist"];
/** Folder of a plugin's rules in Oxlint, where the name differs from the npm name. */
const OXLINT_SCOPE = { "@vitest/eslint-plugin": "vitest", "eslint-plugin-n": "node", "eslint-plugin-node": "node", "eslint-plugin-jsx-a11y-x": "jsx_a11y" };
/** Parts of `@eslint-react/eslint-plugin`, which is already in `originals.json`. */
const PART_OF_ESLINT_REACT = /^eslint-plugin-react-(dom|x|web-api|naming-convention|rsc|jsx|debug)$/;
/** Packages some candidates load but do not install. */
const NEEDED_TO_LOAD = ["vue-eslint-parser", "svelte", "svelte-eslint-parser", "astro-eslint-parser"];
const ORIGINALS = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));

const wait = (ms) => new Promise((done) => setTimeout(done, ms));

/** npm answers with an HTML page when it limits the request rate. */
async function getJson(url) {
  for (let attempt = 1; attempt <= 6; attempt++) {
    const response = await fetch(url);
    const text = await response.text();
    if (response.ok && text.startsWith("{")) return JSON.parse(text);
    if (response.status === 404) return null;
    await wait(3000 * attempt);
  }
  throw new Error(`npm gave no answer for ${url}`);
}

const names = new Set(ALWAYS);
for (const text of ["keywords:eslintplugin", "keywords:eslint-plugin", "eslint-plugin"]) {
  for (const from of [0, 250]) {
    const { objects } = await getJson(`https://registry.npmjs.org/-/v1/search?text=${encodeURIComponent(text)}&size=250&from=${from}&popularity=1.0&quality=0&maintenance=0`);
    for (const { package: found } of objects) {
      // Shared configs, parsers and helper packages hold no rules
      if (/(^|\/)eslint-plugin/.test(found.name) && !/config|parser|resolver|utils|kit/.test(found.name)) names.add(found.name);
    }
  }
}

const downloads = {};
const unscoped = [...names].filter((name) => !name.startsWith("@"));
for (let index = 0; index < unscoped.length; index += 100) {
  const answer = await getJson(`https://api.npmjs.org/downloads/point/last-week/${unscoped.slice(index, index + 100).join(",")}`);
  for (const [name, entry] of Object.entries(answer)) if (entry) downloads[name] = entry.downloads;
}
// The bulk endpoint takes no scoped names
for (const name of [...names].filter((name) => name.startsWith("@"))) {
  const answer = await getJson(`https://api.npmjs.org/downloads/point/last-week/${name}`);
  if (answer) downloads[name] = answer.downloads;
  await wait(200);
}
const ranked = Object.keys(downloads).filter((name) => !ORIGINALS[name] && !PART_OF_ESLINT_REACT.test(name)).sort((a, b) => downloads[b] - downloads[a]).slice(0, CANDIDATES);

const place = join(ROOT, "out/roadmap");
mkdirSync(place, { recursive: true });
writeFileSync(join(place, "package.json"), JSON.stringify({ private: true, type: "module", dependencies: Object.fromEntries([...ranked, ...NEEDED_TO_LOAD, "oxlint", "eslint"].map((name) => [name, "latest"]).concat([["typescript", "^6"]])) }, null, 2));
writeFileSync(join(place, "pnpm-workspace.yaml"), "packages: ['.']\nnodeLinker: hoisted\nautoInstallPeers: false\nstrictPeerDependencies: false\n");
// Locally `pnpm` can sit behind a package firewall, which is an alias and unknown to this script
const [command, ...prefix] = (process.env.ROADMAP_PNPM ?? "pnpm").split(" ");
execFileSync(command, [...prefix, "install", "--ignore-scripts"], { cwd: place, stdio: "inherit" });

const oxlint = JSON.parse(execFileSync(join(place, "node_modules/.bin/oxlint"), ["--rules", "--format", "json"], { encoding: "utf8", maxBuffer: 1 << 26 }));
const known = new Set(oxlint.map(({ scope, value }) => `${scope}/${value}`));
const require = createRequire(join(place, "package.json"));
const rows = [];
const failed = [];
for (const name of ranked) {
  try {
    const { version, license } = JSON.parse(readFileSync(join(place, "node_modules", name, "package.json"), "utf8"));
    const loaded = await import(pathToFileURL(require.resolve(name)).href).catch(() => require(name));
    const rules = [loaded.default, loaded, loaded.default?.default].find((candidate) => candidate?.rules)?.rules;
    if (!rules || Object.keys(rules).length === 0) continue;
    const scope = OXLINT_SCOPE[name] ?? name.replace(/^@[^/]+\//, "").replace(/^eslint-plugin-?/, "").replaceAll("-", "_");
    const missing = Object.entries(rules).filter(([rule]) => !known.has(`${scope}/${rule}`));
    const active = missing.filter(([, rule]) => !rule?.meta?.deprecated);
    const typed = active.filter(([, rule]) => rule?.meta?.docs?.requiresTypeChecking);
    rows.push({ name, version, license, downloads: downloads[name], rules: Object.keys(rules).length, missing: active.length, typed: typed.length });
  } catch (error) {
    failed.push({ name, reason: String(error.message).split("\n")[0].replaceAll(place, "").replaceAll(ROOT, "") });
  }
}
rows.sort((a, b) => b.downloads - a.downloads || b.missing - a.missing);
const open = rows.filter((row) => row.missing > 0);

const number = new Intl.NumberFormat("en-US");
writeFileSync(join(ROOT, "ROADMAP.md"), `# Which ESLint plugin comes next

\`node tasks/eslint_parity/roadmap.mjs\` wrote this list on ${new Date().toISOString().slice(0, 10)}. The order is weekly npm downloads, then the number of rules Oxlint ${JSON.parse(readFileSync(join(place, "node_modules/oxlint/package.json"), "utf8")).version} lacks. Deprecated rules are not counted.

The ${Object.keys(ORIGINALS).length} packages in \`originals.json\` are not listed, because their port is already under way.

| Order | Plugin | Weekly downloads | Rules | Missing | Need types | License |
| ---: | --- | ---: | ---: | ---: | ---: | --- |
${open.map((row, index) => `| ${index + 1} | [\`${row.name}\`](https://www.npmjs.com/package/${row.name}) ${row.version} | ${number.format(row.downloads)} | ${row.rules} | ${row.missing} | ${row.typed} | ${row.license ?? "none"} |`).join("\n")}

## How a plugin gets in

1. Its license allows a port with a copyright notice.
2. Add it to \`originals.json\`, then record its tests and results.
3. Port one rule through every check, then the rest. The guide is \`crates/oxc_linter/src/eslint_parity/AGENTS.md\`.
4. The plugin ships once each rule matches its original or has a documented reason why it cannot.
${failed.length > 0 ? `\n## Not counted\n\nThese packages did not load, so their rules are unknown.\n\n${failed.map(({ name, reason }) => `- \`${name}\`: ${reason}`).join("\n")}\n` : ""}`);
console.log(`${open.length} plugins with missing rules, ${failed.length} did not load`);
