#![expect(clippy::print_stdout)]
//! Changes recorded cases at random and compares each result with the published original.
//!
//! `property.mjs` starts it as `eslint_parity_property <seeds file> <cases> <rng seed>`. Proptest
//! shrinks every difference to a short program, which then becomes a fixed case.

use std::{
    collections::BTreeSet,
    env, fs,
    io::{BufRead, BufReader, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use proptest::{
    collection::vec,
    prelude::any,
    sample::Index,
    strategy::Strategy,
    test_runner::{Config, RngSeed, TestCaseError, TestError, TestRunner},
};
use serde::Deserialize;
use serde_json::{Value, json};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    CallExpression, Expression, IdentifierReference, Program, Statement, StaticMemberExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_linter::eslint_parity::case::{Case, Outcome, lint};
use oxc_parser::{ParseOptions, Parser, config::TokensParserConfig};
use oxc_span::{GetSpan, SourceType, Span};

#[derive(Deserialize)]
struct Seeds {
    /// npm name of the original plugin.
    package: String,
    seeds: Vec<Seed>,
}

#[derive(Deserialize)]
struct Seed {
    /// The case as `lint-original.mjs` reads it.
    original: Value,
    /// The same case as the Rust runner reads it.
    runner: Case,
    /// Where a program goes that the original reads without its TypeScript parser.
    plain: PathBuf,
}

/// One random change. `place` and `choice` pick from what the current code offers.
#[derive(Debug, Clone)]
struct Change {
    kind: u8,
    place: Index,
    choice: Index,
}

fn change() -> impl Strategy<Value = Change> {
    (0..12_u8, any::<Index>(), any::<Index>()).prop_map(|(kind, place, choice)| Change {
        kind,
        place,
        choice,
    })
}

/// Places in a program where a change keeps it a valid program most of the time.
#[derive(Default)]
struct Places {
    /// Between two tokens.
    gaps: Vec<Span>,
    expressions: Vec<Span>,
    /// `.name` in `object.name`.
    members: Vec<(Span, String)>,
    /// The `(` of a call.
    calls: Vec<u32>,
    statements: Vec<Span>,
    names: BTreeSet<String>,
}

impl<'a> Visit<'a> for Places {
    fn visit_expression(&mut self, expression: &Expression<'a>) {
        self.expressions.push(expression.span());
        walk::walk_expression(self, expression);
    }

    fn visit_statement(&mut self, statement: &Statement<'a>) {
        self.statements.push(statement.span());
        walk::walk_statement(self, statement);
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        if !member.optional {
            let dot_and_name = Span::new(member.object.span().end, member.span.end);
            self.members.push((dot_and_name, member.property.name.to_string()));
        }
        walk::walk_static_member_expression(self, member);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if !call.optional && call.type_arguments.is_none() {
            self.calls.push(call.callee.span().end);
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_identifier_reference(&mut self, name: &IdentifierReference<'a>) {
        self.names.insert(name.name.to_string());
    }
}

fn find_places(code: &str, source_type: SourceType) -> Option<Places> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, code, source_type)
        .with_options(ParseOptions {
            allow_return_outside_function: true,
            ..ParseOptions::default()
        })
        .with_config(TokensParserConfig)
        .parse();
    if !parsed.diagnostics.is_empty() {
        return None;
    }
    let mut places = Places::default();
    let program: &Program<'_> = &parsed.program;
    places.visit_program(program);
    let mut end = 0;
    for token in &parsed.tokens {
        places.gaps.push(Span::new(end, token.start()));
        end = token.end();
    }
    Some(places)
}

const FILLERS: [&str; 7] = [" ", "\n", "  ", "\t", "/* c */", " // c\n", "\n\n"];

fn replace(code: &str, span: Span, text: &str) -> String {
    format!("{}{text}{}", &code[..span.start as usize], &code[span.end as usize..])
}

/// Applies one change, or returns `None` if the code offers no place for it.
fn apply(code: &str, places: &Places, change: &Change, others: &[Seed]) -> Option<String> {
    fn pick<'t, T>(from: &'t [T], index: &Index) -> Option<&'t T> {
        (!from.is_empty()).then(|| index.get(from))
    }
    let Change { kind, place, choice } = change;
    Some(match kind {
        // Spacing and comments
        0 | 1 => {
            let gap = *pick(&places.gaps, place)?;
            replace(code, Span::empty(gap.start), choice.get(&FILLERS))
        }
        2 => {
            let gap = *pick(&places.gaps, place)?;
            if gap.is_empty() || !code[gap.start as usize..gap.end as usize].trim().is_empty() {
                return None;
            }
            replace(code, gap, "")
        }
        // Parentheses, type assertions
        3 => {
            let span = *pick(&places.expressions, place)?;
            replace(code, span, &format!("({})", span.source_text(code)))
        }
        4 => {
            let span = *pick(&places.expressions, place)?;
            let text = span.source_text(code);
            let wrapped = match choice.index(3) {
                0 => format!("({text} as any)"),
                1 => format!("({text})!"),
                _ => format!("({text} satisfies unknown)"),
            };
            replace(code, span, &wrapped)
        }
        // Computed property, optional chaining
        5 => {
            let (span, name) = pick(&places.members, place)?;
            replace(code, *span, &format!("[\"{name}\"]"))
        }
        6 => {
            let (span, name) = pick(&places.members, place)?;
            replace(code, *span, &format!("?.{name}"))
        }
        7 => replace(code, Span::empty(*pick(&places.calls, place)?), "?."),
        // Shadowing
        8 => {
            let names: Vec<_> = places.names.iter().collect();
            let name = pick(&names, place)?;
            match choice.index(3) {
                0 => format!("function wrapper({name}) {{\n{code}\n}}"),
                1 => format!("{{ let {name}; }}\n{code}"),
                _ => format!("{code}\nvar {name};"),
            }
        }
        // Nesting
        9 => match choice.index(3) {
            0 => format!("{{ {code}\n}}"),
            1 => format!("(() => {{ {code}\n}})()"),
            _ => format!("async function* wrapper() {{ {code}\n}}"),
        },
        // Removing and joining programs
        10 => replace(code, *pick(&places.statements, place)?, ""),
        _ => format!("{code}\n{}", pick(others, place)?.runner.code),
    })
}

