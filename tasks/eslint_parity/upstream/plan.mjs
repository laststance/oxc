/**
 * Lists every comparison `compare-upstream.mjs` makes.
 *
 * A plan item has these fields:
 * - `group` and `target`: where it shows up in the report.
 * - `cwd`: the folder both sides run in.
 * - `args`, or `steps` with several argument lists that run one after another, or `session` for
 *   the language server.
 * - `writes`: runs on a copy of `cwd`, and the files must be equal afterwards.
 * - `npm`: runs the npm package through Node instead of the plain binary.
 * - `private`: nothing but counts may be kept.
 * - `normalize`: `order` or `timings` for output that has no fixed order.
 * - `isParity` and `rule`: the config turns on this rule, which upstream may not have.
 */
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, symlinkSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { basename, dirname, extname, join, relative } from "node:path";
import { toRunnerCase } from "../runner-case.mjs";
import { COMMANDS, PROJECTS } from "./projects.mjs";
import { run } from "./run.mjs";

const TOOLS = join(import.meta.dirname, "..");
const REPO = join(TOOLS, "../..");
const OUT = join(TOOLS, "out");
const APP = join(REPO, "apps/oxlint");

const PLUGIN_FLAGS = [
  "import", "react", "jsdoc", "jest", "vitest", "jsx-a11y", "nextjs", "react-perf", "promise", "node", "vue",
].map((name) => `--${name}-plugin`);
const DISABLE_FLAGS = ["unicorn", "oxc", "typescript"].map((name) => `--disable-${name}-plugin`);
const UPSTREAM_PLUGINS = [
  "eslint", "typescript", "unicorn", "oxc", "react", "import", "jsdoc", "jest", "vitest", "jsx-a11y", "nextjs",
  "react-perf", "promise", "node", "vue",
];
const CATEGORIES = ["correctness", "suspicious", "pedantic", "perf", "style", "restriction", "nursery"];
const FORMATS = ["checkstyle", "default", "agent", "github", "gitlab", "json", "junit", "sarif", "stylish", "unix"];
const ALL_ON = ["-D", "all", "-D", "nursery", ...PLUGIN_FLAGS];
const ONE_THREAD = ["--threads=1"];
/** Recorded cases per original rule. Invalid cases come first, because those make a rule report. */
const CASES_PER_RULE = 12;

const kebab = (name) => name.replaceAll("_", "-");
const foldersIn = (dir) => readdirSync(dir, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map(({ name }) => name);

/** The name an ESLint config puts before the rule, for a plugin folder of `oxc_linter`. */
const ESLINT_PREFIX = {
  eslint: "",
  typescript: "@typescript-eslint/",
  nextjs: "@next/next/",
  jsx_a11y: "jsx-a11y/",
  eslint_react: "@eslint-react/",
  laststance_react_next: "@laststance/react-next/",
};
const prefixOf = (plugin) => ESLINT_PREFIX[plugin] ?? `${kebab(plugin)}/`;

/** Finds the rules the fork adds, from the files of the parity rules. */
function parityRules() {
  const root = join(REPO, "crates/oxc_linter/src/eslint_parity/rules");
  return foldersIn(root).flatMap((plugin) =>
    readdirSync(join(root, plugin), { withFileTypes: true })
      // A rule is a file or a folder with a `mod.rs`
      .filter((entry) => entry.name !== "mod.rs" && (entry.isDirectory() || entry.name.endsWith(".rs")))
      .map((entry) => ({ plugin, rule: kebab(entry.name.replace(/\.rs$/, "")) })),
  );
}

/**
 * Writes the code of recorded ESLint cases to files, one folder per original rule.
 *
 * It holds code for every rule the fork can ever add, so a rule that leaks shows up here.
 */
function writeRecordedCases(root) {
  const originals = JSON.parse(readFileSync(join(TOOLS, "originals.json"), "utf8"));
  const rules = [];
  for (const [name, { plugin }] of Object.entries(originals)) {
    const file = join(OUT, "cases", `${name.replace("/", "__")}.jsonl`);
    if (!existsSync(file)) throw new Error(`${file} is missing. Run \`pnpm run record\` first.`);
    const cases = readFileSync(file, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line));
    for (const [rule, ofRule] of Map.groupBy(cases, (testCase) => testCase.rule)) {
      const dir = join(root, name.replace("/", "__"), rule.replaceAll("/", "__"));
      mkdirSync(dir, { recursive: true });
      ofRule.sort((a, b) => a.kind.localeCompare(b.kind));
      ofRule.slice(0, CASES_PER_RULE).forEach((testCase, index) => {
        const extension = extname(toRunnerCase(name, plugin, testCase).path) || ".js";
        writeFileSync(join(dir, `${String(index).padStart(2, "0")}${extension}`), testCase.code);
      });
      rules.push({ dir, npmName: name, plugin, rule });
    }
  }
  return rules;
}

