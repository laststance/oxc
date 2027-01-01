/**
 * How Prettier formats a file with some options, in the words of `port_cases/prettier_format.rs`.
 *
 * `oxc_formatter` does the work and has its own tests. This is about the options, and about the
 * languages in template literals. So it formats the same few programs with all kinds of options.
 *
 * `library-ports.mjs` calls it.
 */
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { basename, join } from "node:path";

const prettier = createRequire(join(import.meta.dirname, "../node_modules/eslint-plugin-prettier/package.json"))("prettier");

/** A plugin that only adds a language. None is installed here. */
const OTHER_LANGUAGE = { languages: [] };

export async function want({ file, source, options }) {
  if (Array.isArray(options.plugins)) options = { ...options, plugins: options.plugins.map((name) => (name === "prettier-plugin-svelte" ? OTHER_LANGUAGE : name)) };
  try {
    return `formatted\n${await prettier.format(source, { ...options, filepath: file })}`;
  } catch {
    return "refused\n";
  }
}

/** The names of the languages that a formatter in Rust can format, as a code block in Markdown writes them. */
const NO_FORMATTER = ["glimmer", "mdx", "mjml", "lwc"];
const { languages } = await prettier.getSupportInfo();
const LANGUAGES = languages
  .filter(({ parsers }) => !NO_FORMATTER.includes(parsers[0]))
  .flatMap(({ name, aliases = [], extensions = [], parsers }) =>
    [name, name.toLowerCase(), ...aliases, ...extensions.map((extension) => extension.slice(1))].map((language) => [language, parsers[0]]));
/** Code in the language of a parser. */
const SAMPLES = {
  babel: ["a  ('b')", "<a b='c'/>"], flow: ["let a:b='c'"], typescript: ["let a:b='c'"],
  css: ["a{b:'c'}"], scss: ["a{b:$c;// d\n}"], less: ["@a:b;c{.d()}"], graphql: ["{a{b}}"],
  "json-stringify": ["{'a':[1,2]}"], json: ["{'a':[1,2]}"], jsonc: ["{'a':[1,2] // b\n}"], json5: ["{'a':[1,2]}"],
  html: ["<p (a)='b=c;d()'>d</p>"], angular: ["<p (a)='b=c;d()'>d</p>"], vue: ["<template><a/></template>"], markdown: ["* a"], yaml: ["a:   'b'\nc: {d: e}"],
};
const VUE = [
  "\n<p>{{bb|cc}}</p>\n", "\n<p>{{ b?'c':\"d\" }}</p>\n", "<a :b=\"{c:1}\" @d=\"e($event)\"/>", "<a @b=\"c=d\"/>", "<a @b=\"()=>c\"/>",
  "<a v-for=\"(b,c) in d\"/>", "<a v-for=\"b of  c\"/>", "<a v-slot=\"{b,c}\"/>", "<a #b=\"c\"/>", "<a v-if=\"b&&c\" v-model=\"d['e']\"/>",
  "\n<p>{{ {a:{b:1} } }}</p>\n", "\n<p>{{ a,b }}</p>\n", "<a :b=\"c,d\"/>", "<a :b=\"c // d\"/>", "<a v-if=\"b,c\"/>", "<a @b=\"c,d\"/>", "<a @b=\"function(){c();}\"/>", "<a @b=\"{c}\"/>", "<a @b=\"({c}).d\"/>",
  "<a :b=\"cccccccccccccccccccccccccc(dddddddddddddddddd, eeeeeeeeeeeeeeeeeeeeee, fffffffffffffffffff)\"/>", "<a v-if=\"(b,c)\"/>",
  "<a v-for=\"b in ccccccccccccccccccccccccccc.dddddddddddddddddddddddd(eeeeeeeeeeeeeeeee).ffffffffffffffff()\"/>",
].map((template) => `<template>${template}</template>`).concat("<script setup lang=\"ts\" generic=\"A extends  B,C\">let a:b</script>", "<script>a  ('b')</script>\n<style>a{b:c}</style>");
const inMarkdown = ([language, code]) => `markdown\`\n  \\\`\\\`\\\`${language}\n${code.split("\n").map((line) => `  ${line.replaceAll("`", "\\`").replaceAll("${", "\\${")}`).join("\n")}\n  \\\`\\\`\\\`\n\``;

