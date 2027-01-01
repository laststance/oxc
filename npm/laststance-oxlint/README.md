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

## Rules that this package adds

<!-- rules:start, written by npm/laststance-oxlint/write-rule-list.mjs -->

This package adds 450 rules that `oxlint` 1.100.0 does not have. Open a plugin to see them.

<details>
<summary><code>@eslint-react</code>: 141 rules of <code>@eslint-react/eslint-plugin</code> 5.30.10</summary>

`dom-no-dangerously-set-innerhtml`, `dom-no-dangerously-set-innerhtml-with-children`, `dom-no-find-dom-node`, `dom-no-flush-sync`, `dom-no-hydrate`, `dom-no-missing-button-type`, `dom-no-missing-iframe-sandbox`, `dom-no-render`, `dom-no-render-return-value`, `dom-no-script-url`, `dom-no-string-style-prop`, `dom-no-unknown-property`, `dom-no-unsafe-iframe-sandbox`, `dom-no-unsafe-target-blank`, `dom-no-use-form-state`, `dom-no-void-elements-with-children`, `error-boundaries`, `exhaustive-deps`, `globals`, `immutability`, `jsx-no-children-prop`, `jsx-no-children-prop-with-children`, `jsx-no-comment-textnodes`, `jsx-no-key-after-spread`, `jsx-no-leaked-dollar`, `jsx-no-leaked-semicolon`, `jsx-no-namespace`, `jsx-no-useless-fragment`, `naming-convention-context-name`, `naming-convention-id-name`, `naming-convention-ref-name`, `no-access-state-in-setstate`, `no-array-index-key`, `no-children-count`, `no-children-for-each`, `no-children-map`, `no-children-only`, `no-children-to-array`, `no-class-component`, `no-clone-element`, `no-component-will-mount`, `no-component-will-receive-props`, `no-component-will-update`, `no-context-provider`, `no-create-ref`, `no-direct-mutation-state`, `no-duplicate-key`, `no-forward-ref`, `no-implicit-children`, `no-implicit-key`, `no-implicit-ref`, `no-leaked-conditional-rendering`, `no-missing-component-display-name`, `no-missing-context-display-name`, `no-missing-key`, `no-misused-capture-owner-stack`, `no-nested-component-definitions`, `no-nested-lazy-component-declarations`, `no-set-state-in-component-did-mount`, `no-set-state-in-component-did-update`, `no-set-state-in-component-will-update`, `no-unnecessary-use-prefix`, `no-unsafe-component-will-mount`, `no-unsafe-component-will-receive-props`, `no-unsafe-component-will-update`, `no-unstable-context-value`, `no-unstable-default-props`, `no-unused-class-component-members`, `no-unused-props`, `no-unused-state`, `no-use-context`, `purity`, `refs`, `rsc-function-definition`, `rules-of-hooks`, `set-state-in-effect`, `set-state-in-render`, `static-components`, `unstable-exhaustive-deps`, `unsupported-syntax`, `use-memo`, `use-state`, `web-api-no-leaked-event-listener`, `web-api-no-leaked-fetch`, `web-api-no-leaked-intersection-observer`, `web-api-no-leaked-interval`, `web-api-no-leaked-resize-observer`, `web-api-no-leaked-timeout`

The plugin has a second name for 53 of them, and both work: `x-error-boundaries`, `x-exhaustive-deps`, `x-globals`, `x-immutability`, `x-no-access-state-in-setstate`, `x-no-array-index-key`, `x-no-children-count`, `x-no-children-for-each`, `x-no-children-map`, `x-no-children-only`, `x-no-children-to-array`, `x-no-class-component`, `x-no-clone-element`, `x-no-component-will-mount`, `x-no-component-will-receive-props`, `x-no-component-will-update`, `x-no-context-provider`, `x-no-create-ref`, `x-no-direct-mutation-state`, `x-no-duplicate-key`, `x-no-forward-ref`, `x-no-implicit-children`, `x-no-implicit-key`, `x-no-implicit-ref`, `x-no-leaked-conditional-rendering`, `x-no-missing-component-display-name`, `x-no-missing-context-display-name`, `x-no-missing-key`, `x-no-misused-capture-owner-stack`, `x-no-nested-component-definitions`, `x-no-nested-lazy-component-declarations`, `x-no-set-state-in-component-did-mount`, `x-no-set-state-in-component-did-update`, `x-no-set-state-in-component-will-update`, `x-no-unnecessary-use-prefix`, `x-no-unsafe-component-will-mount`, `x-no-unsafe-component-will-receive-props`, `x-no-unsafe-component-will-update`, `x-no-unstable-context-value`, `x-no-unstable-default-props`, `x-no-unused-class-component-members`, `x-no-unused-props`, `x-no-unused-state`, `x-no-use-context`, `x-purity`, `x-refs`, `x-rules-of-hooks`, `x-set-state-in-effect`, `x-set-state-in-render`, `x-static-components`, `x-unsupported-syntax`, `x-use-memo`, `x-use-state`

