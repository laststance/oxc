# Known differences from ESLint

These come from the parser or the CLI, so no rule can remove them. Differences of single rules are in `not-supported.jsonl`. The comparison counts programs that Oxc cannot parse apart, never as a pass.

| What | ESLint | `@laststance/oxlint` with `eslintParity` |
| --- | --- | --- |
| A file with a byte order mark | Columns on line 1 count from behind the mark | Columns on line 1 are one higher in the CLI output. The comparison corrects for this. |
| A `#!` line behind a byte order mark | Runs the rules, because it takes the mark away first | Reports a parsing error |
| `using a = b;` at the top of a script | Runs the rules | Reports a parsing error, as the specification asks |
| A report that ends at column 0, or behind the last line | Prints that position | Prints the same place as the end of the line before, or the end of the file |
| A report on line 0, which some rules give without `strictNullChecks` | Prints line 0 | Prints line 1, column 1 |
| `await (x)` at the top of a TypeScript file without imports, linted with types | TypeScript reads a call of `await`. Another `await x` in the file does not change that. | Reads a call too, but not if the file also has an `await x`. The comparison counts such a program as one that Oxc cannot parse. |
| Rules that read types | TypeScript 6.0.3, the version that typescript-eslint supports | `tsrs`, which follows TypeScript 7. It ships other `lib.*.d.ts` files, gives up at another place when a type depends on itself, reads `let x = ([])` as `never[]` in place of `any[]`, declares less for an assignment such as `Factory.a = 1` in a `.js` file, gives a function `f` a member for `f[('a')] = 1` with parentheses, narrows `(a satisfies T).b` like `a.b`, can name the parts of `A \| B` or the properties of an object type in another order, and cuts a long type off at another place. The comparison uses the files of version 6, real projects may print a type in either way, and generated programs avoid the rest. |
| Flow syntax | Works with the Babel or Hermes parser | Not supported, Oxc does not parse Flow |
| Code that TypeScript rejects but typescript-eslint parses, such as `class A { foo() {} foo() {} }` | Runs the rules | Runs the rules too, except where the parser of Oxc stops in the middle of the file: `x?.a = 1`, `1 = 2`, an index signature without a type (`[key: string];`) or without parameters (`[];`), a `this` parameter that is not the first, a rest element that is not the last, `if (a) class A {}`, `x = { await };`, `declare export type T = 1;`. `node early-errors.mjs` lists them all. |
| A typed project whose `tsconfig.json` sets `jsx: react-jsx`, `jsxFactory` or `jsxFragmentFactory` | Takes the names that JSX stands for from it | Takes them from `parserOptions.jsxPragma` and `jsxFragmentName` only. Set them for the same result. |
| A `this` parameter of an arrow function, `(this: T) => 1`, which does not compile | Takes it as a parameter | Drops it, as the tree of Oxc has none. `no-unused-vars` and `no-undef` do not report it or its type. |
| The second name of an index signature, `[a: string, b: string]: T`, which does not compile | Takes both names | Drops the second name, as the tree of Oxc has room for one. Rules about names do not report it. |
| The default value of a rest parameter, `(...a = 1) => a`, which does not compile | Drops the value | Keeps the value, so `complexity` counts it, rules look inside it, and `id-match` does not report `a` |
| Code that typescript-eslint rejects and Oxc reads without any error, such as `this?.#x`, `import source x from "m"`, `class C { in constructor() {} }`, ``enum E { [`a`] }`` or `yield` as the name of an index signature of an interface inside a generator | Reports a parsing error | Runs the rules |
| `export @d default class C {}`, `@d export as namespace N;`, and U+0085 or U+200B between two tokens of a TypeScript file | Reads both | Reports a parsing error. Oxc builds another tree for them. |
| A typed project whose `tsconfig.json` sets `baseUrl` | Finds `import "a"` in that folder | Does not look there, because TypeScript 7 has no `baseUrl`. `paths` start at the folder of the `tsconfig.json`. |
| A rule that stops ESLint with an error of its own, such as `no-single-use-hook-file` in a project with a missing file | Prints the error and lints nothing more | Reports the same text at the start of each file, and the other rules go on |
| `export @d default class C {}`, `@d abstract default class C {}`, `@d export as namespace N;`, and U+0085 or U+200B between two tokens of a TypeScript file | Reads both | Reports a parsing error. Oxc builds another tree for them. |
| `/* eslint semi: "error" */` in a file | Turns the rule on for the file | Reads rules and options from the config file only. `/* eslint-disable */` comments and `/* global */` work. |
| A file with an upper-case extension, such as `A.TEST.TS` | Lints it if `files` in the config matches it | Lints no such file, like Oxlint without `eslintParity` |
| `// oxlint-disable-line` | Plain text | Works like `// eslint-disable-line`, and takes rule names without the plugin |
| Half of an emoji in a string, such as `"\ud800"`, in a message or a key | Prints it as it is | Prints its number, and can give no fix where ESLint does, or the other way around |
| `languageOptions.sourceType: "script"` for a `.js` file | Reads a script | Reads a module first, and a script only if that fails |
| `languageOptions.ecmaVersion` | Some rules follow it | Rules read `settings.languageOptions.ecmaVersion` |
| Top-level `await (` before other statements in a TypeScript file without imports | The TypeScript parser can list a statement twice, so a rule reports it twice | Reports it once |
| `import/resolver` and `import-x/resolver-next` with a resolver other than `node` and `typescript` | Runs the JavaScript of the resolver | Cannot run JavaScript. An installed resolver counts as `node`, a missing one gives the same error. An object in `resolver-next` is reported as invalid. |
| `import/parsers` and `import-x/parsers` | Runs the named parser for imported files | Oxc reads the files. A name with `typescript` in it turns types on, and all other names stand for ESLint's own parser. |
| Text of a parser error in an imported file | The words of ESLint's or TypeScript's parser | The same words for a wrong token, a missing semicolon and a `return` outside of a function. Other errors have the words of Oxc. |
| An imported JavaScript file with a syntax error, in which fewer than five characters stand between the name and the path of an import without `from`, such as `import a;'./b'` | `eslint-plugin-import-x` takes `a` for the default import of `./b` | Finds the import of `./b`, but not that `a` comes from there |
| `import/no-unused-modules` without an `.eslintrc` file, or with a pattern that matches no file | Throws, and ESLint stops | Runs as if the file was empty. A pattern without files counts for nothing. `ignorePatterns` of an `.eslintrc` file have no effect. |
| `--fix` with rules that read imported files, such as `import/named` | Writes all files after the last one is linted | Writes each file right after its fixes, as upstream Oxlint does. Another thread can read that file at the same moment and see only a part of it. |
| `no-unused-modules` when the linted text differs from the file on disk, as in an editor | Changes its list of exports with each linted text, so the order of the files matters | Compares with the files that were on disk when the run started |
| A line break between `await` and `using` in a TypeScript file | Reads one `await using` declaration, although the specification forbids the line break | Reads `await` and `using` apart |