const VALUES = {
  semi: [true, false],
  singleQuote: [true, false],
  jsxSingleQuote: [true, false],
  bracketSpacing: [true, false],
  bracketSameLine: [true, false],
  jsxBracketSameLine: [true, false],
  singleAttributePerLine: [true, false],
  useTabs: [true, false],
  tabWidth: [1, 2, 3, 4, 8],
  printWidth: [-1, 0, 1, 20, 40, 80, 100, 320],
  quoteProps: ["as-needed", "consistent", "preserve"],
  trailingComma: ["all", "es5", "none"],
  arrowParens: ["always", "avoid"],
  objectWrap: ["preserve", "collapse"],
  experimentalOperatorPosition: ["start", "end"],
  htmlWhitespaceSensitivity: ["css", "strict", "ignore"],
  proseWrap: ["preserve", "always", "never"],
  endOfLine: ["lf", "crlf", "cr", "auto"],
  embeddedLanguageFormatting: ["auto", "off"],
  requirePragma: [true, false],
  checkIgnorePragma: [true, false],
  parser: ["babel", "acorn", "espree", "meriyah", "babel-flow", "flow", "typescript", "babel-ts"],
};
/** Values that no option, or only some options take. */
const OTHER_VALUES = [null, "", "no", "true", 0, 1, 2.5, "2", [], {}];
/** `oxc_formatter` does not format a part of a file. */
const RANGE_VALUES = OTHER_VALUES.filter((value) => typeof value !== "number" || value % 1);

/** `oxc_formatter` keeps the quotes with `quoteProps: "consistent"`. Prettier does not with these parsers. */
const QUOTED_NUMBER = "{'1':1, c: 2}";
const WITHOUT_TYPES = ["babel", "acorn", "espree", "meriyah"];

/** TypeScript for which `prettier_layout.rs` changes what the formatter wrote. */
const KEPT_PROGRAMS = readFileSync(join(import.meta.dirname, "prettier_format.kept.jsonl"), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line).source);

