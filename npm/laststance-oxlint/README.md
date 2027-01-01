# @laststance/oxlint

One package with [Oxlint](https://oxc.rs/docs/guide/usage/linter) and the ESLint rules that Oxlint does not have yet, all in Rust. It replaces the `oxlint` package. Your config, CLI flags, output and editor setup keep working.

Oxlint takes in more ESLint plugins over time. Until it has the ones that you use, this package runs them next to the rules of Oxlint. Once Oxlint ships a rule, its version becomes the default here too, and an option keeps the behavior of ESLint.

Find a rule: https://laststance.github.io/oxc/

## Install

If your project uses `oxlint`, point that name at this package:

```sh
pnpm add -D oxlint@npm:@laststance/oxlint@latest
```

Scripts, `import { defineConfig } from "oxlint"` and editors still find `oxlint`. For a new project the command is the same.

## Turn on a plugin

Oxlint has no built-in version of these plugins. List them in `plugins`, then turn on their rules:

```json
{
  "plugins": ["typescript", "unicorn", "oxc", "react", "@eslint-react", "storybook"],
  "rules": {
    "@eslint-react/no-missing-key": "error",
    "storybook/await-interactions": "error"
  }
}
```

`typescript`, `unicorn` and `oxc` are on by default. A `plugins` list replaces that default, so name them if you want to keep them.

| Name in `plugins` | Ported from |
| --- | --- |
| `@eslint-react` | `@eslint-react/eslint-plugin` |
| `@laststance/react-next` | `@laststance/react-next-eslint-plugin` |
| `browser-security` | `eslint-plugin-browser-security` |
| `expo` | `eslint-plugin-expo` |
| `import-x` | `eslint-plugin-import-x` |
| `prettier` | `eslint-plugin-prettier` |
| `react-you-might-not-need-an-effect` | `eslint-plugin-react-you-might-not-need-an-effect` |
| `sort-keys-custom-order` | `eslint-plugin-sort-keys-custom-order` |
| `sort-keys-fix` | `eslint-plugin-sort-keys-fix` |
| `storybook` | `eslint-plugin-storybook` |

Added rules stay off until your config names them. `categories` and `-D all` do not turn them on.

If you load a plugin through `jsPlugins`, the JavaScript version still runs. The Rust version takes over once `plugins` lists the name.

## Get the same reports as ESLint

Oxlint words some messages and marks some code differently from ESLint. This option uses the message, position and fix of the ESLint original:

```json
{
  "options": { "eslintParity": true }
}
```

Without it, every rule that `oxlint` has behaves as in `oxlint`.

The option also makes `eslint-disable` comments hide exactly what they hide in ESLint, and it runs rules on TypeScript files with errors that only `tsc` reports.

Some rules cannot match in every case. The [rule search](https://laststance.github.io/oxc/?parity=not-supported) lists them, each with the smallest program that differs and the cause.

## Prettier as a rule

Do not run `--fix` with `prettier/prettier` and other rules about layout, such as `indent`, `semi` or `quotes`. They change the same code in different ways, and two such fixes in one run can break it. ESLint has the same problem. [`eslint-config-prettier`](https://github.com/prettier/eslint-config-prettier) lists the rules to turn off.

## Rules that read types

Set both options. The type checker is inside the package, so there is nothing else to install:

```json
{
  "options": { "typeAware": true, "eslintParity": true },
  "rules": { "typescript/no-floating-promises": "error" }
}
```

On Linux, `ulimit -v` must be `unlimited` for these rules. The type checker reserves 32 GB of addresses, but only takes the memory that it needs.

## Speed

Median of 10 runs on an Apple M4 Max with 16 cores. Both linters got the same files and the same rules with default options, without a cache.

| Files | Rules | This package | ESLint, default settings (one thread) | |
| --- | --- | --- | --- | --- |
| 248 | 849 without types | 0.064 s | 6.65 s | 103 times faster |
| 2,578 | 849 without types | 0.681 s | 95.2 s | 140 times faster |
| 245 | 75 with types | 0.144 s | 5.89 s | 41 times faster |
| 995 | 76 with types | 0.405 s | 31.7 s | 78 times faster |

- This package uses all cores by default, and ESLint one thread. With `--concurrency=auto`, ESLint took 2.95 s for the first row, 46 times the time of this package.
- Rules with types start slower, because the linter has to load the TypeScript project. For the third row that alone takes 0.09 s.
- With the same config as `oxlint`, this package takes the same time within the spread of the runs. A start takes about 0.5 ms longer, because the binary is larger.
- With `eslintParity`, the rules that `oxlint` has too take 1.25 to 1.35 times the time that they take in `oxlint`. They do more, because they report what ESLint reports.

## Versions

A release follows the `oxlint` release with the same major and minor version. The patch number is the upstream patch times 100, plus our own revision, which starts at 0. So the first release for `oxlint` 1.100.0 is `1.100.0`, and our revision 3 of it is `1.100.3`. `oxlint --version` prints the upstream version.

## License

MIT. `ESLINT-RULES-LICENSE` holds the notices of the plugins that the rules come from, and of the libraries that these use. `TSRS-LICENSE` holds those of the TypeScript checker inside the binary, which is Apache-2.0.