</details>
<details>
<summary><code>@laststance/react-next</code>: 24 rules of <code>@laststance/react-next-eslint-plugin</code> 2.4.0</summary>

`all-memo`, `jsx-no-useless-fragment`, `no-context-provider`, `no-deopt-use-callback`, `no-deopt-use-memo`, `no-direct-use-effect`, `no-duplicate-key`, `no-forward-ref`, `no-jsx-iife`, `no-jsx-without-return`, `no-missing-button-type`, `no-missing-component-display-name`, `no-missing-key`, `no-nested-component-definitions`, `no-prop-drilling`, `no-react-context`, `no-set-state-prop-drilling`, `no-single-use-hook-file`, `no-use-reducer`, `prefer-stable-context-value`, `prefer-usecallback-for-memoized-component`, `prefer-usecallback-might-work`, `prefer-usememo-for-memoized-component`, `prefer-usememo-might-work`

</details>
<details>
<summary><code>nextjs</code>: 1 rule of <code>@next/eslint-plugin-next</code> 16.5.3</summary>

`no-location-assign-relative-destination`

</details>
<details>
<summary><code>typescript</code>: 15 rules of <code>@typescript-eslint/eslint-plugin</code> 8.79.0</summary>

`member-ordering`, `naming-convention`, `no-invalid-this`, `no-misleading-return-type`, `no-type-alias`, `no-unnecessary-type-annotations`, `no-unsafe-never`, `no-unsafe-operand`, `no-unused-destructure-type-properties`, `prefer-at`, `prefer-destructuring`, `require-types-exports`, `restrict-comparison-operands`, `sort-type-constituents`, `typedef`

</details>
<details>
<summary><code>eslint</code>: 94 rules of <code>eslint</code> 10.17.0</summary>

`array-bracket-newline`, `array-bracket-spacing`, `array-element-newline`, `arrow-parens`, `arrow-spacing`, `block-spacing`, `brace-style`, `camelcase`, `comma-dangle`, `comma-spacing`, `comma-style`, `computed-property-spacing`, `consistent-this`, `dot-location`, `eol-last`, `func-call-spacing`, `function-call-argument-newline`, `function-paren-newline`, `generator-star-spacing`, `id-blacklist`, `implicit-arrow-linebreak`, `indent`, `indent-legacy`, `jsx-quotes`, `key-spacing`, `keyword-spacing`, `line-comment-position`, `linebreak-style`, `lines-around-comment`, `lines-around-directive`, `lines-between-class-members`, `max-len`, `max-statements-per-line`, `multiline-comment-style`, `multiline-ternary`, `new-parens`, `newline-after-var`, `newline-before-return`, `newline-per-chained-call`, `no-buffer-constructor`, `no-catch-shadow`, `no-confusing-arrow`, `no-dupe-args`, `no-extra-parens`, `no-extra-semi`, `no-floating-decimal`, `no-invalid-this`, `no-mixed-operators`, `no-mixed-spaces-and-tabs`, `no-multi-spaces`, `no-multiple-empty-lines`, `no-native-reassign`, `no-negated-in-lhs`, `no-new-object`, `no-new-symbol`, `no-octal`, `no-octal-escape`, `no-restricted-modules`, `no-restricted-syntax`, `no-return-await`, `no-spaced-func`, `no-tabs`, `no-trailing-spaces`, `no-undef-init`, `no-whitespace-before-property`, `nonblock-statement-body-position`, `object-curly-newline`, `object-curly-spacing`, `object-property-newline`, `one-var-declaration-per-line`, `operator-linebreak`, `padded-blocks`, `padding-line-between-statements`, `prefer-reflect`, `quote-props`, `quotes`, `require-atomic-updates`, `rest-spread-spacing`, `semi`, `semi-spacing`, `semi-style`, `space-before-blocks`, `space-before-function-paren`, `space-in-parens`, `space-infix-ops`, `space-unary-ops`, `spaced-comment`, `strict`, `switch-colon-spacing`, `template-curly-spacing`, `template-tag-spacing`, `wrap-iife`, `wrap-regex`, `yield-star-spacing`