function writeProject(dir, files) {
  mkdirSync(dir, { recursive: true });
  for (const [path, content] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, path)), { recursive: true });
    writeFileSync(join(dir, path), typeof content === "string" ? content : JSON.stringify(content, null, 2));
  }
  return dir;
}

/** Everything that runs on every real project. */
function planTarget({ name, dir, isPrivate, base }, rules, configs) {
  const plan = [];
  const add = (group, args, more) => plan.push({ group, target: name, cwd: dir, private: isPrivate, args: [...ONE_THREAD, ...args], ...more });
  const linted = (group, args, more) => add(group, [...base, ...args], more);

  add("own config", []);
  add("no config", ["--disable-nested-config", "-c", configs.empty]);
  for (const category of CATEGORIES) {
    for (const severity of ["-A", "-W", "-D"]) linted("categories", [severity, category]);
  }
  for (const severity of ["-A", "-W", "-D"]) linted("all rules", [severity, "all"]);
  linted("all rules", ALL_ON);
  for (const flag of [...PLUGIN_FLAGS, ...DISABLE_FLAGS]) linted("plugin flags", [flag]);
  linted("plugin flags", [...PLUGIN_FLAGS, ...DISABLE_FLAGS]);
  linted("original rule names", ["-A", "all", ...PLUGIN_FLAGS, ...rules.flatMap(({ rule }) => ["-D", rule])]);
  linted("original rule names", ["-A", "all", ...PLUGIN_FLAGS, ...rules.flatMap(({ plugin, rule }) => ["-W", `${prefixOf(plugin)}${rule}`])]);
  linted("original rule names", [...ALL_ON, ...rules.flatMap(({ rule }) => ["-A", rule])]);
  for (const config of ["everyRule", "everyRuleAsInEslint", "overrides"]) {
    add("rules in config", ["--disable-nested-config", "-c", configs[config]]);
  }
  for (const format of FORMATS) linted("formats", ["-W", "suspicious", "-W", "perf", `--format=${format}`]);
  linted("disable comments", ["--report-unused-disable-directives", "-W", "all"]);
  linted("disable comments", ["--report-unused-disable-directives-severity=error"]);
  for (const args of [["--quiet"], ["--silent"], ["--deny-warnings"], ["--max-warnings=0"], ["--max-warnings=100000"]]) {
    linted("warnings", [...args, "-D", "eqeqeq"]);
  }
  for (const args of [["--debug=files"], ["--no-ignore"], ["--no-ignore=vcs,config"], ["--ignore-pattern=**/*.ts"]]) {
    linted("ignored files", args);
  }
  add("print config", ["--print-config"]);
  add("print config", ["--print-config", ...ALL_ON, "-A", "no-debugger"]);
  for (const fix of ["--fix", "--fix-suggestions", "--fix-dangerously"]) {
    linted("fixes", [fix], { writes: true });
    linted("fixes", [fix, ...ALL_ON], { writes: true });
  }
  plan.push({
    group: "suppressions", target: name, cwd: dir, private: isPrivate, writes: true,
    steps: [["--suppress-all"], [], ["-A", "eqeqeq", "--prune-suppressions"]].map((args) => [...ONE_THREAD, ...base, "-D", "eqeqeq", ...args]),
  });
  plan.push({
    group: "several threads", target: name, cwd: dir, private: isPrivate, normalize: "order",
    args: [...base, "--threads=8", "--format=unix", "-W", "all"],
  });
  linted("timings", ["--debug=timings", "-W", "suspicious"], { normalize: "timings" });
  add("npm package", [], { npm: true });
  linted("npm package", ["--format=json", "-W", "suspicious", ...PLUGIN_FLAGS], { npm: true });
  return plan;
}

