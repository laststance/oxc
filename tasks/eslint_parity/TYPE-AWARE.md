# Rules that read TypeScript types

**Decision (2026-12-31): the `tsrs` type checker runs inside the oxlint process.** A typed parity rule is a normal rule on the Oxc AST. It is declared with `types` and calls `ctx.types()`.

`crates/oxc_type_aware` links the published `tsrs` crates 7.1.0, builds the TypeScript programs once per run, and finds the TypeScript node for an Oxc node the way typescript-eslint does. `crates/oxc_linter/src/type_aware.rs` runs the rules next to the regular pass.

Without a rule declared with `types` in the config, none of this runs. The config then uses the user's own `tsrs` or `oxlint-tsgolint`, as upstream does. With `eslintParity`, a typed rule that we have not ported still goes there.

## The other design: a second binary

It would speak the `tsgolint` protocol, link the same crates, and hold our versions of the rules. We built a small version of both, with `await-thenable`: 141 of 141 cases are equal in both.

| | Inside the process | Second binary |
| --- | --- | --- |
| Exact results | Rules follow the original almost line by line, because the Oxc AST is close to ESTree. Tokens, fixes and `ctx` are the ones other parity rules use. 13 rules match all of their recorded cases. | Rules walk the TypeScript AST, so each one has to work out ESTree ranges again. `tsrs-lint` 7.1.0 does this, and 13 of its 62 rules match on all cases. |
| TypeScript analyses per run | One for all parity rules. A second one if the config also has a typed rule without a port, or `typeCheck`. | The same |
| `design-world`, 2645 files | 0.40 s, CPU 3.2 s, 862 MB | 0.33 s, CPU 2.8 s, 680 MB |
| `gitbox`, 1037 files | 0.50 s, CPU 2.9 s, 847 MB | 0.48 s, CPU 2.8 s, 755 MB |
| `corelive`, 786 files | 0.24 s, CPU 2.0 s, 654 MB | 0.24 s, CPU 1.7 s, 550 MB |
| Size per platform | +11.1 MB (14.1 → 25.2 MB), gzip +3.8 MB | +15.4 MB, gzip +5.7 MB, and a second file to install |
| Build for contributors | 45 s of CPU once in a debug build, then as before | The same crates, and a second release build |
| Weekly upstream merge | About 150 changed lines in 10 upstream files | Fewer in oxlint. But `tsrs-lint` has no place to add a rule, so we would keep a copy of it and merge that too. |

Each time is the median of 7 runs with 12 typed rules, on an Apple silicon Mac with 16 threads that other work kept busy. Memory is the peak of the process. For the second binary it is the sum of both processes, and `tsrs-lint` 7.1.0 stands in for it.

The process costs up to 27 % more memory and 18 % more CPU. Each file is parsed by Oxc a second time, and TypeScript syntax trees stay in memory until the end. Exact results matter more here, and both costs can be cut later.

## Output without `eslintParity`

We compared the new build with an older one without the checker, on the three projects above, with 5 sets of flags and 3 output formats. All 45 pairs were equal once the reports were sorted, because threads print them in any order. `--fix` on a copy of `gitbox` also gave equal files. The older build was not made from the parent commit.

## Known costs and open points

- **Platforms.** `tsrs` ships for 8 platforms, oxlint for 19. The crate compiles for all 19, checked with `cargo check`. It has only run on macOS arm64. s390x is big-endian, so test it before a release.
- **Pointers.** `tsrs` packs pointers into 32 bits and reserves 32 GiB of addresses for it. `plain-ptrs` turns this off everywhere but on macOS, Windows and Linux x64 or arm64.
- **Panics.** The release build aborts on a panic, so a bug in the checker ends the whole run. In a second binary, only the typed rules would be lost.
- **TypeScript version.** `tsrs` 7.1.0 follows TypeScript 7.1.2. The originals ran with 6.0.3, so a type can print in another way.
- **Updates.** The `tsrs` crates promise no stable API, so `Cargo.toml` pins the exact version. `engine.rs` is a changed copy of a file from `tsrs_lint`. Compare it by hand when the version changes.
- **Licenses.** `TSRS-LICENSE` holds the Apache-2.0 text and the notices of `tsrs`. `npm/laststance-oxlint/collect-licenses.mjs` writes it, and every npm package ships it.
