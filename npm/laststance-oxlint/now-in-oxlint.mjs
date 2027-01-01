/**
 * Says which rules Oxlint ships now that only this package had before, for the notes of a release.
 *
 * Without `options.eslintParity`, such a name means the rule of Oxlint from then on, as the README promises. So a
 * user has to read where that one differs. `laststance_release.yml` runs it with the last release. After a merge,
 * the same text says what is left to do by hand, see `.agents/skills/laststance-oxlint/`.
 *
 * It compares the data of the rule search of two commits, and prints nothing if nothing moved.
 *
 * `node npm/laststance-oxlint/now-in-oxlint.mjs [commit to compare with]`. Without one, it fetches the last release.
 */
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const ROOT = join(import.meta.dirname, "../..");
const DATA = "website/laststance/generated/rules.json";

/** Names of options and their values in a JSON schema. `definitions` resolves each `$ref`. */
function wordsOf(schema, definitions = {}, seen = new Set()) {
  if (Array.isArray(schema)) return schema.flatMap((part) => wordsOf(part, definitions, seen));
  if (schema === null || typeof schema !== "object" || seen.has(schema)) return [];
  seen.add(schema);
  const { $ref, properties = {}, enum: values = [], description: _, markdownDescription: _2, default: _3, ...parts } = schema;
  const name = $ref?.split("/").at(-1);
  return [
    ...Object.keys(properties),
    ...values.filter((value) => typeof value === "string"),
    // Every rule has these two, for `"error"` and for `["error"]`
    ...(name && !["AllowWarnDeny", "RuleNoConfig"].includes(name) ? wordsOf(definitions[name], definitions, seen) : []),
    ...wordsOf(Object.values(properties), definitions, seen),
    ...wordsOf(Object.values(parts), definitions, seen),
  ];
}

/** What a rule in Rust offers, from the text of its `declare_oxc_lint!`. */
function fixOf(source) {
  const [, declaration = ""] = /declare_oxc_lint!\(([^]*?)\n\);/.exec(source) ?? [];
  // `Name, plugin, category` come first, and the docs can hold any word
  const words = declaration.replace(/^\s*\/\/\/.*\n/gm, "").split(",").slice(3).map((part) => part.trim().replace(/^fix = /, ""));
  const kind = words.find((word) => /^[a-z_]+$/.test(word) && /fix|suggestion/.test(word)) ?? "";
  return /fix/.test(kind) ? "fix" : kind && "suggestion";
}

const quoted = (words) => words.map((word) => `\`${word}\``).join(", ");

/**
 * Names the ported rules and plugins that Oxlint did not have before.
 *
 * @param before - The data of the rule search at the release that users have.
 * @param now - The same data of this release.
 * @param schema - `configuration_schema.json` of this release, which has the options of the rules of Oxlint.
 * @param read - Reads a file of this release, or gives `undefined`.
 * @returns Markdown, or an empty text.
 */
export function nowInOxlint(before, now, schema, read) {
  const had = new Map(before.rules.map((rule) => [`${rule.plugin}/${rule.name}`, rule]));
  const moved = now.rules.filter((rule) => rule.inOxlint && had.get(`${rule.plugin}/${rule.name}`)?.inOxlint === false);
  if (moved.length === 0) return "";
  const pluginsOf = ({ rules }) => new Set(rules.filter((rule) => rule.source.upstream).map(({ plugin }) => plugin));
  const plugins = [...pluginsOf(now)].filter((plugin) => !pluginsOf(before).has(plugin) && moved.some((rule) => rule.plugin === plugin));
  const packageOf = (plugin) => moved.find((rule) => rule.plugin === plugin).original.package;
  const options = schema.definitions.DummyRuleMap.properties;

  const line = ({ plugin, name, source, options: ours }) => {
    const key = [`${plugin}/${name}`, `import/${name}`, name].find((key) => key in options);
    const words = new Set(wordsOf(ours));
    const theirs = new Set(wordsOf(options[key], schema.definitions));
    // The schema of a few rules takes anything
    const isOpen = options[key]?.$ref === "#/definitions/DummyRule";
    const unknown = isOpen ? [] : [...words].filter((word) => !theirs.has(word));
    const [fix, oursFix] = [source.upstream, source.eslintParity].map((path) => fixOf((path && read(path)) ?? ""));
    const facts = [
      isOpen && ours && "has no schema, so compare its options with the ones of ESLint",
      unknown.length > 0 && `does not take ${quoted(unknown)} as an option or a value`,
      source.upstream && fix !== oursFix && `has ${fix ? `a ${fix}` : "no fix"}, ours has ${oursFix ? `a ${oursFix}` : "none"}`,
    ].filter(Boolean);
    return `- \`${plugin === "eslint" ? name : `${plugin}/${name}`}\`${facts.length > 0 ? `: the rule of Oxlint ${facts.join(", and ")}` : ""}`;
  };
  return [
    "## Now in Oxlint",
    "",
    `Oxlint ${now.oxlintVersion} has its own version of rules that only this package had before. A config with one of these names runs the version of Oxlint now, which can report something else. Set \`options.eslintParity\` to keep the reports of ESLint, and every option.`,
    "",
    ...moved.map(line),
    ...plugins.flatMap((plugin) => [
      "",
      `\`${plugin}\` is a plugin of Oxlint now. If \`plugins\` lists it, its rules in the category \`correctness\` are on. If \`jsPlugins\` loads it, give it another name there, such as \`{ "name": "${plugin}-js", "specifier": "${packageOf(plugin)}" }\`, and use that name in \`rules\`.`,
    ]),
    "",
  ].join("\n");
}

/** The tag of the newest release. The clone on GitHub has no tags, so it asks and fetches. */
function lastRelease() {
  const git = (...args) => execFileSync("git", args, { cwd: ROOT, encoding: "utf8" });
  const newest = git("ls-remote", "--tags", "--refs", "--sort=-version:refname", "origin", "laststance_oxlint_v*").split("\n")[0];
  const [, tag] = newest.split("refs/tags/");
  // With a depth, a clone that has all commits would lose some
  const depth = git("rev-parse", "--is-shallow-repository").trim() === "true" ? ["--depth=1"] : [];
  if (tag) git("fetch", "--quiet", ...depth, "origin", `refs/tags/${tag}:refs/tags/${tag}`);
  return tag;
}

if (process.argv[1] === import.meta.filename) {
  const commit = process.argv[2] ?? lastRelease();
  if (commit) {
    const before = JSON.parse(execFileSync("git", ["show", `${commit}:${DATA}`], { cwd: ROOT, encoding: "utf8", maxBuffer: 1 << 28 }));
    const read = (path) => (existsSync(join(ROOT, path)) ? readFileSync(join(ROOT, path), "utf8") : undefined);
    const readJson = (path) => JSON.parse(read(path));
    process.stdout.write(nowInOxlint(before, readJson(DATA), readJson("npm/oxlint/configuration_schema.json"), read));
  } else console.error("no release before this one");
}