/** Finds the binary behind `--type-aware`, which `pnpm install` puts next to its npm package. */
function findTsgolint() {
  const require = createRequire(join(realpathSync(join(REPO, "node_modules/oxlint-tsgolint")), "package.json"));
  return join(dirname(require.resolve(`@oxlint-tsgolint/${process.platform}-${process.arch}/package.json`)), "tsgolint");
}

/** Runs each Oxlint fixture with its own config files. */
function planFixtures(root) {
  const plan = [];
  const env = { OXLINT_TSGOLINT_PATH: findTsgolint() };
  for (const target of ["cli", "suppression"].flatMap((kind) => foldersIn(join(root, kind)).map((name) => `${kind}/${name}`))) {
    const cwd = join(root, target);
    const add = (args, more) => plan.push({ group: "fixtures", target, cwd, args: [...ONE_THREAD, ...args], ...more });
    const configs = readdirSync(cwd).filter((file) => /\.jsonc?$/.test(file) && !/^(package|tsconfig)/.test(file));
    // Upstream refuses a config with an option that only the fork has
    if (configs.some((file) => readFileSync(join(cwd, file), "utf8").includes("eslintParity"))) continue;
    for (const config of [[], ...configs.map((file) => ["-c", file])]) {
      add(config);
      add([...config, "--print-config"]);
      add([...config, "--format=json", ...ALL_ON]);
      add([...config, "--report-unused-disable-directives"]);
      add([...config, "--fix", "--fix-suggestions", "--fix-dangerously"], { writes: true });
    }
    plan.push({
      group: "fixtures", target, cwd, writes: true,
      steps: [["--suppress-all"], ["--prune-suppressions"]].map((args) => [...ONE_THREAD, ...args]),
    });
    for (const args of [["--type-aware"], ["--type-aware", "--type-check"], ["--type-aware", "-W", "all"]]) {
      // `tsgolint` checks files in parallel, so only the set of lines is stable
      plan.push({ group: "type-aware", target, cwd, env, normalize: "order", args: [...ONE_THREAD, "--format=unix", ...args] });
    }
  }
  return plan;
}

/** Runs each original rule's own code with only that rule on, under every spelling of its name. */
function planRuleNames(rules, parity, configs) {
  const plan = [];
  for (const { dir, plugin, rule } of rules) {
    const target = `${plugin}/${rule}`;
    const add = (args, more) => plan.push({ group: "one rule by name", target, cwd: dir, args: [...ONE_THREAD, ...args], ...more });
    add(["-A", "all", ...PLUGIN_FLAGS, "-D", rule]);
    add(["-A", "all", ...PLUGIN_FLAGS, "-W", `${prefixOf(plugin)}${rule}`]);
    add([...ALL_ON, "-A", rule]);
    add(["-A", "all", ...PLUGIN_FLAGS, "-D", rule, "--fix-dangerously"], { writes: true });
    plan.push({
      group: "one rule in config", target, cwd: dir, rule, isParity: parity.has(target),
      args: [...ONE_THREAD, "-c", configs.forRule(plugin, rule)],
    });
  }
  return plan;
}

