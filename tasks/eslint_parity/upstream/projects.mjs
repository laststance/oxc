/**
 * Small projects and commands for the paths real projects rarely take.
 *
 * `compare-upstream.mjs` runs each one through both binaries. Names of rules that only the fork
 * has stay out of the configs here, because upstream rejects those by design.
 */

const CODE = "debugger;\nvar a = 1;\nif (a == 1) { alert({ ... a }); }\n";
const LINT = [[], ["--format=json"], ["--print-config"]];

/** A config that must fail to load, or load, in the same way on both sides. */
const config = (name, content, more = {}) => ({
  name,
  group: "config errors",
  files: { ".oxlintrc.json": content, "a.js": CODE, ...more },
  runs: LINT,
});

const COMMENTS = `// eslint-disable-next-line no-debugger
debugger;
// oxlint-disable-next-line no-debugger -- with a reason
debugger;
debugger; // eslint-disable-line rest-spread-spacing
// eslint-disable-next-line indent, no-debugger, react/sort-comp
debugger;
/* eslint-disable storybook/default-exports, @eslint-react/no-context-provider */
debugger;
/* eslint-disable */
debugger;
/* eslint-enable no-debugger */
debugger;
/* eslint-enable */
/* oxlint-disable eslint/no-debugger, no-such-rule */
debugger;
`;

export const COMMANDS = [
  ["--help"], ["-h"], ["--version"], ["-V"], ["--rules"],
  ["--rules", "-D", "all"], ["--rules", "--react-plugin", "--import-plugin", "-A", "no-debugger"],
  ["--no-such-flag"], ["-D"], ["-D", ""], ["-D", "/no-debugger"], ["-D", "react/"], ["-W", "no-such-rule"],
  ["-D", "no-such-plugin/no-such-rule"], ["--format=nope"], ["--threads=many"], ["--max-warnings=x"],
  ["no-such-file.js"], ["--no-error-on-unmatched-pattern", "no-such-file.js"], ["../outside.js"],
  ["-c", "no-such-config.json"], ["--tsconfig=no-such-tsconfig.json"], ["--type-aware"], ["--type-check"],
  ["--type-check-only"], ["--type-check-only", "--fix"], ["--no-ignore=nope"], ["--debug=nope"],
  ["--fix", "--rules"], ["--disable-nested-config", "--print-config"],
  ["--report-unused-disable-directives", "--report-unused-disable-directives-severity=warn"],
].map((args) => ({ args }));

for (const env of [
  { FORCE_COLOR: "1" }, { NO_COLOR: "1" }, { CI: "true" }, { GITHUB_ACTIONS: "true" }, { CLAUDECODE: "1" }, { AI_AGENT: "x" },
]) {
  COMMANDS.push({ args: ["--threads=1", "-D", "no-debugger"], env });
  COMMANDS.push({ args: ["--threads=1", "--format=stylish"], env });
}

