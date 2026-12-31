# Rules that read TypeScript types

**Decision (2026-12-31): the `tsrs` type checker runs inside the oxlint process.** A typed parity rule is a normal rule on the Oxc AST. It is declared with `types` and calls `ctx.types()`.

`crates/oxc_type_aware` links the published `tsrs` crates 7.1.0, builds the TypeScript programs once per run, and finds the TypeScript node for an Oxc node the way typescript-eslint does. `crates/oxc_linter/src/type_aware.rs` runs the rules next to the regular pass.

Without a rule declared with `types` in the config, none of this runs. The config then uses the user's own `tsrs` or `oxlint-tsgolint`, as upstream does. With `eslintParity`, a typed rule that we have not ported still goes there.

## Which project a file belongs to

The engine picks the `tsconfig.json` of a file the way the project service of TypeScript does, because typescript-eslint uses that:

- The closest `tsconfig.json` comes first, then the ones that it references, then the ones in the folders above.
- A project owns every file that its program contains, also one that `include` does not match and only another file imports.
- A `composite` project and a referenced one own nothing but what `include` and `files` match.
- An error in a `tsconfig.json`, such as an `extends` that nobody finds, does not stop the rules. They run with the options that TypeScript could read, and the CLI prints the error too.
- typescript-eslint refuses a file that no project contains. Oxlint lints it with default options.

`tsrs-lint` only looks at `include` and stops at an error. Its rules then see other types.

## The other design: a second binary

It would speak the `tsgolint` protocol, link the same crates, and hold our versions of the rules. We built a small version of both, with `await-thenable`: 141 of 141 cases are equal in both.

| | Inside the process | Second binary |
| --- | --- | --- |
| Exact results | Rules follow the original almost line by line, because the Oxc AST is close to ESTree. Tokens, fixes and `ctx` are the ones other parity rules use. All 77 ported rules match their recorded cases, apart from the few in `not-supported.jsonl`. | Rules walk the TypeScript AST, so each one has to work out ESTree ranges again. `tsrs-lint` 7.1.0 does this, and 13 of its 62 rules match on all cases. |
| TypeScript analyses per run | One for all parity rules. A second one if the config also has a typed rule without a port, or `typeCheck`. | The same |
| `design-world`, 2645 files | 0.40 s, CPU 3.2 s, 862 MB | 0.33 s, CPU 2.8 s, 680 MB |
| `gitbox`, 1037 files | 0.50 s, CPU 2.9 s, 847 MB | 0.48 s, CPU 2.8 s, 755 MB |
| `corelive`, 786 files | 0.24 s, CPU 2.0 s, 654 MB | 0.24 s, CPU 1.7 s, 550 MB |
| Size per platform | +11.1 MB (14.1 → 25.2 MB), gzip +3.8 MB | +15.4 MB, gzip +5.7 MB, and a second file to install |
| Build for contributors | 45 s of CPU once in a debug build, then as before | The same crates, and a second release build |
| Weekly upstream merge | About 150 changed lines in 10 upstream files | Fewer in oxlint. But `tsrs-lint` has no place to add a rule, so we would keep a copy of it and merge that too. |

Each time is the median of 7 runs with 12 typed rules, on an Apple silicon Mac with 16 threads that other work kept busy. Memory is the peak of the process. For the second binary it is the sum of both processes, and `tsrs-lint` 7.1.0 stands in for it.

The process costs up to 27 % more memory and 18 % more CPU. Each file is parsed by Oxc a second time, and TypeScript syntax trees stay in memory until the end. Exact results matter more here, and both costs can be cut later.

## Speed and memory against ESLint

`benchmark-eslint.mjs --rules types --path <checkout>` runs all ported typed rules in both linters, on the same files with their installed packages. Both find the same reports.

| Project | Files | Reports | ESLint | Oxlint | Times faster | Peak of ESLint | Peak of Oxlint |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `laststance.io` | 245 | 425 | 6.7 s | 0.19 s | 35 | 1.5 GB | 316 MB |
| `corelive` | 812 | 7,660 | 31.6 s | 0.39 s | 80 | 4.6 GB | 723 MB |
| `design-world` | 2,577 | 15,283 | 80.0 s | 0.73 s | 110 | 6.3 GB | 945 MB |