/// Builds the program that a list of changes describes. A change that breaks it is left out.
fn build(seeds: &[Seed], seed: &Index, options: &Index, changes: &[Change]) -> (Case, Value) {
    let seed = seed.get(seeds);
    let mut source_type = SourceType::from_path(&seed.runner.path).unwrap_or_default();
    if seed.runner.typescript {
        source_type = source_type.with_typescript(true);
    }
    // `eslintParity` reads such a file as a module. A guess here would offer `await` as a name to shadow.
    if !seed.runner.script && source_type.is_unambiguous() {
        source_type = source_type.with_module(true);
    }
    // The linter reads JSX in every JavaScript file, whatever the extension
    if seed.runner.typescript || source_type.is_javascript() {
        source_type = source_type.with_jsx(true);
    }
    let mut code = seed.runner.code.clone();
    let mut places = find_places(&code, source_type);
    for change in changes {
        let Some(current) = &places else { break };
        let Some(changed) = apply(&code, current, change, seeds) else { continue };
        if let Some(next) = find_places(&changed, source_type) {
            code = changed;
            places = Some(next);
        }
    }
    // Keep the seed's own options half of the time, they are the ones that fit its code
    let options =
        if options.index(2) == 0 { seed } else { options.get(seeds) }.runner.options.clone();
    let mut original = seed.original.clone();
    original["code"] = json!(code);
    original["options"] = json!(options);
    let path = seed.plain.clone();
    let runner = Case { code, options, path, eslint_parity: true, ..seed.runner.clone() };
    (runner, original)
}

/// The original may only read a program with its TypeScript parser. Oxc then has to as well.
fn match_parser(mut case: Case, original: &Value, answer: &Value) -> Case {
    let language = &original["language"];
    if answer["typescript"] == true {
        // Rules read a file name that the test gave, so only an invented one may change. A script
        // keeps its name too, because `.tsx` files are modules for ESLint.
        let is_script = matches!(language["sourceType"].as_str(), Some("script" | "commonjs"));
        if original["filename"].is_string() || is_script {
            case.typescript = true;
        } else {
            case.path = "react.tsx".into();
        }
    } else if !language["parser"].as_str().is_some_and(|parser| parser.contains("typescript")) {
        // The seed held TypeScript, but this program does not
        case.typescript = false;
    }
    case
}

/// A running `oracle-server.mjs`.
struct Oracle {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Oracle {
    fn start(script: &Path) -> Self {
        let mut process = Command::new("node")
            .arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("node must be installed");
        let input = process.stdin.take().unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        Self { process, input, output }
    }