/** The programs, by the name of the file. */
const PROGRAMS = {
  "a.js": [
    "",
    " \n\t ",
    "a  ()",
    "const a = {'b':1, c:[1,2,3], 'd-e':\"it's\"}; f(x=>x)",
    "const a = {1:1, 'b':2}",
    `const a = ${QUOTED_NUMBER}`,
    "const a = {\n b:1, c:2}; const d = {b:1,\nc:2}",
    "const fooooooooooo = baaaaaaaaaaaaaaaaar + baaaaaaaaaaaaaaaz + quxxxxxxxxxxxxxxxxxxx + quuuuuuuuuuuuuux",
    "const a = <b c='d' e=\"f\" gggggggggggggggggggggg={hhhhhhhhhhhhhhhhhhhhhhhhh} iiiiiiiiiiiiii>j</b>;",
    "[a,b].map(c=>{if(c){d()}})",
    "/** @format */\na  ()",
    "/** @prettier */\na  ()",
    "/** @noformat */\na  ()",
    "/** @noprettier */\na  ()",
    "/**\n * Text\n * @format\n */\n\na  ()",
    "/* @format */ a  ()",
    "/** x @format */\na  ()",
    "/** @formatted */\na  ()",
    "// @format\na  ()",
    "a  ()\n/** @format */",
    "#!/usr/bin/env node\n/** @format */\na  ()",
    "#!/usr/bin/env node",
    "/** @format",
    "a\r\n  ()\r\n",
    "a  ()\r\nb\n",
    "a  ()\nb\r\n",
    "a  ()\rb",
    "a b",
    "a(",
    "styled.a`color:red;&:hover{content:\"b\"}`",
    "css`a{content:'b';color:${c};  margin:0 1px}`",
    "css`a:is(b,c){grid:\"a b\" 1px / 2px;background:URL(x.png)}`",
    "css`$a:(b:1,c:2);`",
    "gql`query A($b:C){d(e:$b){f,g}} ${h}`",
    "gql`{a(b:{c:1,d:\"e\"})}`",
    "graphql(schema,`{a{b}}`)",
    "html`<a   href='b' >${c}</a>`",
    "html`<div><p>a</p><p>b</p></div>`",
    "html`<p>a</p><p>b</p>`",
    "html` <p>a</p><p>b</p> `",
    "html`<a class=\"b\" cccccccccccccccccccc=\"d\" eeeeeeeeeeeeeeeeeeeee=\"f\" ggggggggggggggggggg=\"h\">i</a>`",
    "html`<input class=\"b\" cccccccccccccccccccc=\"d\" eeeeeeeeeeeeeeeeeeeee=\"f\" ggggggggggggggggggg=\"h\">`",
    "html`<span> a </span><b>c</b>`",
    "html`<style>a{color:red}</style>`",
    "html`<a style=\"color:red;margin:0\">b</a>`",
    "html`<script>a  ('b')</script>`",
    "html`<script type=\"module\">import a from 'b';await  c</script>`",
    "html`<script type=\"module\">a  ('b')</script>`",
    "html`<script>with(a)b  ()</script>`",
    "html`<script>let await  =1</script>`",
    "html`<script lang=\"ts\">let a:b=c</script>`",
    "html`<script type=\"application/json\">{\"a\":1,  \"b\":[1,2]}</script>`",
    "html`<script type=\"text/html\"><p>a</p><p>b</p></script>`",
    "html`<script type=\"text/html\"><p>${a}</p></script>`",
    "html`<script type=\"text/markdown\"># a</script>`",
    "html`<a onclick=\"b  ('c')\">d</a>`",
    "html`<a onclick='b  (\"c\")'>d</a>`",
    "html`<a onclick=\"b()\">d</a>`",
    "html`<a onclick=\"b();c()\">d</a>`",
    "/* HTML */ `<p>a</p>`",
    "/* GraphQL */ `{a{b}}`",
    "markdown`\n  # a\n  * b\n  * c\n`",
    "md`\n  aaaaaaaaaaaaaaaaaa bbbbbbbbbbbbbbbbbbbbbbbbbbb ccccccccccccccccccccccccc ddddddddddddddddddddddddd eeeeeeeeeee\n`",
    "markdown`\n  -   a\n  -   b\n`",
    "markdown`\n  [a]: b 'c'\n\n  [d](e 'f')\n`",
    ...[["toml", "a=1"], ["sh", "a   b"], ["", "a   b"], ["JavaScript", "a  ()"], ["js", "a b"], ["css", "a{"], ["yaml", "a:\n- b\n- c:   d\n  e: [f]"], ...VUE.map((code) => ["vue", code])].map(inMarkdown),
  ],
  "a.ts": [
    "const a = <b>c;",
    `const a = {1:1, 'b':2}; const b = ${QUOTED_NUMBER}; const d = {'e':1}`,
    "let a:b='c'",
    "class A { b() {} b() {} }",
    "type A={b:1,c?:2}|{d:3}",
    "type A = import(b);",
    "enum A{b='c',d}",
    ...["<a>{{b|c:d}}</a>", "<a>{{ {b:{c:1} } }}</a>", "<a *ngIf=\"b|async  as c\"></a>", "<a *ngIf=\"{b:1,c:d|async} as e\"></a>", "@if (a|async ; as b) {<c />}", "<a>{{ b }}</a>", "<a>{{ b ? 'c' : \"d\" }}</a>", "<a [b]=\"c\" (d)=\"e($event)\" *ngIf=\"f;else g\" [(h)]=\"i\">j</a>", "<a [b]=\"{c:1,d:[2]}\"></a>", "<a [b]=\"c|d:'e'\"></a>", "<a b=\"c{{d}}e{{f|g}}\"></a>", "<a (b)=\"c=d;e()\"></a>", "<a *ngFor=\"let b of c;trackBy:d;let i=index\">{{b.e}}</a>", "@if (a  ==b) {<c />}", "@for (a of b;track a.id) {<c/>}", "@let a=b;", "<a>{{ bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.cccccccccccccccccccccccccccccc(dddddddddddddd) | eeeeeeeeeeeee }}</a>", "<a [bbbbbbbbbbbbbb]=\"{ccccccccccccccccccc: 1, ddddddddddddddddddddd: 2, eeeeeeeeeeeeeeeeeeeeeeeee: 3}\"></a>", "<a [b]=\"ccccccccccccccccccccccccc(ddddddddddddddddddddddddd, eeeeeeeeeeeeeeeeeeeeeeeeeeeeee, fffffffffff)\"></a>", "<a [b]=\"'c'\" [d]='\"e\"'></a>"]
      .map((template) => `@Component({selector:'a',template:\`${template}\`}) class A {}`),
    "@Component({styles:[`a{b:c}`],template:'<a></a>'}) class A {}",
    "@Component({styles:`a{b:c}`}) class A {}",
    ...KEPT_PROGRAMS,
  ],
  "a.tsx": ["const a = <T,>(b:T)=><c d='e'/>"],
  "a.mjs": ["import a from 'b';await  c"],
  "a.cjs": ["with(a)b  ()", "return  a"],
};

