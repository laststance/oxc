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

List the plugin in `plugins`, then turn on its rules. [Rules that this package adds](#rules-that-this-package-adds) has the name of each plugin.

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

Added rules stay off until your config names them. `categories` and `-D all` do not turn them on.

If you load one of these plugins through `jsPlugins`, the JavaScript version still runs. The Rust version takes over once `plugins` lists the name. Once Oxlint ships the plugin too, `jsPlugins` needs another name for it. The release notes say when that happens.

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

### Known differences

<!-- differences:start, written by npm/laststance-oxlint/write-rule-list.mjs -->

48 rules of 983 can differ from ESLint for the code below. To stay close to upstream, this package never changes the core of Oxlint, such as its parser, its formatter and its React Compiler. Where a rule cannot make up for that, the difference stays.

<details>
<summary><code>typescript</code>: 14 rules of <code>@typescript-eslint/eslint-plugin</code></summary>

- `no-duplicate-type-constituents`
  - Nothing uses `T`, so TypeScript 6 gives `A<number>` and `A<string>` one type. TypeScript 7, which tsrs follows, keeps the arguments of an alias and gives two types. Example: `type A<T> = 1 | 2; type D = A<number> | A<string>;`
- `no-redeclare`
  - The case sets `parserOptions.lib` to `["dom"]`, which declares the DOM types as built-in globals. Oxlint has no such option. Example: `type NodeListOf = 1;`
- `no-redundant-type-constituents`
  - The message holds a type that is too long. TypeScript 6 ends it with `| { ...; }; }`, and TypeScript 7, which tsrs follows, with `| ...; }`.
  - The message names the parts of `Planet`. TypeScript 6 names them in the order in which it met them, `"Venus" | "Mars"`, and version 7 in a fixed order. With `stableTypeOrdering` in the `tsconfig.json`, version 6 has the order of version 7, and the reports are equal.
- `no-unnecessary-condition`
  - After `if (arr[0])`, TypeScript 7.1.2 also narrows `(arr satisfies unknown)[0]` to `string` with `noUncheckedIndexedAccess`. TypeScript 6.0.3 does not and keeps `string | undefined`, so the original reports nothing there.
- `no-unsafe-never`
  - After `input === 1`, a function that returns `input` has the return type `number` in TypeScript 6 and `1` in TypeScript 7, which tsrs follows.
- `no-unsafe-type-assertion`
  - TypeScript 6.0.3 runs out of stack when it compares `A<T>` with `B<T>`, and the original catches the `RangeError` and reports nothing. TypeScript 7.1.2 finds the answer: `void` in `A<T>` does not fit into `B<T>`, so we report the assertion.
- `prefer-readonly-parameter-types`
  - A function in a `.js` file with `this.method = ...` is a class for TypeScript 6. TypeScript 7, which tsrs follows, dropped that, so `@param {Factory}` has no type there.
  - A function in a `.js` file with `Factory.prototype.method = ...` is a class for TypeScript 6. TypeScript 7, which tsrs follows, dropped that, so `@param {Factory}` has no type there.
- `require-await`
  - The function yields itself, so its type depends on itself. TypeScript 6 and 7 notice the circle at another place and give `any` to another expression.
- `require-types-exports`
  - In a `.jsx` file read by the TypeScript parser, TypeScript takes no type arguments on an expression and reads two comparisons. The case runner reads that file as TypeScript, where Oxc reads type arguments.
- `restrict-comparison-operands`
  - The name `[b.toPrimitive]` needs the type of `b`, which is the interface itself. `b[Symbol.toPrimitive]` still has its type in TypeScript 6 then. In TypeScript 7, which tsrs follows, it is `any`.
- `restrict-template-expressions`
  - TypeScript 6 reads `const x = ([])` as an array whose type grows, `any[]`. TypeScript 7, which tsrs follows, only does that without the parentheses and gives `never[]`.
  - The class extends a value made from its own instance, so its type depends on itself. TypeScript 6 and 7 notice the circle at another place and give `any` to another expression.
  - TypeScript 6 reads `const x = ([ ])` as an array whose type grows, `any[]`. TypeScript 7, which tsrs follows, only does that without the parentheses and gives `never[]`.
  - The library of TypeScript 7 declares `JSON.parse` with other types than version 6, and the message has them.
- `strict-boolean-expressions`
  - For `enum E { This = 1 }`, `E & 1` is `never` in TypeScript 6 and `E` in TypeScript 7, which tsrs follows.
- `switch-exhaustiveness-check`
  - For `enum E { A = 1 }`, `E & 1` is `never` in TypeScript 6 and `E.A` in TypeScript 7, which tsrs follows.
- `typedef`
  - Oxc's parser refuses a `this` parameter of an arrow function and has no place for it in its tree, so no rule sees it or its type. typescript-eslint leaves that error to `tsc`, and the original reads a parameter with the name `this`. Example: `const f = (this, a: number) => a;`

</details>
<details>
<summary><code>eslint</code>: 10 rules of <code>eslint</code></summary>

- `block-scoped-var`
  - With `ecmaVersion` 5, `let` is the name of a variable for ESLint. Oxc's parser always reads the newest JavaScript, where this `let` starts a declaration.
- `consistent-this`
  - With `ecmaVersion` 5, `let` is the name of a variable for ESLint. Oxc's parser always reads the newest JavaScript, where this `let` starts a declaration.
- `default-param-last`
  - Oxc refuses the program with "A rest parameter must be last in a parameter list" and no rule runs. The TypeScript parser accepts it, and the original reports it. Example: `function f(...a, b) {}`
- `global-require`
  - With `ecmaVersion` 5, `let` is the name of a variable for ESLint. Oxc's parser always reads the newest JavaScript, where this `let` starts a declaration.
- `max-params`
  - Oxc refuses the program with "A rest parameter must be last in a parameter list" and no rule runs. The TypeScript parser accepts it, and the original reports it. Example: `function f(...a, b, c, d) {}`
- `no-alert`
  - With `ecmaVersion` 5, `let` is the name of a variable for ESLint. Oxc's parser always reads the newest JavaScript, where this `let` starts a declaration.
- `no-irregular-whitespace`
  - ESLint drops two byte order marks from the text that rules read, and its parser drops one. So places in the text and places of nodes differ by one there. Oxc has one text, which keeps the second mark. Example: `var a = 1;`
- `no-misleading-character-class`
  - The original reads a pattern without the u flag in UTF-16 units, so a joined sequence starts and ends between the two halves of an emoji. An Oxc span counts UTF-8 bytes and cannot point there. Example: `var r = /[👨‍👩‍👦]/`
- `no-undef`
  - With `ecmaVersion` 5, `let` is the name of a variable for ESLint. Oxc's parser always reads the newest JavaScript, where this `let` starts a declaration.
  - Oxc's parser refuses a `this` parameter of an arrow function and has no place for it in its tree, so no rule sees it or its type. typescript-eslint leaves that error to `tsc`, and the original reads a parameter with the name `this`. Example: `const f = (this: T) => 1;`
- `no-unused-vars`
  - With `ecmaVersion` 5, `let` is the name of a variable for ESLint. Oxc's parser always reads the newest JavaScript, where this `let` starts a declaration. Example: `let [a = 1] = arr;`
  - Oxc's parser refuses a `this` parameter of an arrow function and has no place for it in its tree, so no rule sees it or its type. typescript-eslint leaves that error to `tsc`, and the original reads a parameter with the name `this`. Example: `var f = (this) => 1; f();`

</details>
<details>
<summary><code>import</code>: 2 rules of <code>eslint-plugin-import</code></summary>

- `default`
  - The test parses with ecmaVersion 9, which has no class fields. Oxlint has no such option and always reads the newest JavaScript. Example: `import Foo from './jsx/FooES7.js';`
- `dynamic-import-chunkname`
  - The original runs the comment as JavaScript to see whether it throws. Without a JavaScript engine, the result of a call and the type of a value are not known. Example: `import(/* webpackChunkName: "a", webpackMode: new Date */ 'x')`

</details>
<details>
<summary><code>import-x</code>: 2 rules of <code>eslint-plugin-import-x</code></summary>

- `dynamic-import-chunkname`
  - The original runs the comment as JavaScript to see whether it throws. Without a JavaScript engine, the result of a call and the type of a value are not known. Example: `import(/* webpackChunkName: "a", webpackMode: new Date */ 'x')`
- `namespace`
  - The settings name the parser eslint-mdx, which is not installed. The original prints the error of Node.js with the paths of the checkout.

</details>
<details>
<summary><code>prettier</code>: 1 rule of <code>eslint-plugin-prettier</code></summary>

- `prettier`
  - The rule formats with `oxc_formatter`, which keeps this comment in its place. Prettier moves it before the `a`. Measured with Prettier 3.10.3 on real repositories: of 12,474 files that Prettier leaves as they are, 4 (0.03 %) get a report. Of 11,927 other files, 299 (2.5 %) get another one, 286 of them in the repository of Oxc, whose test files hold unusual code.
  - `oxc_formatter` leaves an arrow function that exactly fills its line on it. Prettier breaks before it, because it counts the space behind the `=>`. See `arrow-exact-fill-signature` in `crates/oxc_formatter/DIVERGENCES.md`. Example: `f(a => b ? c : d);`
  - Prettier breaks the line behind a number if the comment above it is longer than the line. `oxc_formatter` goes on with the next number.
  - `oxc_formatter` formats a declaration behind a placeholder without a semicolon. Prettier leaves it as it is, because its CSS parser takes both for one at-rule. See `placeholder-swallow-run` in `crates/oxc_formatter_css/DIVERGENCES.md`.
  - `oxc_formatter` keeps a comment on its side of the brace. Prettier moves it into the block. Other comments in unusual places differ too, see `crates/oxc_formatter/DIVERGENCES.md`.
  - With TypeScript, ESLint's parser and Prettier accept an empty attribute. `oxc_formatter` panics on it, so the rule reports the error of Oxc's parser instead. Example: `const a = <b c={} />;`
  - Both report a syntax error, because the config asks for a parser without TypeScript. The text is the one of Oxc's parser and not of Babel. Example: `const a = b as c;`
  - `oxc_formatter` keeps the quotes of a number as a key. Prettier removes them if no other key of the object needs quotes, but only with `quoteProps: "consistent"` and a parser of Babel. Example: `const a = { "1": 1, c: 2 };`
  - Where nothing fits on a line, Prettier breaks before the `|` of a Vue filter. `oxc_formatter` breaks behind it.
  - In a script, `await` can be the name of a function. Prettier then writes `(await)(a)`, and `oxc_formatter` writes `await(a)`. Example: `` html`<script>await  (a)</script>`; ``
  - Only `tsc` reports the `...` in this place, and Prettier formats the file. Oxc's parser drops it from the tree, so the rule reports the error of the parser and changes nothing. The same goes for `[a?: string]: b` and `[a: string, b: string]: c` in an interface, `(this: a) => b`, `type A = new (this: B) => C`, and `declare`, `readonly` or `?` next to `accessor`. Example: `type A = [a: ...b[]];`
  - Not valid in JavaScript, but TypeScript's parser reads it as `(a ?? b) || c`, and so does Prettier. Oxc's parser reads `a ?? (b || c)`, so the rule reports the error of the parser and changes nothing. Example: `a ?? b || c;`
  - Only `tsc` reports the default. Prettier drops it from the code, and `oxc_formatter` keeps it. The same goes for `override constructor() {}`. Example: `function f(...a = 1) {}`
  - Prettier lines the expressions of `(a, b)` up with the `(`. `oxc_formatter` puts them on lines of their own in the parentheses.
  - Prettier moves a line comment between an `if` body and its `else` into the body, and breaks the line before the body. `oxc_formatter` leaves the body on its line.
  - Prettier keeps the object of `(a ?? b)[c]` behind the `(`. `oxc_formatter` puts a broken one on lines of its own, as it does for `(a ?? b).c`. Example: `(aaa ?? b)?.[c];`

</details>
<details>
<summary><code>react</code>: 3 rules of <code>eslint-plugin-react</code></summary>

- `jsx-sort-props`
  - The original compares names with `localeCompare`, which sorts `aa` behind `z` in Danish. The crate has no ICU collation tables and cargo runs offline, so the rule has the root order, which English locales use, and the `ch` of Czech and Slovak. Other locale tailorings and other scripts can differ the same way. Example: `<App aa b />;`
  - With a `locale` option, the original sorts by the rules of that language. Swedish puts `ä` behind `z`. The port has the order that ICU uses for languages without rules of their own, such as English. Example: `<App ä z a />`
- `require-default-props`
  - Setting __proto__ on the plain object that holds the prop types changes its prototype, and reading __proto__ gives that prototype back. The port has no prototype for its list of prop types: it leaves the key out, as every other rule needs, and so finds no required prop here.
- `sort-prop-types`
  - With ignoreCase, the fix sorts with localeCompare, and ICU puts Chinese characters outside of the basic plane between the others by radical and stroke. The table in utils/collation leaves these characters out, because they would make it several times as long, so they come last. Only the order in the fix differs, not what is reported. Example: `A.propTypes = { "龠": P.any, "𠀀": P.any, a: P.any }`

</details>
<details>
<summary><code>react</code>: 16 rules of <code>eslint-plugin-react-hooks</code></summary>

- `capitalized-calls`
  - The original reports no capitalized call in an `async` callback of `useMemo`. Oxlint's compiler does.
- `error-boundaries`
  - Nobody uses the element in the `try`. The original reports nothing for it then. Example: `function A() { let el; try { el = <div />; } catch { return null; } }`
- `gating`
  - In a JavaScript file, the original reads the code with Hermes, where the directives end at one with an escape sequence. `oxc_react_compiler` reads the ones behind it too. Example: `function A() { '\x41'; 'use memo if(true)'; return <p />; }`
- `globals`
  - The second `b` gets another name in the published compiler, because the loop has one too. Babel renames only the last `b` of `[b, b] = 1`, and the first one is then an unknown global. `oxc_react_compiler` finds variables by their symbol, so both stay the same one. Example: `function C() { for (const b in 1) { } let { p: { b } } = 1; [b, b] = 1; }`
  - Oxlint's compiler knows other types for `Date`, `map`, `forEach` and a few others, or follows a value in another way. Example: `function A() { Date(() => { foo = 1 }); return <p/> }`
- `hooks`
  - The original stops without a place for the error, so it reports nothing for the component. Example: `function A(p) { if (p.a) { useB(); } return <a>{...p.x}</a>; }`
  - A hook is used as a template tag. Example: `` function A({ tag: useTag }) { return useTag`a`; } ``
- `immutability`
  - Babel refuses a TypeScript file with an error that only strict mode has, and the original then reports nothing. Oxc reads the file. `tsc` refuses each of them too: `with`, a name such as `eval` or `interface`, two parameters with one name, and a function without a block in `if` or behind a label. Example: `import a from "a"; function C(p) { with (p) { x } foo.b = 1; return <a />; }`
  - A function sets a destructured prop. The original says that it cannot read that, and words the other error in another way. Example: `function C({ foo }) { return <a b={() => { foo = 1; }} />; }`
  - A function sets a variable or a prop. The original goes through such functions once, in the order of the code, and ends at the first report. Example: `function C(foo) { return <a b={() => { foo = 1; }} />; }`
- `incompatible-library`
  - Oxlint's compiler also knows `useWindowVirtualizer`. The original only knows `useVirtualizer`, so it reports the call behind it.
- `invariant`
  - An inner function sets an outer variable with a pattern. The original reports an internal error there, and we report nothing. Example: `function A(p) { let x = 1; const f = () => { [x] = p.a; }; return <p a={f} />; }`
  - Memo calls or `a.b++` in the head of a loop or inside of an expression give another internal error. Example: `function C(p) { while (useMemo(() => p, [p])) { } return useCallback(() => 1); }`
  - The internal error also prints the type of a variable. Example: `function A({ ["a"]: a }) { return a + 1; }`
  - A function has no body. Example: `function A(p) { function g(): void; useEffect(g, []); return 1; }`
- `memo-dependencies`
  - For `p.a?.b!()`, the original takes `p.a?.b` as the dependency. Oxlint's compiler only takes `p.a`, because the call reads `b` from it. Example: `function A(p) { const y = useCallback(() => p.a?.b!(), [p.a?.b]); return <p>{y}</p> }`
- `preserve-manual-memoization`
  - The component gets its ref from `useRef?.()`. The original does not take that for a ref.
  - A callback in `useMemo` calls `use`. The original then reports nothing about the memoized value.
- `purity`
  - An impure call in a function that only an event handler in the callback of `map` runs. The original thinks that it runs during render.
- `refs`
  - The value of a ref goes through a branch or an array, or `??` checks it. Example: `function A() { const r = useRef(null); r.current ?? (r.current = f()); return <p /> }`
  - A hook is called with `?.`. Example: `function A() { const r = useRef?.(null); if (!r.current) { r.current = 1; } return 1; }`
- `set-state-in-render`
  - `setState` in a `useMemo` that shares a variable with a function is marked at another place.
- `static-components`
  - The component reads its own name in a loop. The original then does not see that it is made during render. Example: `function useC() { function Tag() { do { } while (Tag); } return <Tag></Tag>; }`
- `syntax`
  - The original prints `q_0` for the second variable with the name `q`. Example: `function A({ a, q }) { { const [q] = a; q = 1; } return <p>{a}{q}</p>; }`
  - A function in `catch` sets the caught variable. Example: `function A(p) { try { f(); } catch (e) { g(() => { e = 1; }); } return <p />; }`
- `todo`
  - The original compares the source locations of the code that the compiler writes. `oxc_react_compiler` writes no code in lint mode, so it has none to compare.
  - `oxc_react_compiler` refuses a chain of more than 500 members, because later steps take quadratic time and memory for it. The published compiler has no such limit.
  - The message has an internal number of a variable, and the two compilers count in another way. Example: `function C(p) { a.b = y; const y = 1; }`
  - A function sets a destructured prop. The original says that it cannot read that, and words the other error in another way. Example: `function C({ foo }) { return <a b={() => { foo = 1; }} />; }`
  - A local variable has the name `fbt`, which the original keeps for a tag. Example: `function useX(fbt) { return () => fbt; }`
  - The original takes names in types, and `declare` or `var` inside of a component, for variables. Example: `function C(p) { let value = 1; value++; const g = (a: value) => a; return value; }`
  - A variable has the same name as a tag such as `<a>`. Example: `function A({ items }) { const a = items.map(() => <a/>); return <table>{a}</table>; }`

</details>

The [rule search](https://laststance.github.io/oxc/?parity=not-supported) has a program for each of these rules. The parser and the CLI also differ from ESLint for some code, whatever the rule is: [known differences of the parser and the CLI](https://github.com/laststance/oxc/blob/laststance/oxlint/tasks/eslint_parity/KNOWN-DIFFERENCES.md).

<!-- differences:end -->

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