    fn ask(&mut self, package: &str, case: &Value) -> Value {
        writeln!(self.input, "{}", json!({ "package": package, "case": case })).unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or(json!({ "crash": "no answer" }))
    }
}

impl Drop for Oracle {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Compares two report lists the way `compare.mjs` does.
fn is_same(expected: &Value, actual: &Value) -> bool {
    let (Some(expected), Some(actual)) = (expected.as_array(), actual.as_array()) else {
        return false;
    };
    expected.len() == actual.len()
        && expected.iter().zip(actual).all(|(want, got)| {
            ["message", "line", "column", "endLine", "endColumn", "fixed", "suggestions"]
                .iter()
                .all(|key| {
                    let has_no_end = key.starts_with("end") && want.get(key).is_none();
                    has_no_end || want.get(key) == got.get(key)
                })
        })
}

fn main() {
    // Proptest catches panics of the linter, so they need no output of their own
    std::panic::set_hook(Box::new(|_| {}));
    let args: Vec<String> = env::args().collect();
    let Seeds { package, seeds } =
        serde_json::from_str(&fs::read_to_string(&args[1]).unwrap()).unwrap();
    let cases: u32 = args[2].parse().unwrap();
    let rng_seed: u64 = args[3].parse().unwrap();
    // Each thread keeps a Node process busy too. Several workers share a machine while they port.
    let threads =
        env::var("ESLINT_PARITY_THREADS").ok().and_then(|count| count.parse().ok()).unwrap_or(3);
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("oracle-server.mjs");
    let (compared, reported) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let differences = Mutex::new(Vec::new());

    thread::scope(|scope| {
        for thread in 0..threads {
            let (seeds, package, script) = (&seeds, &package, &script);
            let (compared, reported, differences) = (&compared, &reported, &differences);
            scope.spawn(move || {
                let mut oracle = Mutex::new(Oracle::start(script));
                let mut runner = TestRunner::new(Config {
                    cases: cases.div_ceil(u32::try_from(threads).unwrap()),
                    failure_persistence: None,
                    max_shrink_iters: 3000,
                    // Seeds that follow each other must not share a thread's stream
                    rng_seed: RngSeed::Fixed(rng_seed * 1000 + thread as u64),
                    ..Config::default()
                });
                let input = (any::<Index>(), any::<Index>(), vec(change(), 0..6));
                let result = runner.run(&input, |(seed, options, changes)| {
                    let (case, original) = build(seeds, &seed, &options, &changes);
                    let answer = oracle.lock().unwrap().ask(package, &original);
                    // The original cannot parse or run this program, so there is no truth
                    let Some(expected) = answer.get("reports") else { return Ok(()) };
                    let case = match_parser(case, &original, &answer);
                    let actual = match catch_unwind(AssertUnwindSafe(|| lint(&case))) {
                        Ok(Outcome::Fatal { .. }) => return Ok(()),
                        Ok(outcome) => serde_json::to_value(outcome).unwrap(),
                        Err(_) => json!({ "panic": true }),
                    };
                    compared.fetch_add(1, Ordering::Relaxed);
                    if expected.as_array().is_some_and(|reports| !reports.is_empty()) {
                        reported.fetch_add(1, Ordering::Relaxed);
                    }
                    if is_same(expected, actual.get("reports").unwrap_or(&Value::Null)) {
                        Ok(())
                    } else {
                        Err(TestCaseError::fail("differs"))
                    }
                });
                if let Err(TestError::Fail(_, (seed, options, changes))) = result {
                    let (case, original) = build(seeds, &seed, &options, &changes);
                    let answer = oracle.get_mut().unwrap().ask(package, &original);
                    let case = match_parser(case, &original, &answer);
                    let actual = catch_unwind(AssertUnwindSafe(|| lint(&case)))
                        .map_or(json!({ "panic": true }), |outcome| serde_json::to_value(outcome).unwrap());
                    differences.lock().unwrap().push(json!({
                        "case": original, "want": answer["reports"], "got": actual.get("reports").unwrap_or(&actual),
                    }));
                }
            });
        }
    });
    println!(
        "{}",
        json!({
            "compared": compared.into_inner(),
            "reported": reported.into_inner(),
            "differences": differences.into_inner().unwrap(),
        })
    );
}