/** Opens files in an editor session: the language server's fixtures and the start of some targets. */
function planLanguageServer(fixtures, targets) {
  const lintable = (dir, limit) =>
    readdirSync(dir, { recursive: true, withFileTypes: true })
      .filter((entry) => entry.isFile() && /\.([cm]?[jt]sx?|vue|svelte|astro)$/.test(entry.name))
      .map((entry) => relative(dir, join(entry.parentPath, entry.name)))
      .filter((file) => !/(^|\/)(\.git|node_modules)\//.test(file) && !file.endsWith(".d.ts"))
      .sort()
      .slice(0, limit);
  const everything = { fixKind: "all", unusedDisableDirectives: "warn", rulesCustomization: { "no-debugger": { severity: "hint" } } };
  const plan = [];
  const add = (target, cwd, files, more) => {
    if (files.length === 0) return;
    for (const npm of [false, true]) {
      for (const session of [{ mode: "pull" }, { mode: "push" }, { mode: "pull", options: everything }]) {
        plan.push({ group: "language server", target, cwd, npm, session: { files, ...session }, ...more });
      }
    }
  };
  for (const name of foldersIn(fixtures)) add(`lsp/${name}`, join(fixtures, name), lintable(join(fixtures, name), 10));
  for (const { name, dir, isPrivate } of targets) add(name, dir, lintable(dir, 5), { private: isPrivate });
  return plan;
}

/**
 * Runs the npm package with JS plugins and JS configs.
 *
 * `root` looks like `apps/oxlint`: the fixtures import from `dist`, which `compare-upstream.mjs`
 * fills with one side's build after the other.
 */
function planNpm(root, rules) {
  const plan = [];
  for (const file of ["package.json", "tsconfig.json", "test/fixtures", "dist-pkg-plugins", "dist-pkg-plugin-eslint"]) {
    if (!existsSync(join(APP, file))) throw new Error(`apps/oxlint/${file} is missing. Run \`pnpm run build\` there first.`);
    cpSync(join(APP, file), join(root, file), { recursive: true, verbatimSymlinks: true });
  }
  const fixtures = join(root, "test/fixtures");
  for (const name of foldersIn(fixtures)) {
    const optionsFile = join(fixtures, name, "options.json");
    const options = existsSync(optionsFile) ? JSON.parse(readFileSync(optionsFile, "utf8")) : {};
    if (options.oxlint === false) continue;
    const add = (args, more) =>
      plan.push({
        group: "js plugin fixtures", target: name, npm: true, env: options.env,
        cwd: join(fixtures, name, options.cwd ?? ""), args: [...ONE_THREAD, ...args], ...more,
      });
    const args = ["files", ...(options.args ?? [])];
    const writes = args.includes("--suppress-all");
    add(args, { writes });
    add([...args, "--format=json"], { writes });
    if (options.fix) add(["--fix", ...args], { writes: true });
    if (options.fixSuggestions) add(["--fix-suggestions", ...args], { writes: true });
  }

  // Each plugin that the fork builds in keeps running as a JS plugin for configs that load it so
  const modules = join(TOOLS, "node_modules");
  for (const [npmName, ofPlugin] of Map.groupBy(rules, (rule) => rule.npmName)) {
    if (npmName === "eslint") continue;
    const link = join(root, "node_modules", npmName);
    mkdirSync(dirname(link), { recursive: true });
    symlinkSync(realpathSync(join(modules, npmName)), link);
    const { plugin } = ofPlugin[0];
    // A plugin that upstream has built in needs another name to run as a JS plugin
    const name = UPSTREAM_PLUGINS.includes(kebab(plugin)) ? `js-${kebab(plugin)}` : RENAMED[npmName];
    const prefix = name ? `${name}/` : prefixOf(plugin);
    // The test of a rule can go by another name than the rule itself, so ask the plugin what it ships
    const shipped = new Set(
      JSON.parse(
        execFileSync(process.execPath, ["--input-type=module", "-e", LIST_RULES, npmName], { cwd: root, encoding: "utf8" }),
      ),
    );
    const cwd = join(root, "plugins", npmName.replace("/", "__"));
    cpSync(dirname(ofPlugin[0].dir), cwd, { recursive: true });
    writeProject(cwd, {
      ".oxlintrc.json": {
        jsPlugins: [name ? { name, specifier: npmName } : npmName],
        categories: { correctness: "off" },
        // A rule that throws hides what others report on the same file, so each gets only its own files
        overrides: ofPlugin
          .filter(({ rule }) => shipped.has(rule))
          .map(({ dir, rule }) => ({ files: [`${basename(dir)}/**`], rules: { [`${prefix}${rule}`]: "error" } })),
      },
    });
    for (const args of [[], ["--format=json"], ["--print-config"], ALL_ON]) {
      plan.push({ group: "js plugins", target: npmName, npm: true, cwd, args: [...ONE_THREAD, ...args] });
    }
    plan.push({ group: "js plugins", target: npmName, npm: true, cwd, writes: true, args: [...ONE_THREAD, "--fix", "--fix-suggestions"] });
  }
  return plan;
}
/** Its npm name does not follow the ESLint convention, so a config has to name it. */
const RENAMED = { "@laststance/react-next-eslint-plugin": "@laststance/react-next" };
const LIST_RULES = `
  const loaded = await import(process.argv[1]);
  const plugin = [loaded.default, loaded, loaded.default?.default].find((candidate) => candidate?.rules);
  console.log(JSON.stringify(Object.keys(plugin.rules)));
`;

/**
 * @param work - Empty folder for everything the runs need.
 * @param upstream - Command that starts the unmodified CLI.
 * @param env - Environment of every run.
 */
export async function makePlan(work, upstream, env) {
  const parity = parityRules();
  const recorded = join(work, "recorded-cases");
  const rules = [...new Map(writeRecordedCases(recorded).map((rule) => [`${rule.plugin}/${rule.rule}`, rule])).values()];
  const untested = parity.filter(({ plugin, rule }) => !rules.some((other) => other.plugin === plugin && other.rule === rule));
  if (untested.length > 0) throw new Error(`no recorded cases for ${untested.map(({ rule }) => rule).join(", ")}`);

  const listed = JSON.parse((await run(upstream, ["--rules", "--format=json"], work, env)).stdout.toString());
  const config = (name, content) => join(writeProject(join(work, "configs"), { [`${name}.json`]: content }), `${name}.json`);
  // Rules that a category already turned on skip the lookup by name, so turn the default one off
  const byName = { plugins: UPSTREAM_PLUGINS, categories: { correctness: "off" } };
  const configs = {
    empty: config("empty", {}),
    everyRule: config("every-rule", {
      ...byName,
      rules: Object.fromEntries(listed.map(({ scope, value }) => [`${kebab(scope)}/${value}`, "error"])),
    }),
    everyRuleAsInEslint: config("every-rule-as-in-eslint", {
      ...byName,
      rules: Object.fromEntries(listed.map(({ scope, value }) => [`${prefixOf(scope)}${value}`, "warn"])),
    }),
    overrides: config("overrides", {
      categories: { suspicious: "warn" },
      rules: { "no-debugger": "error" },
      overrides: [
        { files: ["**/*.{ts,tsx}"], plugins: ["import", "react"], rules: { "no-debugger": "off", "react/jsx-key": "error" } },
        { files: ["**/*.test.*", "**/tests/**"], plugins: ["jest"], env: { jest: true }, rules: { "no-unused-vars": "off" } },
        { files: ["**/*.js"], globals: { window: "readonly" }, rules: { "no-undef": "warn", "no-debugger": ["warn"] } },
      ],
    }),
    forRule: (plugin, rule) =>
      config(`rule-${plugin}-${rule.replaceAll("/", "__")}`, { ...byName, rules: { [`${prefixOf(plugin)}${rule}`]: "error" } }),
  };

  const targets = JSON.parse(readFileSync(join(OUT, "targets.json"), "utf8")).map((target) => ({
    name: target.name, isPrivate: target.private, dir: join(OUT, "targets", target.name),
  }));
  targets.push({ name: "recorded cases", isPrivate: false, dir: recorded });
  for (const target of targets) {
    if (!existsSync(target.dir)) throw new Error(`target ${target.name} is missing. Run clone-targets.mjs.`);
    // A project whose nested configs do not load would stop every run before it lints
    const probe = await run(upstream, [...ONE_THREAD, "--debug=files"], target.dir, env);
    target.base = probe.exit === 0 ? [] : ["--disable-nested-config"];
  }

  const fixtures = join(work, "fixtures");
  execFileSync("cp", ["-Rc", join(APP, "fixtures"), fixtures]);
  const commands = writeProject(join(work, "projects/commands"), { "debugger.js": "debugger;\n" });
  const small = [
    ...COMMANDS.map((command) => ({ group: "commands", target: "none", cwd: commands, ...command })),
    ...FORMATS.map((format) => ({ group: "commands", target: "none", cwd: commands, args: ["--rules", `--format=${format}`] })),
    ...PROJECTS.flatMap(({ name, group, files, runs, writes }) => {
      const cwd = writeProject(join(work, "projects", name), files);
      return runs.map((args) => ({ group, target: name, cwd, writes, args: [...ONE_THREAD, ...args] }));
    }),
  ];
  return [
    ...small,
    ...small.map((item) => ({ ...item, npm: true })),
    ...planFixtures(fixtures),
    ...planRuleNames(rules, new Set(parity.map(({ plugin, rule }) => `${plugin}/${rule}`)), configs),
    ...targets.flatMap((target) => planTarget(target, rules, configs)),
    ...planLanguageServer(join(fixtures, "lsp"), targets),
    ...planNpm(join(work, "npm"), rules),
  ];
}
