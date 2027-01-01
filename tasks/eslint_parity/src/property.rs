#![expect(clippy::print_stdout)]
//! Changes recorded cases at random and compares each result with the published original.
//!
//! `property.mjs` starts it as `eslint_parity_property <seeds file> <cases> <rng seed>`. Proptest
//! shrinks every difference to a short program, which then becomes a fixed case.

use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{BufRead, BufReader, Write},
    iter::repeat_with,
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
    strategy::{Strategy, ValueTree},
    test_runner::{Config, RngSeed, TestCaseError, TestError, TestRunner},
};
use serde::Deserialize;
use serde_json::{Value, json};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    CallExpression, Expression, FormalParameter, IdentifierReference, Program, Statement,
    StaticMemberExpression, TSType, TSTypeName, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_linter::eslint_parity::{
    LINT_THREAD_STACK_SIZE,
    case::{Case, Outcome, RunsIn, halves_from_json, halves_to_json, lint, lint_typed, runs_in},
};
use oxc_parser::{ParseOptions, Source, config::TokensParserConfig};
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

/// Kinds that every program gets, and how many more only make sense where types matter.
const KINDS: u8 = 13;
const TYPED_KINDS: u8 = 4;

fn change(kinds: u8) -> impl Strategy<Value = Change> {
    (0..kinds, any::<Index>(), any::<Index>()).prop_map(|(kind, place, choice)| Change {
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
    types: Vec<Span>,
    /// Behind a parameter or variable that has no type.
    untyped: Vec<u32>,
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

    fn visit_ts_type(&mut self, ty: &TSType<'a>) {
        // `const` is no type of its own
        if !matches!(ty, TSType::TSTypeReference(it) if matches!(&it.type_name, TSTypeName::IdentifierReference(name) if name.name == "const"))
        {
            self.types.push(ty.span());
        }
        walk::walk_ts_type(self, ty);
    }

    fn visit_formal_parameter(&mut self, parameter: &FormalParameter<'a>) {
        if parameter.type_annotation.is_none() && !parameter.optional {
            self.untyped.push(parameter.pattern.span().end);
        }
        walk::walk_formal_parameter(self, parameter);
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if declarator.type_annotation.is_none() {
            self.untyped.push(declarator.id.span().end);
        }
        walk::walk_variable_declarator(self, declarator);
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
    let options = ParseOptions { allow_return_outside_function: true, ..ParseOptions::default() };
    let parsed = Source::from_str(code, source_type, &allocator)
        .parse_with_config(options, TokensParserConfig);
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

const FILLERS: [&str; 11] = [
    " ",
    "\n",
    "  ",
    "\t",
    "/* c */",
    " // c\n",
    "\n\n",
    "/* eslint-disable */",
    "/* eslint-enable */",
    "/* eslint-disable-line */",
    "/* eslint-disable-next-line */",
];

fn replace(code: &str, span: Span, text: &str) -> String {
    format!("{}{text}{}", &code[..span.start as usize], &code[span.end as usize..])
}

/// Applies one change, or returns `None` if the code offers no place for it.
fn apply(code: &str, places: &Places, change: &Change, others: &[Seed]) -> Option<String> {
    fn pick<T>(from: &[T], index: Index) -> Option<&T> {
        (!from.is_empty()).then(|| index.get(from))
    }
    let Change { kind, place, choice } = *change;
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
        11 => format!("{code}\n{}", pick(others, place)?.runner.code),
        // A type where there was none. JavaScript files refuse it
        12 => {
            let text = [": any", ": string", "?: unknown", "?"];
            replace(code, Span::empty(*pick(&places.untyped, place)?), choice.get(&text))
        }
        // Another type. The places where a type is written and used stay the same
        13 | 14 => {
            let span = *pick(&places.types, place)?;
            let text = span.source_text(code);
            let changed = match choice.index(10) {
                0 => "any".to_string(),
                1 => "unknown".to_string(),
                2 => "never".to_string(),
                3 => "void".to_string(),
                4 => format!("(({text}) | undefined)"),
                5 => format!("(({text}) | null)"),
                6 => format!("Promise<{text}>"),
                7 => format!("({text})[]"),
                8 => format!("(({text}) & {{ brand: 1 }})"),
                // The type of another place in the same program
                _ => format!("({})", choice.get(&places.types).source_text(code)),
            };
            replace(code, span, &changed)
        }
        // Another value
        15 => {
            let span = *pick(&places.expressions, place)?;
            let text = span.source_text(code);
            let changed = match choice.index(8) {
                0 => "undefined".to_string(),
                1 => "null".to_string(),
                2 => "0".to_string(),
                3 => "''".to_string(),
                4 => format!("[{text}]"),
                5 => format!("(({text}) || undefined)"),
                6 => format!("({text}, {text})"),
                _ => format!("Promise.resolve({text})"),
            };
            replace(code, span, &changed)
        }
        _ => {
            let span = *pick(&places.expressions, place)?;
            replace(code, span, choice.get(&places.expressions).source_text(code))
        }
    })
}

/// Builds the program that a list of changes describes. A change that breaks it is left out.
fn build(seeds: &[Seed], seed: Index, options: Index, changes: &[Change]) -> (Case, Value) {
    let seed = seed.get(seeds);
    let mut source_type = SourceType::from_path(&seed.runner.path).unwrap_or_default();
    // The pass with types reads a `.js` file as JavaScript, so a type in it stops the lint run there.
    // Such a program never gets one.
    let is_typed_javascript = seed.runner.typed.is_some() && source_type.is_javascript();
    if seed.runner.typescript && !is_typed_javascript {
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
    let runner = Case { code, options, path, ..seed.runner.clone() };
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
        self.send(&json!({ "package": package, "case": case, "isGenerated": true }))
    }

    /// Whether TypeScript 6 and 7 can give a typed program other types, so it says nothing about a
    /// rule.
    fn depends_on_typescript_version(&mut self, case: &Value) -> bool {
        self.send(&json!({ "case": case, "asksForVersion": true }))["dependsOnVersion"] == true
    }

    fn send(&mut self, request: &Value) -> Value {
        writeln!(self.input, "{}", halves_to_json(&request.to_string())).unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&halves_from_json(&line)).unwrap_or(json!({ "crash": "no answer" }))
    }
}

impl Drop for Oracle {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// The message with `...` in place of each type that is cut off.
///
/// TypeScript 6 and 7 cut a long type off at another place, so its text says nothing about the rule. `is_same` calls it.
fn without_cut_types(message: &Value) -> Option<String> {
    // In `(...a: b[]) => c`, a name or a type comes right behind the dots
    let is_name = |next: char| next.is_alphanumeric() || matches!(next, '_' | '$' | '[' | '(');
    let is_cut = |text: &str| text.split("...").skip(1).any(|rest| !rest.starts_with(is_name));
    let parts = message.as_str()?.split('`').enumerate().map(|(index, part)| {
        let is_type = index % 2 == 1;
        if is_type && is_cut(part) { "..." } else { part }
    });
    Some(parts.collect::<Vec<_>>().join("`"))
}

/// Compares two report lists the way `compare.mjs` does, except for the text of a type that is cut off.
fn is_same(expected: &Value, actual: &Value) -> bool {
    let (Some(expected), Some(actual)) = (expected.as_array(), actual.as_array()) else {
        return false;
    };
    expected.len() == actual.len()
        && expected.iter().zip(actual).all(|(want, got)| {
            ["message", "line", "column", "endLine", "endColumn", "fixed", "suggestions", "ranges"]
                .iter()
                .all(|key| {
                    let has_no_end = key.starts_with("end") && want.get(key).is_none();
                    has_no_end
                        || want.get(key) == got.get(key)
                        || *key == "message"
                            && without_cut_types(&want["message"])
                                == without_cut_types(&got["message"])
                })
        })
}

/// Everything that proptest picks for one program.
type Input = (Index, Index, Vec<Change>);

/// What both sides say about one program.
struct Answer {
    case: Case,
    original: Value,
    /// The reports, or `null` if the original stopped with an error of its own.
    expected: Value,
}

/// What the original reports, or `null` if it stopped with an error of its own.
///
/// Nobody knows the right reports then, but the port must not panic.
///
/// # Returns
/// `None` if the original cannot parse the program.
fn expected_reports(answer: &Value) -> Option<Value> {
    answer.get("reports").cloned().or_else(|| answer.get("crash").map(|_| Value::Null))
}

/// Asks the original about a program. `None` means that it cannot parse it.
fn ask_original(
    oracle: &mut Oracle,
    package: &str,
    seeds: &[Seed],
    (seed, options, changes): &Input,
) -> Option<Answer> {
    let (case, original) = build(seeds, *seed, *options, changes);
    let answer = oracle.ask(package, &original);
    let expected = expected_reports(&answer)?;
    let case = match_parser(case, &original, &answer);
    Some(Answer { case, original, expected })
}

/// `None` means that Oxc cannot parse the program.
fn differs(answer: &Answer, outcome: &Outcome) -> Option<bool> {
    match outcome {
        Outcome::Fatal { .. } => None,
        Outcome::Panic { .. } => Some(true),
        _ if answer.expected.is_null() => None,
        Outcome::Reports { reports } => Some(!is_same(&answer.expected, &json!(reports))),
        Outcome::Config { .. } => Some(true),
    }
}

/// Typed programs that one TypeScript run lints together.
const TYPED_BATCH: usize = 128;

/// The property test for rules that read types.
///
/// Each program is a TypeScript project of its own, and the types of the standard library are read
/// again for every run. So programs go in batches, and only a program that differs is run alone, to
/// make it shorter.
///
/// `main` calls it on each thread, in place of the loop that `TestRunner` has.
///
/// # Returns
/// The first difference.
fn run_typed(
    runner: &mut TestRunner,
    cases: usize,
    seeds: &[Seed],
    package: &str,
    oracle: &mut Oracle,
    (compared, reported): (&AtomicUsize, &AtomicUsize),
) -> Option<Value> {
    let input = (any::<Index>(), any::<Index>(), vec(change(KINDS + TYPED_KINDS), 0..6));
    let mut left = cases;
    while left > 0 {
        let count = left.min(TYPED_BATCH);
        left -= count;
        let trees: Vec<_> = repeat_with(|| input.new_tree(runner).unwrap()).take(count).collect();
        let (trees, answers): (Vec<_>, Vec<Answer>) = trees
            .into_iter()
            .filter_map(|tree| {
                let answer = ask_original(oracle, package, seeds, &tree.current())?;
                Some((tree, answer))
            })
            .unzip();
        let batch: Vec<Case> = answers.iter().map(|answer| answer.case.clone()).collect();
        for ((mut tree, mut answer), mut outcome) in
            trees.into_iter().zip(answers).zip(lint_typed(&batch, false))
        {
            let Some(is_different) = differs(&answer, &outcome) else { continue };
            compared.fetch_add(1, Ordering::Relaxed);
            if answer.expected.as_array().is_some_and(|reports| !reports.is_empty()) {
                reported.fetch_add(1, Ordering::Relaxed);
            }
            if !is_different || oracle.depends_on_typescript_version(&answer.original) {
                continue;
            }
            // Keep each shorter program that still differs, and undo the others
            let mut steps = 0;
            let mut is_shorter = tree.simplify();
            while is_shorter && steps < 200 {
                steps += 1;
                let next = ask_original(oracle, package, seeds, &tree.current()).and_then(|next| {
                    let outcome = lint_typed(std::slice::from_ref(&next.case), false).pop()?;
                    let is_different = differs(&next, &outcome)?;
                    (is_different && !oracle.depends_on_typescript_version(&next.original))
                        .then_some((next, outcome))
                });
                is_shorter = if let Some(next) = next {
                    (answer, outcome) = next;
                    tree.simplify()
                } else {
                    tree.complicate()
                };
            }
            let actual = serde_json::to_value(&outcome).unwrap();
            return Some(json!({
                "case": answer.original,
                "want": answer.expected,
                "got": actual.get("reports").unwrap_or(&actual),
            }));
        }
    }
    None
}

/// Prints what the port reports for each generated program, or shows one of them.
///
/// `kill-mutants.mjs` runs it with and without a mutant. A program with two different answers catches
/// the mutant. It needs no original, because the port is known to be equal to it.
fn print_reports(seeds: &[Seed], cases: u32, rng_seed: u64, wanted: Option<usize>) {
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(rng_seed),
        failure_persistence: None,
        ..Config::default()
    });
    let needs_types = |case: &Case| runs_in(case) != RunsIn::RegularPass;
    let is_typed = seeds.iter().any(|seed| needs_types(&seed.runner));
    let kinds = if is_typed { KINDS + TYPED_KINDS } else { KINDS };
    let input = (any::<Index>(), any::<Index>(), vec(change(kinds), 0..6));
    let mut programs = vec![];
    for index in 0..cases as usize {
        let (seed, options, changes) = input.new_tree(&mut runner).unwrap().current();
        let (case, original) = build(seeds, seed, options, &changes);
        if wanted == Some(index) {
            println!("{original}");
            return;
        }
        programs.push(case);
    }
    let print = |length: usize, outcome: &Outcome| {
        let mut hasher = DefaultHasher::new();
        serde_json::to_string(outcome).unwrap().hash(&mut hasher);
        println!("{length} {:x}", hasher.finish());
    };
    // A batch is one run of the checker, so the typed programs wait until all of them are known
    let (typed, regular): (Vec<usize>, Vec<usize>) =
        (0..programs.len()).partition(|index| needs_types(&programs[*index]));
    let mut outcomes = BTreeMap::new();
    for index in regular {
        let outcome = catch_unwind(AssertUnwindSafe(|| lint(&programs[index])))
            .unwrap_or(Outcome::Panic { panic: String::new() });
        outcomes.insert(index, outcome);
    }
    for batch in typed.chunks(TYPED_BATCH) {
        let cases: Vec<Case> = batch.iter().map(|index| programs[*index].clone()).collect();
        outcomes.extend(batch.iter().copied().zip(lint_typed(&cases, false)));
    }
    for (index, outcome) in &outcomes {
        print(programs[*index].code.len(), outcome);
    }
}

