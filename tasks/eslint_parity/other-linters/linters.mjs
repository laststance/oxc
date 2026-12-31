/**
 * How `find-rules.mjs` and `benchmark-others.mjs` start each linter and read what it prints.
 *
 * Every linter gets the same folder `source/` and a config next to it with only the given rules. A
 * rule is one entry of `rules.json`: the name in Oxlint, and the name in each linter that has it.
 */
import { execFileSync } from "node:child_process";
import { chmodSync, cpSync, mkdirSync, readFileSync, readdirSync, realpathSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import globals from "globals";
import { runnerEnvironment } from "../runner-case.mjs";

const PACKAGES = join(import.meta.dirname, "node_modules");
const versionOf = (name) => JSON.parse(readFileSync(join(PACKAGES, name, "package.json"), "utf8")).version;

/**
 * Finds the package that holds the binary of a linter for this computer.
 *
 * @param prefix - How pnpm starts the name of its folder, like `@biomejs+cli-`.
 */
function nativePackage(prefix) {
  const store = join(PACKAGES, ".pnpm");
  const folder = readdirSync(store).find((name) => name.startsWith(prefix));
  if (!folder) throw new Error(`no ${prefix} package, run \`pnpm install\` in \`other-linters\``);
  const scope = join(store, folder, "node_modules", prefix.split("+")[0]);
  return join(scope, readdirSync(scope).find((name) => name.startsWith(prefix.split("+")[1])));
}

/** `time` of macOS counts the instructions of one process, not of the ones it starts. A child writes them here. */
export const childTimeFile = (place) => join(place, "home/child-time.txt");

/** Writes a program that starts another one, and counts its instructions if `counts` is set. */
function writeStarter(file, command, { place, counts }) {
  writeFileSync(file, `#!/bin/sh\nexec ${counts ? `/usr/bin/time -l -o '${childTimeFile(place)}' ` : ""}${command} "$@"\n`);
  chmodSync(file, 0o755);
  return file;
}

/**
 * Writes a program that starts the type-aware process of upstream without Node.
 *
 * `tsrs-lint` of the package is a JavaScript file that only adds `--lint` and starts the binary. The
 * fork checks types in its own process, so the start of Node would count against upstream alone.
 */
function typeAwareProcess(options) {
  const tsrs = realpathSync(join(dirname(runnerEnvironment().OXLINT_TSGOLINT_PATH), "../tsrs"));
  const scope = join(tsrs, "../@tsrs");
  return writeStarter(join(options.place, "tsrs-lint"), `'${join(scope, readdirSync(scope)[0], "tsrs")}' --lint`, options);
}

/**
 * Copies Rslint without its binary, and puts a program in that place which counts instructions.
 *
 * @returns Its start file. Only the run that counts uses it, never one that is timed.
 */
function countingRslint(place) {
  const scope = join(place, "home/rslint/node_modules/@rslint");
  const original = nativePackage("@rslint+native-");
  const native = basename(original);
  cpSync(realpathSync(join(PACKAGES, "@rslint/core")), join(scope, "core"), { recursive: true, filter: (from) => !from.endsWith("core/node_modules") });
  mkdirSync(join(scope, native), { recursive: true });
  writeFileSync(join(scope, native, "package.json"), JSON.stringify({ name: `@rslint/${native}`, exports: { "./bin": "./start" } }));
  writeStarter(join(scope, native, "start"), `'${join(original, "rslint")}'`, { place, counts: true });
  return join(scope, "core/bin/rslint.js");
}

/** `jsx_a11y/alt-text` in a rule list is `jsx-a11y/alt-text` in a config. */
const configName = (rule) => rule.replace(/^[^/]+/, (plugin) => plugin === "eslint_react" ? "@eslint-react" : plugin.replaceAll("_", "-"));

/** Reads `next(no-img-element)`, and `@eslint-react(no-children-map)` of a ported plugin. */
const oxlintRule = (code) => code?.replace(/^(.+?)\((.+)\)$/, "$1/$2").replace(/^@/, "").replace(/^[^/]+/, (plugin) => ({ next: "nextjs", "react-hooks": "react" })[plugin] ?? plugin.replaceAll("-", "_"));

/**
 * @param isFork - Whether the config turns on `eslintParity`, which upstream does not know.
 */
const oxlint = (isFork) => ({
  version: (binary) => execFileSync(binary, ["--version"], { encoding: "utf8" }).trim().replace("Version: ", ""),
  namesOf: (entry) => isFork ? [entry.rule] : entry.upstream ? [entry.upstream] : [],
  setUp(place, rules, withTypes) {
    const config = join(place, isFork ? "ours.json" : "upstream.json");
    writeFileSync(config, JSON.stringify({
      plugins: [...new Set(rules.map((rule) => configName(rule).split("/").slice(0, -1).join("/")))].filter((plugin) => plugin !== "eslint"),
      // Without this, the rules that Oxlint turns on by itself run as well
      categories: { correctness: "off" },
      // Biome knows these names by itself. Without them, `no-undef` reports each `window`
      env: { browser: true, node: true },
      options: { ...(isFork && { eslintParity: true }), ...(withTypes && { typeAware: true }) },
      rules: Object.fromEntries(rules.map((rule) => [configName(rule), "error"])),
    }));
    return ["-c", config, "--disable-nested-config"];
  },
  // The fork starts this process too, for a rule with types that nobody ported
  env: (options) => options.withTypes ? { OXLINT_TSGOLINT_PATH: typeAwareProcess(options) } : {},
  threadArgs: (threads) => [`--threads=${threads}`],
  startsProcess: ({ withTypes }) => !isFork && withTypes,
  quiet: ["--silent"],
  detailed: ["-f", "json"],
  summaryOf(stdout) {
    const [, warnings, errors] = /Found (\d+) warnings? and (\d+) errors?/.exec(stdout) ?? [];
    const [, files, threads] = /on (\d+) files? with \d+ rules? using (\d+) threads?/.exec(stdout) ?? [];
    return { reports: Number(warnings) + Number(errors), files: Number(files), threads: Number(threads) };
  },
  reportsOf: (stdout) => JSON.parse(stdout).diagnostics.map(({ code, filename }) => ({ rule: oxlintRule(code), file: filename })),
});

/** The rules of a whole config in one group each, as Biome wants them. */
function biomeRules(rules) {
  const groups = {};
  for (const [group, name] of rules.map((rule) => rule.split("/"))) (groups[group] ??= {})[name] = "error";
  return groups;
}

export const LINTERS = {
  ours: oxlint(true),
  upstream: oxlint(false),
  biome: {
    // `biome` in `.bin` is a JavaScript file that starts this one. Oxlint is measured without Node as well
    binary: join(nativePackage("@biomejs+cli-"), "biome"),
    version: () => versionOf("@biomejs/biome"),
    namesOf: (entry) => entry.biome ?? [],
    setUp(place, rules) {
      const config = join(place, "biome.json");
      const off = { linter: { enabled: false }, formatter: { enabled: false } };
      writeFileSync(config, JSON.stringify({
        root: true,
        vcs: { enabled: false },
        formatter: { enabled: false },
        assist: { enabled: false },
        json: off,
        css: off,
        javascript: { parser: { unsafeParameterDecoratorsEnabled: true } },
        linter: { enabled: true, rules: { preset: "none", ...biomeRules(rules) } },
      }));
      return ["lint", "--colors=off", `--config-path=${config}`];
    },
    // `biome lint` has no option for threads. It gives its thread pool no size, so this one decides
    env: ({ threads }) => ({ ...(threads && { RAYON_NUM_THREADS: threads }) }),
    startsProcess: () => false,
    quiet: ["--max-diagnostics=1"],
    detailed: ["--max-diagnostics=none", "--reporter=json"],
    summaryOf(stdout, stderr) {
      const text = stdout + stderr;
      const [, files] = /Checked (\d+) files?/.exec(text) ?? [];
      const reports = [...text.matchAll(/^Found (\d+) (?:errors?|warnings?|infos?)\.$/gm)].reduce((sum, [, count]) => sum + Number(count), 0);
      return { reports, files: Number(files) };
    },
    reportsOf: (stdout) => JSON.parse(stdout).diagnostics.map(({ category, location }) => ({ rule: category.replace(/^lint\//, ""), file: location?.path })),
  },
  rslint: {
    binary: process.execPath,
    version: () => versionOf("@rslint/core"),
    namesOf: (entry) => entry.rslint ? [entry.rslint] : [],
    setUp(place, rules, withTypes) {
      const config = join(place, "rslint.config.mjs");
      // A plain object loads faster than `defineConfig`, which loads the presets too
      writeFileSync(config, `export default ${JSON.stringify([{
        files: ["**/*.{js,mjs,cjs,jsx,ts,mts,cts,tsx}"],
        plugins: [...new Set(rules.filter((rule) => rule.includes("/")).map((rule) => rule.slice(0, rule.lastIndexOf("/"))))],
        languageOptions: {
          globals: { ...globals.browser, ...globals.node },
          ...(withTypes && { parserOptions: { projectService: true } }),
        },
        // `--quiet` prints errors, and still counts warnings
        rules: Object.fromEntries(rules.map((rule) => [rule, "warn"])),
      }])};\n`);
      return [join(PACKAGES, "@rslint/core/bin/rslint.js"), "--no-color", "--config", config];
    },
    env: ({ threads }) => ({ ...(threads && { GOMAXPROCS: threads }) }),
    startsProcess: () => true,
    countingArgs: ([, ...args], place) => [countingRslint(place), ...args],
    quiet: ["--quiet"],
    detailed: ["--format", "jsonline"],
    summaryOf(stdout) {
      const [, errors = 0] = /(\d+) errors?\b.* in /.exec(stdout) ?? [];
      const [, warnings = 0] = /(\d+) warnings?\b.* in /.exec(stdout) ?? [];
      const [, files, threads] = /\((\d+) files?, \d+ rules?, (\d+) threads?\)/.exec(stdout) ?? [];
      return { reports: Number(errors) + Number(warnings), files: Number(files), threads: Number(threads) };
    },
    reportsOf: (stdout) => stdout.split("\n").filter(Boolean).map((line) => JSON.parse(line)).map(({ ruleName, filePath }) => ({ rule: ruleName, file: filePath })),
  },
};

/** The environment of every run. Oxlint prints in another form when it finds the variables of a coding agent. */
export const environmentOf = (name, place, options = {}) => ({ PATH: "/usr/bin:/bin", HOME: join(place, "home"), TMPDIR: join(place, "home"), ...LINTERS[name].env({ place, ...options }) });
