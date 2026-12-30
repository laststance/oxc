# Site of @laststance/oxlint

The rule search and the install guide at https://laststance.github.io/oxc/. It is a static export of Next.js. `.github/workflows/laststance_site.yml` deploys it.

This folder is not part of the upstream pnpm workspace, so run `pnpm` in here.

## Update the rules

`generated/rules.json` holds every rule. Write it again after rules change, from the repository root:

```sh
cargo build -p website_linter -p eslint_parity
node tasks/eslint_parity/compare.mjs
node tasks/eslint_parity/rule-data.mjs
```

The last command stops if a ported rule is neither equal to its original nor listed in `not-supported.jsonl`.

## Work on the site

```sh
pnpm install
pnpm dev                       # http://localhost:3000/oxc/
pnpm run build && pnpm test    # browser tests run on the static export
pnpm preview                   # serves the export below /oxc/, like GitHub Pages
node scripts/check-rules.mjs   # every rule in Rust has a page
```

`node scripts/check-configs.mjs <project> <oxlint>` runs every config on the site through the linter. The project needs `oxlint-tsgolint`.