export const PROJECTS = [
  config("unknown rule", { rules: { "no-such-rule": "error" } }),
  config("unknown rule turned off", { rules: { "no-such-rule": "off" } }),
  config("unknown rule in known plugin", { plugins: ["react"], rules: { "react/no-such-rule": "error" } }),
  config("unknown rule in disabled plugin", { rules: { "react/no-such-rule": "error" } }),
  config("known rule in disabled plugin", { rules: { "react/jsx-key": "error", "no-debugger": "error" } }),
  config("unknown plugin in rule", { rules: { "no-such-plugin/no-such-rule": "error" } }),
  config("unknown plugin", { plugins: ["no-such-plugin"] }),
  config("several unknown rules", { rules: { "b-rule": "error", "a-rule": "warn", "react/c-rule": "error" } }),
  // Only the fork has built-in versions of these plugins. Without `plugins`, their names stay free.
  ...["storybook", "@eslint-react", "@laststance/react-next", "browser-security", "expo", "prettier", "sort-keys-fix",
    "sort-keys-custom-order", "react-you-might-not-need-an-effect"].map((plugin) =>
    config(`rule of a plugin that upstream lacks ${plugin.replace("/", " ")}`, { rules: { [`${plugin}/some-rule`]: "error" } }),
  ),
  config("js plugins without node", {
    jsPlugins: ["eslint-plugin-storybook"],
    rules: { "storybook/default-exports": "error", "no-debugger": "error" },
  }),
  config("js plugin with reserved name", { jsPlugins: [{ name: "react", specifier: "eslint-plugin-react" }] }),
  config("js plugin named like a parity plugin", {
    jsPlugins: [{ name: "storybook", specifier: "eslint-plugin-storybook" }],
    overrides: [{ files: ["*.js"], jsPlugins: ["eslint-plugin-prettier"], rules: { "prettier/prettier": "error" } }],
  }),
  config("invalid json", "{ \"rules\": { "),
  config("comments in json", "{\n  // comment\n  \"rules\": { /* c */ \"no-debugger\": \"off\", },\n}"),
  config("empty file", ""),
  config("not an object", "[]"),
  config("unknown field", { ruless: {}, rules: { "no-debugger": "off" } }),
  config("unknown option", { options: { noSuchOption: true } }),
  config("options", { options: { reportUnusedDisableDirectives: "error", denyWarnings: true } }, { "b.js": COMMENTS }),
  config("options max warnings", { options: { maxWarnings: 0 }, categories: { style: "warn" } }),
  config("options respect directives", { options: { respectEslintDisableDirectives: false } }, { "b.js": COMMENTS }),
  config("invalid severity", { rules: { "no-debugger": "loud" } }),
  config("numeric severity", { rules: { "no-debugger": 2, eqeqeq: [1, "always"], "no-var": 0 } }),
  config("invalid severity number", { rules: { "no-debugger": 7 } }),
  config("options on rule without options", { rules: { "no-debugger": ["error", { a: 1 }] } }),
  config("invalid rule options", { rules: { "no-unused-vars": ["error", { vars: "nope" }], eqeqeq: ["error", "never-ever"] } }),
  config("rules is a list", { rules: ["no-debugger"] }),
  config("unknown category", { categories: { "no-such-category": "error" } }),
  config("categories", { categories: { correctness: "off", style: "error", restriction: "warn" } }),
  config("every plugin", {
    plugins: ["eslint", "typescript", "unicorn", "oxc", "react", "import", "jsdoc", "jest", "vitest", "jsx-a11y",
      "nextjs", "react-perf", "promise", "node", "vue"],
    categories: { correctness: "error", nursery: "warn" },
  }),
  config("no plugins", { plugins: [], categories: { correctness: "error", style: "error" } }),
  config("plugin aliases", {
    plugins: ["eslint-plugin-react", "react-hooks", "@typescript-eslint/eslint-plugin", "import-x", "jsx-a11y-x", "deepscan"],
    rules: {
      "react-hooks/exhaustive-deps": "error", "@typescript-eslint/no-unused-vars": "error", "import-x/no-cycle": "warn",
      "@typescript-eslint/ban-types": "error", "react/jsx-key": "error",
    },
  }),
  config("same rule under two names", {
    rules: { "no-unused-vars": "off", "@typescript-eslint/no-unused-vars": "error", "eslint/no-debugger": "warn", "no-debugger": "off" },
  }),
  config("bad glob in override", { overrides: [{ files: ["{a"], rules: { "no-debugger": "off" } }] }),
  config("override without files", { overrides: [{ rules: { "no-debugger": "off" } }] }),
  config("unknown rule in override", { overrides: [{ files: ["*.js"], rules: { "no-such-rule": "error" } }] }),
  config("unknown plugin in override", { overrides: [{ files: ["*.js"], plugins: ["no-such-plugin"] }] }),
  config("override adds a plugin", {
    categories: { correctness: "error", suspicious: "error", restriction: "warn" },
    overrides: [
      { files: ["*.tsx"], plugins: ["react", "jsx-a11y"], rules: { "react/jsx-key": "warn" } },
      { files: ["a.js"], rules: { "no-debugger": "off", eqeqeq: ["error", "smart"] } },
      { files: ["*.js"], excludeFiles: ["a.js"], rules: { "no-debugger": "error" }, globals: { alert: "off" } },
    ],
  }, { "b.js": CODE, "c.tsx": "export const C = () => [1].map(() => <img onClick={f} />);\ndebugger;\n" }),
  config("missing extends", { extends: ["./no-such-file.json"] }),
  config("named extends", { extends: ["eslint:recommended"] }),
  config("circular extends", { extends: ["./b.json"] }, { "b.json": { extends: ["./.oxlintrc.json"] } }),
  config("extends", { extends: ["./b.json", "./c.json"], rules: { "no-debugger": "warn" } }, {
    "b.json": { plugins: ["react"], rules: { "no-debugger": "off", eqeqeq: "error" } },
    "c.json": { categories: { style: "warn" }, rules: { eqeqeq: "off" } },
  }),
  config("two config files", { rules: {} }, { ".oxlintrc.jsonc": "{}" }),
  config("ignore patterns", { ignorePatterns: ["b.js", "gen/**"] }, { "b.js": CODE, "gen/c.js": CODE }),
  config("invalid ignore patterns", { ignorePatterns: ["../a.js"] }),
  config("env and globals", { env: { browser: true, nope: true }, globals: { a: "readonly", b: "nope" }, rules: { "no-undef": "error" } }),
  config("settings", {
    plugins: ["jsx-a11y", "react", "nextjs"],
    settings: { "jsx-a11y": { components: { Link: "a" } }, react: { version: "18.2.0" }, next: { rootDir: "." } },
  }),
  {
    name: "js config without node",
    group: "config errors",
    files: { "oxlint.config.ts": "export default {};\n", "a.js": CODE },
    runs: LINT,
  },
  {
    name: "nested configs",
    group: "nested configs",
    files: {
      ".oxlintrc.json": { rules: { "no-debugger": "error" } },
      "a.js": CODE,
      "warn/.oxlintrc.json": { rules: { "no-debugger": "warn", eqeqeq: "error" } },
      "warn/a.js": CODE,
      "warn/deep/a.js": CODE,
      "off/.oxlintrc.json": { extends: ["../.oxlintrc.json"], rules: { "no-debugger": "off" }, ignorePatterns: ["skip.js"] },
      "off/a.js": CODE,
      "off/skip.js": CODE,
      "plugin/.oxlintrc.jsonc": "{ /* c */ \"plugins\": [\"react\", \"import\"], \"categories\": { \"style\": \"error\" } }",
      "plugin/a.jsx": "import b from './b.jsx';\nexport default () => [1].map(() => <b />);\n",
      "plugin/b.jsx": "import a from './a.jsx';\nexport const c = a;\n",
    },
    runs: [
      [], ["--disable-nested-config"], ["-c", "warn/.oxlintrc.json"], ["warn", "off/a.js"], ["-D", "all"], ["--print-config"],
      ["--react-plugin", "-W", "no-debugger"], ["--rules"], ["--format=json"], ["--debug=files"],
    ],
  },
  ...[
    ["nested config with unknown rule", { rules: { "no-such-rule": "error" } }],
    ["nested config with unknown plugin", { plugins: ["no-such-plugin"] }],
    ["nested config with root option", { options: { denyWarnings: true } }],
    ["nested config with invalid json", "{"],
  ].map(([name, nested]) => ({
    name,
    group: "nested configs",
    files: { "a.js": CODE, "nested/.oxlintrc.json": nested, "nested/a.js": CODE },
    runs: [[], ["--disable-nested-config"], ["nested"]],
  })),
  {
    name: "disable comments",
    group: "disable comments",
    files: {
      "a.js": COMMENTS,
      "b.ts": COMMENTS,
      "c.jsx": "/* eslint-disable react/sort-comp */\nexport const C = () => <a>{/* eslint-disable-next-line */}{f({ ... b })}</a>;\n",
      "d.vue": `<script>\n${COMMENTS}</script>\n<script setup>\n// eslint-disable-next-line no-undef\nfoo;\n</script>\n`,
    },
    runs: [
      [], ["--report-unused-disable-directives"], ["--report-unused-disable-directives-severity=error"],
      ["--report-unused-disable-directives", "-A", "all"], ["--report-unused-disable-directives", "--format=json", "-D", "all"],
      ["--report-unused-disable-directives", "--quiet"], ["--report-unused-disable-directives", "-D", "indent", "-D", "rest-spread-spacing"],
    ],
  },
  {
    name: "disable comments with fixes",
    group: "disable comments",
    files: { "a.js": COMMENTS },
    runs: [["--report-unused-disable-directives", "--fix"], ["--report-unused-disable-directives", "--fix-suggestions", "-D", "all"]],
    writes: true,
  },
  { name: "init in an empty folder", group: "init", files: { "readme.txt": "" }, runs: [["--init"]], writes: true },
  { name: "init with a config", group: "init", files: { ".oxlintrc.json": {} }, runs: [["--init"]], writes: true },
  { name: "init with a js config", group: "init", files: { "oxlint.config.ts": "" }, runs: [["--init"]], writes: true },
  { name: "init and lint", group: "init", files: { "a.js": CODE }, runs: [["--init", "-D", "all", "--fix"]], writes: true },
  {
    name: "code that does not parse",
    group: "syntax errors",
    files: {
      "a.js": "const = 1;\n", "b.ts": "let a: = 1;\n", "c.js": "\u0000\u0001", "d.js": "", "e.js": "\ufeffdebugger;\r\nvar a;\r\n",
      "f.vue": "<script>let</script>", "g.svelte": "<script>debugger</script>", "h.astro": "---\ndebugger\n---\n<a />",
    },
    runs: [[], ["-D", "all"], ...["checkstyle", "agent", "github", "gitlab", "json", "junit", "sarif", "stylish", "unix"].map((f) => [`--format=${f}`])],
  },
  {
    name: "nothing to lint",
    group: "syntax errors",
    files: { "readme.md": "# nothing\n" },
    runs: [[], ["--no-error-on-unmatched-pattern"], ["--format=json"], ["--format=sarif"], ["--format=junit"], ["--debug=files"]],
  },
];
