/**
 * Fails if the fork builds a crate of upstream in another version than upstream does.
 *
 * A dependency that only the fork has can pull a shared crate to another version. The type checker once
 * took `unicode-id-start` from 1.4.0 back to 1.1.2 that way, and the parser refused names that upstream reads,
 * without any option of ours. GitHub runs this in "Linter tests", so also for each merge of upstream.
 *
 * Usage: node npm/laststance-oxlint/check-lockfile.mjs [lock file of upstream]. Without a file, it takes the one
 * of the release that `version.json` names from GitHub.
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";

const ROOT = join(import.meta.dirname, "../..");
/** Crates that have to differ, each with the reason why nobody can see it in the output of Oxlint. */
const EXPECTED = {
  // `tsrs_core` asks for exactly this family. Upstream only has it through `url`, for the names of hosts
  icu_collections: "ICU", icu_locale_core: "ICU", icu_normalizer: "ICU", icu_normalizer_data: "ICU", icu_properties: "ICU", icu_properties_data: "ICU",
  icu_provider: "ICU", tinystr: "ICU", writeable: "ICU", zerotrie: "ICU", zerovec: "ICU", "zerovec-derive": "ICU",
  // Calls of the operating system
  libc: "system", rustix: "system",
};

/** @returns The versions of each crate in a lock file. */
export function versionsOf(lockfile) {
  const versions = new Map();
  for (const [, name, version] of lockfile.matchAll(/^name = "([^"]+)"\r?\nversion = "([^"]+)"/gm)) versions.set(name, [...(versions.get(name) ?? []), version]);
  return versions;
}

/** @returns One line for each crate of upstream that the fork builds in no equal version. */
export function differences(upstream, fork) {
  const ours = versionsOf(fork);
  return [...versionsOf(upstream)].filter(([name]) => !(name in EXPECTED)).flatMap(([name, versions]) =>
    versions.filter((version) => !ours.get(name)?.includes(version)).map((version) => `${name} ${version}, here ${ours.get(name)?.join(" and ") ?? "missing"}`));
}

if (process.argv[1] === import.meta.filename) {
  const tag = `oxlint_v${JSON.parse(readFileSync(join(import.meta.dirname, "version.json"), "utf8")).upstream}`;
  const read = async () => {
    const response = await fetch(`https://raw.githubusercontent.com/oxc-project/oxc/${tag}/Cargo.lock`);
    if (!response.ok) throw new Error(`no lock file of ${tag}: ${response.status}`);
    return response.text();
  };
  const found = differences(process.argv[2] ? readFileSync(process.argv[2], "utf8") : await read(), readFileSync(join(ROOT, "Cargo.lock"), "utf8"));
  for (const line of found) console.log(line);
  console.log(`${found.length} crates of upstream have another version`);
  process.exit(found.length === 0 ? 0 : 1);
}