Each time is the median of 3 runs on an Apple M4 Max with 16 cores and a load between 38 and 67 from other work. ESLint uses one thread, Oxlint all, so the load costs Oxlint more. A second measurement of `laststance.io` gave 0.23 s against 10.6 s, 46 times. ESLint ran without `--concurrency`. The release build had debug information. It reported 12 more in `corelive`, from a bug in `prefer-readonly-parameter-types` that is fixed now. `no-single-use-hook-file` only ran in `corelive`, because the original throws in the other two.

What limits Oxlint, from a Time Profiler run on `design-world` (1.06 s, 5.5 s of CPU):

| Part | CPU | What it is |
| --- | --- | --- |
| Rules and the checker | 80 % | From 250 ms to the end. Of this, 71 % is the checker of `tsrs`, 12 % its scanner and syntax tree, 12 % the code of the rules, and 5 % Oxc. |
| Load the program | 13 % | Most of it from 100 to 250 ms. Reads and binds the files of the project and the declarations of its packages, on 1 to 8 cores. |
| Regular pass | 5 % | The first 100 ms |

- **The load of the program is a fixed cost.** With `await-thenable` as the only rule, the run still takes 1.4 s of CPU, against 5.4 s with all rules. That is why small projects gain less.
- **The checkers do not end together.** Each one gets a fixed group of about 24 files that import each other, and a thread takes whole groups. A thread that took single files from another one would be faster, but the reports would change from run to run: a checker keeps the types that it worked out, and types that need each other depend on the first question. More checkers with fewer files do not help much either, because each one works out the types of the packages again.
- **Some questions are expensive.** In `corelive`, the first question about the types of a package can cost a third of what one thread has to do in all. Nobody can split that.
- **`no-single-use-hook-file` reads the whole project first**, which takes 1.5 of 32 billion instructions in `corelive`. One checker does it while the others lint, and the rule runs at the end, on the files that it reports.
- **Calls to the system.** In `laststance.io`, the load takes 65 % of the CPU time, and a third of all CPU time is `open`, `stat` and `read`. We tried to ask the disk less often: 2,500 calls to `stat`, 7,800 to `lstat` and 3,900 to `read` fewer save 1 to 2 % of the CPU time. That was not worth its code.
- **What `tsrs` offers for speed** did not help here. Declaration files that are read lazily (`enable_lazy_dts`) saved nothing. Results that checkers share (`TSRS_SHARED_RESULTS`) saved 1.5 % of the instructions. We did not check whether the reports then depend on which checker is first.
- **Each file is parsed twice by Oxc**, once per pass. That is about 5 % of the CPU time. One parse for both would have to keep every syntax tree until the pass with types is there.
- **No other rule stands out.** The first rule that asks for a type pays for it. `no-base-to-string` shows up with 34 %, but a run without it saves 0.06 s of CPU, which is noise. Without `no-unsafe-enum-assignment` it saves 0.65 s, the most of the five rules that we left out one by one.

## Output without `eslintParity`

We compared the new build with an older one without the checker, on the three projects above, with 5 sets of flags and 3 output formats. All 45 pairs were equal once the reports were sorted, because threads print them in any order. `--fix` on a copy of `gitbox` also gave equal files. The older build was not made from the parent commit.

## Known costs and open points

- **Platforms.** `tsrs` ships for 8 platforms, oxlint for 19. The crate compiles for all 19, checked with `cargo check`. It has only run on macOS arm64. s390x is big-endian, so test it before a release.
- **Pointers.** `tsrs` packs pointers into 32 bits and reserves 32 GiB of addresses for it. `plain-ptrs` turns this off everywhere but on macOS, Windows and Linux x64 or arm64.
- **Panics.** The release build aborts on a panic, so a bug in the checker ends the whole run. In a second binary, only the typed rules would be lost.
- **TypeScript version.** `tsrs` 7.1.0 follows TypeScript 7.1.2. The originals ran with 6.0.3, so a type can print in another way.
- **Updates.** The `tsrs` crates promise no stable API, so `Cargo.toml` pins the exact version. `engine.rs` is a changed copy of a file from `tsrs_lint`. Compare it by hand when the version changes.
- **Licenses.** `TSRS-LICENSE` holds the Apache-2.0 text and the notices of `tsrs`. `npm/laststance-oxlint/collect-licenses.mjs` writes it, and every npm package ships it.