fn main() {
    // Proptest catches panics of the linter, so they need no output of their own. This variable shows
    // them, to find out why the whole process ended.
    if env::var_os("ESLINT_PARITY_SHOW_PANICS").is_none() {
        std::panic::set_hook(Box::new(|_| {}));
    }
    let args: Vec<String> = env::args().collect();
    let Seeds { package, seeds } =
        serde_json::from_str(&halves_from_json(&fs::read_to_string(&args[1]).unwrap())).unwrap();
    let cases: u32 = args[2].parse().unwrap();
    let rng_seed: u64 = args[3].parse().unwrap();
    if args.get(4).is_some_and(|mode| mode == "--reports") {
        print_reports(&seeds, cases, rng_seed, args.get(5).map(|index| index.parse().unwrap()));
        return;
    }
    // Each thread keeps a Node process busy too. Several workers share a machine while they port.
    let threads: u32 =
        env::var("ESLINT_PARITY_THREADS").ok().and_then(|count| count.parse().ok()).unwrap_or(3);
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("oracle-server.mjs");
    let (compared, reported) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let differences = Mutex::new(Vec::new());

    // `naming-convention` only reads types with some of its options, so it has seeds for both passes
    let (regular, typed): (Vec<Seed>, Vec<Seed>) =
        seeds.into_iter().partition(|seed| runs_in(&seed.runner) == RunsIn::RegularPass);
    let mut groups = vec![regular, typed];
    groups.retain(|seeds| !seeds.is_empty());
    let cases = cases.div_ceil(u32::try_from(groups.len()).unwrap());

    thread::scope(|scope| {
        for (thread, seeds) in
            (0..threads).flat_map(|thread| groups.iter().map(move |it| (thread, it)))
        {
            let (package, script) = (&package, &script);
            let (compared, reported, differences) = (&compared, &reported, &differences);
            let builder = thread::Builder::new().stack_size(LINT_THREAD_STACK_SIZE);
            let run = move || {
                let mut oracle = Mutex::new(Oracle::start(script));
                let mut runner = TestRunner::new(Config {
                    cases: cases.div_ceil(threads),
                    failure_persistence: None,
                    max_shrink_iters: 3000,
                    // Seeds that follow each other must not share a thread's stream
                    rng_seed: RngSeed::Fixed(rng_seed * 1000 + u64::from(thread)),
                    ..Config::default()
                });
                if runs_in(&seeds[0].runner) != RunsIn::RegularPass {
                    let found = run_typed(
                        &mut runner,
                        cases.div_ceil(threads) as usize,
                        seeds,
                        package,
                        oracle.get_mut().unwrap(),
                        (compared, reported),
                    );
                    differences.lock().unwrap().extend(found);
                    return;
                }
                let input = (any::<Index>(), any::<Index>(), vec(change(KINDS), 0..6));
                let result = runner.run(&input, |(seed, options, changes)| {
                    let (case, original) = build(seeds, seed, options, &changes);
                    let answer = oracle.lock().unwrap().ask(package, &original);
                    // The original cannot parse this program, so there is no truth
                    let Some(expected) = expected_reports(&answer) else { return Ok(()) };
                    let case = match_parser(case, &original, &answer);
                    let actual = match catch_unwind(AssertUnwindSafe(|| lint(&case))) {
                        Ok(Outcome::Fatal { .. }) => return Ok(()),
                        Ok(outcome) => serde_json::to_value(outcome).unwrap(),
                        Err(_) => json!({ "panic": true }),
                    };
                    if expected.is_null() && actual.get("panic").is_none() {
                        return Ok(());
                    }
                    compared.fetch_add(1, Ordering::Relaxed);
                    if expected.as_array().is_some_and(|reports| !reports.is_empty()) {
                        reported.fetch_add(1, Ordering::Relaxed);
                    }
                    if is_same(&expected, actual.get("reports").unwrap_or(&Value::Null)) {
                        Ok(())
                    } else {
                        Err(TestCaseError::fail("differs"))
                    }
                });
                if let Err(TestError::Fail(_, (seed, options, changes))) = result {
                    let (case, original) = build(seeds, seed, options, &changes);
                    let answer = oracle.get_mut().unwrap().ask(package, &original);
                    let case = match_parser(case, &original, &answer);
                    let actual = catch_unwind(AssertUnwindSafe(|| lint(&case)))
                        .map_or(json!({ "panic": true }), |outcome| {
                            serde_json::to_value(outcome).unwrap()
                        });
                    differences.lock().unwrap().push(json!({
                        "case": original, "want": answer["reports"], "got": actual.get("reports").unwrap_or(&actual),
                    }));
                }
            };
            builder.spawn_scoped(scope, run).unwrap();
        }
    });
    println!(
        "{}",
        halves_to_json(
            &json!({
                "compared": compared.into_inner(),
                "reported": reported.into_inner(),
                "differences": differences.into_inner().unwrap(),
            })
            .to_string()
        )
    );
}