/**
 * Programs with an error that only `tsc` reports, which Prettier formats.
 *
 * `oxc_formatter` reads another tree for the ones that match. It refuses the first group, see
 * `INCOMPLETE_TREES` in `prettier_format.rs`. In the second, Prettier drops a part of the code, or both
 * lay it out in another way. `not-supported.jsonl` has one of each kind.
 */
const INCOMPLETE = /accessor (declare|readonly)|(declare|readonly) accessor|accessor x\?|\(this[^)]*\)(: T)? =>|(constructor|new )\(this|\[a: \.\.\.|\[a\?:|\[a: string, |b=\{\}|\?\?.*\|\||&&.*\?\?|^(x = )?\/a\//;
const OTHER_LAYOUT = /\boverride (export |public |private |protected |static )?constructor|\.\.\.a = 1|\(a\) enum|await;/;
const PROGRAMS_WITH_ERRORS = readFileSync(join(import.meta.dirname, "../../../crates/oxc_linter/src/eslint_parity/cases/utils/accepted_errors.jsonl"), "utf8")
  .split("\n").filter(Boolean).map((line) => JSON.parse(line))
  .filter(({ input: { code, ecmaVersion }, want }) => !ecmaVersion && want.startsWith("read") && !INCOMPLETE.test(code) && !OTHER_LAYOUT.test(code))
  .map(({ input: { code, path } }) => ({ file: basename(path), source: code, options: {} }));

const OPTIONS = Object.entries(VALUES).flatMap(([name, values]) => [...values, null].map((value) => ({ [name]: value })));

/** Vue templates with a filter or with `a, b`. */
const VUE_FILTER_OR_SEQUENCE = /\{\{(bb\|cc| a,b )\}\}|"\(?(b,c|c,d)\)?"/;

/**
 * Whether the file can come to the rule with these options.
 *
 * No project reads TypeScript with a parser for Flow, or decorators with one that has none. And
 * `oxc_formatter` has no `tabWidth` of 0, on which Prettier runs forever for some templates. The last
 * two are in `not-supported.jsonl`: quotes around a number, and a filter or `(a, b)` that does not fit
 * its line.
 */
const fits = ({ file, source, options }) => !(/tsx?$/.test(file) && ["acorn", "espree", "meriyah", "flow", "babel-flow"].includes(options.parser)) && options.tabWidth !== 0
  && !(source.includes(QUOTED_NUMBER) && options.quoteProps === "consistent" && WITHOUT_TYPES.includes(options.parser ?? (/tsx?$/.test(file) ? "typescript" : "babel")))
  && !(VUE_FILTER_OR_SEQUENCE.test(source) && typeof options.printWidth === "number" && options.printWidth <= 20);

export const seeds = () => [
  ...LANGUAGES.flatMap(([language, parser]) => SAMPLES[parser].map((code) => ({ file: "a.js", source: inMarkdown([language, code]), options: {} }))),
  ...Object.entries(PROGRAMS).flatMap(([file, sources]) => sources.flatMap((source) => [{}, ...OPTIONS].map((options) => ({ file, source, options })))),
  ...[...Object.keys(VALUES), "insertPragma", "plugins"].flatMap((name) => OTHER_VALUES.map((value) => ({ file: "a.js", source: "a  ()", options: { [name]: value } }))),
  ...[[], ["prettier-plugin-svelte"], ["./a.js"]].map((plugins) => ({ file: "a.js", source: "a  ()", options: { plugins } })),
  ...["rangeStart", "rangeEnd"].flatMap((name) => RANGE_VALUES.map((value) => ({ file: "a.js", source: "a  ()", options: { [name]: value } }))),
  ...PROGRAMS_WITH_ERRORS,
].filter(fits);

export function generate({ pick, chance, some }) {
  const file = pick(Object.keys(PROGRAMS));
  const names = some(5, () => pick(Object.keys(VALUES)), 1);
  const options = Object.fromEntries(names.map((name) => [name, chance(3) ? pick(OTHER_VALUES) : pick(VALUES[name])]));
  const input = { file, source: pick(PROGRAMS[file]), options };
  return fits(input) ? input : generate({ pick, chance, some });
}