</details>
<details>
<summary><code>browser-security</code>: 54 rules of <code>eslint-plugin-browser-security</code> 3.4.0</summary>

`detect-mixed-content`, `no-allow-arbitrary-loads`, `no-angular-bypass-sanitization`, `no-clickjacking`, `no-client-side-auth-logic`, `no-cookie-auth-tokens`, `no-credentials-in-query-params`, `no-disabled-certificate-validation`, `no-document-cookie`, `no-dynamic-service-worker-url`, `no-eval`, `no-filereader-innerhtml`, `no-http-urls`, `no-incomplete-url-sanitization`, `no-ineffective-csp-directive`, `no-innerhtml`, `no-insecure-redirects`, `no-insecure-websocket`, `no-invalid-sri-integrity`, `no-javascript-url`, `no-jwt-in-storage`, `no-missing-cors-check`, `no-missing-csrf-protection`, `no-missing-security-headers`, `no-password-in-url`, `no-permissive-cors`, `no-postmessage-innerhtml`, `no-postmessage-wildcard-origin`, `no-sensitive-cookie-js`, `no-sensitive-data-in-analytics`, `no-sensitive-data-in-cache`, `no-sensitive-indexeddb`, `no-sensitive-localstorage`, `no-sensitive-sessionstorage`, `no-tracking-without-consent`, `no-unencrypted-transmission`, `no-unescaped-url-parameter`, `no-unsafe-dompurify-config`, `no-unsafe-eval-csp`, `no-unsafe-inline-csp`, `no-unvalidated-deeplinks`, `no-websocket-eval`, `no-websocket-innerhtml`, `no-worker-message-innerhtml`, `require-blob-url-revocation`, `require-cookie-secure-attrs`, `require-csp-headers`, `require-css-escape`, `require-https-only`, `require-mime-type-validation`, `require-postmessage-origin-check`, `require-subresource-integrity`, `require-url-validation`, `require-websocket-wss`

</details>
<details>
<summary><code>expo</code>: 4 rules of <code>eslint-plugin-expo</code> 1.2.1</summary>

`no-dynamic-env-var`, `no-env-var-destructuring`, `prefer-box-shadow`, `use-dom-exports`

</details>
<details>
<summary><code>import</code>: 13 rules of <code>eslint-plugin-import</code> 2.32.0</summary>

`dynamic-import-chunkname`, `enforce-node-protocol-usage`, `imports-first`, `no-deprecated`, `no-extraneous-dependencies`, `no-import-module-exports`, `no-internal-modules`, `no-relative-packages`, `no-restricted-paths`, `no-unresolved`, `no-unused-modules`, `no-useless-path-segments`, `order`

</details>
<details>
<summary><code>import-x</code>: 19 rules of <code>eslint-plugin-import-x</code> 4.20.5</summary>

`avoid-barrel-files`, `avoid-importing-barrel-files`, `avoid-namespace-import`, `avoid-re-export-all`, `dynamic-import-chunkname`, `imports-first`, `no-deprecated`, `no-extraneous-dependencies`, `no-import-module-exports`, `no-internal-modules`, `no-relative-packages`, `no-rename-default`, `no-restricted-paths`, `no-self-package-import`, `no-unresolved`, `no-unused-modules`, `no-useless-path-segments`, `order`, `prefer-namespace-import`

</details>
<details>
<summary><code>jsx-a11y</code>: 3 rules of <code>eslint-plugin-jsx-a11y</code> 6.10.2</summary>

`accessible-emoji`, `label-has-for`, `no-onchange`

</details>
<details>
<summary><code>prettier</code>: 1 rule of <code>eslint-plugin-prettier</code> 5.5.7</summary>

`prettier`

</details>
<details>
<summary><code>react</code>: 46 rules of <code>eslint-plugin-react</code> 7.37.5</summary>

`boolean-prop-naming`, `default-props-match-prop-types`, `destructuring-assignment`, `forbid-foreign-prop-types`, `forbid-prop-types`, `jsx-child-element-spacing`, `jsx-closing-bracket-location`, `jsx-closing-tag-location`, `jsx-curly-newline`, `jsx-curly-spacing`, `jsx-equals-spacing`, `jsx-first-prop-new-line`, `jsx-indent`, `jsx-indent-props`, `jsx-max-props-per-line`, `jsx-newline`, `jsx-no-bind`, `jsx-no-leaked-render`, `jsx-one-expression-per-line`, `jsx-props-no-multi-spaces`, `jsx-sort-default-props`, `jsx-sort-props`, `jsx-space-before-closing`, `jsx-tag-spacing`, `jsx-uses-react`, `jsx-uses-vars`, `jsx-wrap-multilines`, `no-access-state-in-setstate`, `no-adjacent-inline-elements`, `no-arrow-function-lifecycle`, `no-deprecated`, `no-invalid-html-attribute`, `no-typos`, `no-unused-class-component-methods`, `no-unused-prop-types`, `no-unused-state`, `prefer-exact-props`, `prefer-read-only-props`, `prefer-stateless-function`, `prop-types`, `require-default-props`, `require-optimization`, `sort-comp`, `sort-default-props`, `sort-prop-types`, `static-property-placement`

</details>
<details>
<summary><code>react</code>: 5 rules of <code>eslint-plugin-react-hooks</code> 7.1.1</summary>

`component-hook-factories`, `config`, `fbt`, `gating`, `memoized-effect-dependencies`

</details>
<details>
<summary><code>react-you-might-not-need-an-effect</code>: 9 rules of <code>eslint-plugin-react-you-might-not-need-an-effect</code> 1.4.1</summary>

`no-adjust-state-on-prop-change`, `no-chain-state-updates`, `no-derived-state`, `no-event-handler`, `no-external-store-subscription`, `no-initialize-state`, `no-pass-data-to-parent`, `no-pass-live-state-to-parent`, `no-reset-all-state-on-prop-change`

</details>
<details>
<summary><code>sort-keys-custom-order</code>: 4 rules of <code>eslint-plugin-sort-keys-custom-order</code> 4.3.0</summary>

`export-object-keys`, `import-object-keys`, `object-keys`, `type-keys`

</details>
<details>
<summary><code>sort-keys-fix</code>: 1 rule of <code>eslint-plugin-sort-keys-fix</code> 1.1.2</summary>

`sort-keys-fix`

</details>
<details>
<summary><code>storybook</code>: 16 rules of <code>eslint-plugin-storybook</code> 11.1.2</summary>

`await-interactions`, `context-in-play-function`, `csf-component`, `default-exports`, `hierarchy-separator`, `meta-satisfies-type`, `no-redundant-story-name`, `no-renderer-packages`, `no-stories-of`, `no-title-property-in-meta`, `no-uninstalled-addons`, `prefer-pascal-case`, `static-csf-properties`, `story-exports`, `use-storybook-expect`, `use-storybook-testing-library`

</details>

`oxlint` has 533 more rules of these plugins. For them, this package also has a version that reports what ESLint reports, see [Get the same reports as ESLint](https://github.com/laststance/oxc/blob/laststance/oxlint/npm/laststance-oxlint/README.md#get-the-same-reports-as-eslint).

<!-- rules:end -->

## Get the same reports as ESLint

Oxlint words some messages and marks some code differently from ESLint. This option uses the message, position and fix of the ESLint original:

```json
{
  "options": { "eslintParity": true }
}
```

Without it, every rule that `oxlint` has behaves as in `oxlint`.

A name without a plugin is then always a core rule, as in ESLint. Without the option, `oxlint` takes `consistent-return` for the rule of `typescript`, and does the same with ten other names.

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
