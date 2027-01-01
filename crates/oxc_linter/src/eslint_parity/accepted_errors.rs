//! Errors that the parser of typescript-eslint does not report.
//!
//! `tasks/eslint_parity/early-errors.mjs` compares this list with the original, on a program for every
//! diagnostic of Oxc's parser and semantic check.

use oxc_ast::{
    AstKind,
    ast::{
        AccessorPropertyType, ArrowFunctionExpression, AssignmentTarget, ChainElement, Expression,
        FunctionType, ImportPhase, Program, PropertyDefinitionType,
    },
    match_member_expression,
};
use oxc_ast_visit::Visit;
use oxc_diagnostics::OxcDiagnostic;
use oxc_span::{GetSpan, Span};
use oxc_syntax::{
    identifier::{is_identifier_part, is_white_space_single_line},
    line_terminator::is_line_terminator,
};

/// Codes of TypeScript errors that typescript-eslint leaves to `tsc`.
const CODES: [&str; 25] = [
    "1015",  // a parameter with a question mark and an initializer
    "1016",  // a required parameter after an optional one
    "1019",  // an index signature parameter with a question mark
    "1021",  // an index signature without a type
    "1036",  // statements in ambient contexts
    "1038",  // `declare` in an ambient context
    "1039",  // initializers in ambient contexts
    "1049",  // a setter without exactly one parameter
    "1063",  // an export assignment in a namespace
    "1095",  // a setter with a return type
    "1183",  // an implementation in an ambient context
    "1194",  // export declarations in a namespace
    "1244",  // an abstract method in a class that is not abstract
    "1253",  // an abstract property in a class that is not abstract
    "1265",  // a rest type behind another one
    "1276",  // an optional `accessor`
    "1319",  // a default export in a namespace
    "1354",  // `readonly` on a type that is no array
    "2309",  // an export assignment next to other exports
    "2371",  // a default value outside of an implementation
    "2390",  // a constructor without an implementation
    "2391",  // a function without an implementation
    "2680",  // a `this` parameter behind another one
    "17000", // a JSX attribute with an empty expression
    "8020",  // a JSDoc type outside of a comment
];

/// Parts of messages that name such an error, for the ones without a code or with one that this list
/// cannot take as a whole.
const MESSAGES: &[&str] = &[
    // Modifiers. `is_refused_here` takes out the places that typescript-estree checks itself
    "' modifier already seen.",
    "' modifier can only appear on a type parameter of a function, method or class",
    "' modifier cannot be used in an ambient context",
    "' modifier cannot be used on a named ",
    "' modifier cannot be used with '",
    "' modifier cannot be used with a private identifier",
    "' modifier must precede '",
    "'export' modifier cannot appear on class elements of this kind",
    "'export' modifier cannot be used here",
    "A 'declare' modifier cannot be used in an already ambient context",
    "A 'declare' modifier cannot be used with an import declaration",
    "A class member cannot have the 'const' keyword",
    "Accessibility modifier already seen",
    "An accessibility modifier cannot be used with a private identifier",
    "Modifiers cannot appear here",
    // Names
    "' cannot be used as a parameter property name",
    "' in strict mode",
    "'await' is a reserved word that cannot be used here",
    "'this' is a reserved word that cannot be used here",
    "'yield' is a reserved word that cannot be used here",
    " name cannot be '",
    "' is not allowed in class field initializer",
    "'arguments' is not allowed in static initialization block",
    "A reserved word cannot be used as an exported binding without",
    "Cannot use 'await using' in class static initialization block",
    "Cannot use 'for await' in class static initialization block",
    "Cannot use await in class static initialization block",
    "The keyword '",
    "as an identifier in a generator context",
    "as an identifier in an async context",
    "cannot be declared as a variable name inside of a",
    "declaration cannot appear in the bare case statement",
    // Where declarations and statements stand
    "' declaration can only be used at the top level of a module",
    "' declarations are only permitted in the 'extends' clause",
    "A 'return' statement cannot be used inside a class static block",
    "A namespace declaration is only allowed at the top level",
    "Ambient modules cannot be nested",
    "An ambient module declaration is only allowed at the top level",
    "Augmentations for the global scope should have",
    "Global module exports may only appear at top level",
    "Import declarations in a namespace cannot reference a module",
    "Only ambient modules can use quoted names",
    // These are for a declaration that stands alone behind `if (a)`, `while (a)` or a label
    "Async functions can only be declared at the top level or inside a block",
    "Generators can only be declared at the top level or inside a block",
    "Invalid class declaration",
    "Invalid function declaration",
    "eclaration cannot appear in a single-statement context",
    // Jumps and labels
    "Illegal break statement",
    "Illegal continue statement",
    "Jump target cannot cross function boundary",
    "Use of undefined label",
    "statement can only jump to a label of an enclosing",
    // Classes
    "Classes can't have an element named '#constructor'",
    "Classes may not have a static property named 'prototype'",
    "Constructor can't be a generator",
    "Constructor can't have get/set modifier",
    "Decorators are not valid here",
    "Decorators may not appear after",
    "Expression must be enclosed in parentheses to be used as a decorator",
    "Multiple constructor implementations are not allowed",
    "Private fields cannot be accessed on super",
    "Static and instance elements cannot share the same private name",
    "Super calls are not permitted outside constructors",
    "Type annotation cannot appear on a constructor declaration",
    "Type parameters cannot appear on a constructor declaration",
    "is not allowed in property names",
    "is not allowed outside class bodies",
    "must be declared in an enclosing class",
    "'super' can only be referenced in",
    "'new super()' is not allowed",
    "Unexpected new.target expression",
    // Parameters and patterns
    "A 'get' accessor must not have any formal parameters",
    "A 'set' accessor cannot have an initializer",
    "A 'set' accessor cannot have an optional parameter",
    "A 'set' accessor cannot have rest parameter",
    "A rest element cannot have a property name",
    "A rest element cannot have an initializer",
    "A rest parameter cannot be optional",
    "A rest parameter cannot have an initializer",
    "A rest parameter must be last in a parameter list",
    "A rest parameter or binding pattern may not have a trailing comma",
    "An accessor cannot have type parameters",
    "accessors cannot declare 'this' parameters",
    "cannot have a `this` parameter",
    "Missing initializer in const declaration",
    "Missing initializer in destructuring declaration",
    "await expression not allowed in formal parameter",
    "yield expression not allowed in formal parameter",
    // Types
    "' at the end of a type is not valid TypeScript syntax",
    "' at the start of a type is not valid TypeScript syntax",
    "A definite assignment assertion '!' is not permitted in this context",
    "A labeled tuple element is declared as ",
    "A required element cannot follow an optional element",
    "A tuple member cannot be both optional and rest",
    "A type predicate is only allowed in return type position",
    "An index signature must have exactly one parameter",
    "An index signature parameter type ",
    "An overload signature cannot be declared as a generator",
    "Enum member must have initializer",
    "Generators are not allowed in an ambient context",
    "Getters and setters must have an implementation",
    "Index signature declarations may not have a trailing comma",
    "Initializers are not allowed in ambient contexts",
    "Type parameter name cannot be '",
    "declarations are not allowed in ambient contexts",
    // Expressions
    "` statement may not be `",
    "'with' statements are not allowed",
    "Cannot assign to this expression",
    "Delete of an unqualified identifier in strict mode",
    "Duplicate import attribute key",
    "Illegal 'use strict' directive in function with non-simple parameter list",
    "Invalid left-hand side in assignment",
    "Invalid rest element target in destructuring",
    "JSX expressions may not use the comma operator",
    "Line terminator not permitted before arrow",
    "Logical expressions and coalesce expressions cannot be mixed",
    "String literal expected",
    "Tagged template expressions are not permitted in an optional chain",
    "The 'u' and 'v' regular expression flags cannot be enabled",
    "The operand of a 'delete' operator cannot be a private identifier",
    "This syntax is reserved in files with the .mts or .cts extension",
    "Trailing comma not allowed",
    "Unexpected flag ",
    "Unexpected import.meta expression",
    "expression is only allowed in a generator body",
    "is mentioned twice in regular expression literal",
    "only allowed within async functions and at the top levels of modules",
    "Invalid regular expression",
    "Keywords cannot contain escape characters",
    "'default' modifier cannot be used here",
    "Using declarations may not have binding patterns",
];

/// Words that stand in front of a declaration or a member.
const MODIFIERS: [&str; 15] = [
    "abstract",
    "accessor",
    "async",
    "const",
    "declare",
    "default",
    "export",
    "in",
    "out",
    "override",
    "private",
    "protected",
    "public",
    "readonly",
    "static",
];

/// Whether ESLint lints a TypeScript file in spite of these errors.
///
/// Oxlint reports such errors instead of running any rule. ESLint does not see them, so with
/// `eslintParity` the rules run and the errors stay with `tsc`. Without that,
/// `no-dupe-class-members` and `no-redeclare` could never report in a TypeScript file. The linter
/// asks for the errors of a file that the parser read to the end.
pub fn is_accepted_by_typescript_eslint(errors: &[OxcDiagnostic], program: &Program) -> bool {
    errors.iter().all(|error| is_listed(error) && !is_refused_here(error, program))
        && !has_refused_construct(program)
}

/// Whether ESLint lints a JavaScript file in spite of these errors.
///
/// ES2015 lets a function with a default value or a pattern say `"use strict"`. `strict` reports it.
pub fn is_accepted_by_espree(errors: &[OxcDiagnostic], ecma_version: u64) -> bool {
    let is_early = "Illegal 'use strict' directive in function with non-simple parameter list";
    ecma_version == 2015 && errors.iter().all(|error| error.message == is_early)
}

/// Whether an error is of a kind that typescript-eslint leaves to `tsc`.
fn is_listed(error: &OxcDiagnostic) -> bool {
    if let (Some(scope), Some(number)) = (&error.code.scope, &error.code.number)
        && scope == "TS"
        && CODES.contains(&&**number)
    {
        return true;
    }
    let message = &error.message;
    // A name and a label can be declared twice
    message.ends_with("has already been declared")
        || MESSAGES.iter().any(|part| message.contains(part))
}

/// Whether typescript-eslint refuses a listed error at this place.
///
/// Some messages of Oxc cover places that the original treats two ways. The text around the error
/// tells them apart. `is_accepted_by_typescript_eslint` calls it for each error.
fn is_refused_here(error: &OxcDiagnostic, program: &Program) -> bool {
    let source = program.source_text;
    let message = &*error.message;
    let Some(label) = error.labels.first() else { return false };
    let (start, end) = (label.offset() as usize, (label.offset() + label.len()) as usize);
    let (Some(before), Some(marked), Some(after)) =
        (source.get(..start), source.get(start..end), source.get(end..))
    else {
        return false;
    };
    if message.contains("Tagged template expressions are not permitted in an optional chain") {
        // Only the template right behind `?.` is read
        return !before.trim_end().ends_with("?.");
    }
    if message.contains("Decorators are not valid here") {
        return !starts_static_block(after);
    }
    if message.contains("'default' modifier cannot be used here") {
        // Only `@d default class` is read. Oxc builds another tree for `export @d default class`
        let mut words = before.split_whitespace().rev();
        let has_decorator = words.next().is_some_and(|word| word.starts_with('@'));
        return !(has_decorator
            && words.next() != Some("export")
            && first_word(after).0 == "class");
    }
    if message.contains("Using declarations may not have binding patterns") {
        // Only `for (await using {} of x)` is read
        return first_word(after).0 != "of";
    }
    if message.contains("Keywords cannot contain escape characters") {
        let (Ok(start), Ok(end)) = (u32::try_from(start), u32::try_from(end)) else {
            return true;
        };
        return !is_read_escape(program, Span::new(start, end));
    }
    if message.contains("Modifiers cannot appear here")
        || message.contains("Accessibility modifier already seen")
    {
        // The original does not look at the modifiers of a static block, but for `default`
        return marked == "default" || !starts_static_block(after);
    }
    if message.contains("'export' modifier cannot be used here") {
        // `declare export` and `async export function` are only in the wrong order
        let is_order = last_word(before) == "declare"
            || last_word(before) == "async" && first_word(after).0 == "function";
        return !is_order;
    }
    let member = skip_modifiers(after);
    let modifiers = [last_word(before), marked, first_word(after).0];
    let is_variance = modifiers.iter().any(|modifier| matches!(*modifier, "in" | "out"));
    if message.contains("'export' modifier cannot appear on class elements of this kind") {
        // Oxc does not report `in` and `out` on a constructor, the original does
        return last_word(before) == "abstract" || member == "constructor" && is_variance;
    }
    if message.contains("' modifier must precede '") {
        // A constructor takes none of these
        return member == "constructor"
            && modifiers.iter().any(|modifier| matches!(*modifier, "async" | "in" | "out"));
    }
    if message.contains("'accessor' modifier cannot be used with 'async' modifier") {
        return true;
    }
    if message.contains("'this' is a reserved word") {
        // Only a later parameter named `this` is read, not `import { a as this }`
        return !before.trim_end().ends_with(',');
    }
    if message.contains("declarations are not allowed in ambient contexts") {
        // A `using` without a value is refused
        return !marked.contains('=');
    }
    if message.contains("cannot be used in an already ambient context") {
        return modifiers.contains(&"async");
    }
    if message.starts_with("The keyword '") {
        // `public in class C {}` is a declaration with two modifiers for TypeScript
        let (next, rest) = first_word(after);
        return next == "in" && matches!(first_word(rest).0, "class" | "function");
    }
    false
}

/// Text behind whitespace and comments.
fn skip_trivia(mut text: &str) -> &str {
    loop {
        text = text.trim_start_matches(|c| is_white_space_single_line(c) || is_line_terminator(c));
        if let Some(comment) = text.strip_prefix("/*") {
            text = comment.split_once("*/").map_or("", |(_, rest)| rest);
        } else if let Some(comment) = text.strip_prefix("//") {
            text = comment.find(is_line_terminator).map_or("", |at| &comment[at..]);
        } else {
            return text;
        }
    }
}

/// The word that a text starts with, and what follows it.
fn first_word(text: &str) -> (&str, &str) {
    let text = skip_trivia(text);
    text.split_at(text.find(|c| !is_identifier_part(c)).unwrap_or(text.len()))
}

/// The word that a text ends with.
fn last_word(text: &str) -> &str {
    let text = text.trim_end();
    let start = text.char_indices().rev().take_while(|&(_, c)| is_identifier_part(c)).last();
    start.map_or("", |(at, _)| &text[at..])
}

/// The first word of a text that is no modifier.
fn skip_modifiers(mut text: &str) -> &str {
    loop {
        let (word, rest) = first_word(text);
        if !MODIFIERS.contains(&word) {
            return word;
        }
        text = rest;
    }
}

/// Whether `static {` follows, maybe behind more modifiers or decorators.
fn starts_static_block(mut text: &str) -> bool {
    loop {
        text = skip_trivia(text);
        let (word, rest) = first_word(text.strip_prefix('@').unwrap_or(text));
        if word == "static" && skip_trivia(rest).starts_with('{') {
            return true;
        }
        if !(MODIFIERS.contains(&word) || text.starts_with('@')) {
            return false;
        }
        text = rest;
    }
}

/// Whether typescript-eslint reads the keyword with an escape at `keyword`.
///
/// It reads one in `new.target`, `import.meta`, `import type`, `import defer` and in a specifier
/// with `type`, and no other. `is_refused_here` calls it.
fn is_read_escape(program: &Program, keyword: Span) -> bool {
    let mut finder = ReadEscape { source: program.source_text, keyword, is_found: false };
    finder.visit_program(program);
    finder.is_found
}

struct ReadEscape<'s> {
    source: &'s str,
    keyword: Span,
    is_found: bool,
}

impl ReadEscape<'_> {
    /// Whether the keyword is the word behind `import`.
    fn is_behind_import(&self, declaration: Span) -> bool {
        let behind =
            &self.source[declaration.start as usize + "import".len()..declaration.end as usize];
        let skipped = behind.len() - skip_trivia(behind).len();
        self.keyword.start as usize == declaration.start as usize + "import".len() + skipped
    }

    /// Whether the keyword is `type` of a specifier, or the `as` or name behind it.
    fn is_in_type_specifier(&self, specifier: Span) -> bool {
        if !specifier.contains_inclusive(self.keyword) {
            return false;
        }
        // `{ \u0074ype x }`: the escaped word is the modifier itself
        if self.keyword.start == specifier.start {
            return true;
        }
        let text = &self.source[specifier.start as usize..self.keyword.start as usize];
        let (first, rest) = first_word(text);
        let (second, rest) = first_word(rest);
        // `type \u0061s x` and `type as \u0061s x`, but not `type x \u0061s y`
        first == "type" && (second.is_empty() || second == "as" && skip_trivia(rest).is_empty())
    }
}

impl<'a> Visit<'a> for ReadEscape<'_> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        self.is_found |= match kind {
            // The name behind the `.` ends the expression
            AstKind::ImportMeta(meta) => meta.span.end == self.keyword.end,
            AstKind::NewTarget(meta) => meta.span.end == self.keyword.end,
            AstKind::ImportDeclaration(declaration) => {
                (declaration.import_kind.is_type() || declaration.phase == Some(ImportPhase::Defer))
                    && self.is_behind_import(declaration.span)
            }
            AstKind::TSImportEqualsDeclaration(declaration) => {
                declaration.import_kind.is_type() && self.is_behind_import(declaration.span)
            }
            AstKind::ImportSpecifier(specifier) => self.is_in_type_specifier(specifier.span),
            AstKind::ExportSpecifier(specifier) => self.is_in_type_specifier(specifier.span),
            _ => false,
        };
    }
}

/// Whether the file has a construct that typescript-estree refuses, and whose errors in Oxc name
/// other places that it accepts as well.
fn has_refused_construct(program: &Program) -> bool {
    let mut finder = RefusedConstruct {
        source: program.source_text,
        is_found: false,
        contexts: vec![],
        type_names: 0,
    };
    finder.visit_program(program);
    finder.is_found
}

struct RefusedConstruct<'s> {
    source: &'s str,
    is_found: bool,
    /// Whether `await` and `yield` are keywords, for each function around the node.
    contexts: Vec<(bool, bool)>,
    /// How many type names are around the node. There `await` is a name in every function.
    type_names: u32,
}

impl RefusedConstruct<'_> {
    /// Whether TypeScript takes `name` as a keyword here, so that it names nothing.
    fn is_keyword(&self, name: &str) -> bool {
        let (is_async, is_generator) = self.contexts.last().copied().unwrap_or_default();
        name == "await" && is_async || name == "yield" && is_generator
    }

    /// Whether the arrow starts with `(await`, which TypeScript reads as `await` in parentheses.
    fn starts_with_keyword(&self, arrow: &ArrowFunctionExpression) -> bool {
        let Some(first) = arrow.params.items.first() else { return false };
        let Some(name) = first.pattern.get_binding_identifier() else { return false };
        if !self.is_keyword(&name.name) {
            return false;
        }
        let head = skip_trivia(&self.source[arrow.span.start as usize..name.span.start as usize]);
        let head = skip_trivia(head.strip_prefix("async").unwrap_or(head));
        head.strip_prefix('(').is_some_and(|rest| skip_trivia(rest).is_empty())
    }
}

impl<'a> Visit<'a> for RefusedConstruct<'_> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        self.is_found |= match kind {
            // Only the statement with `declare` itself counts, not one in a `declare namespace`
            AstKind::VariableDeclaration(declaration) if declaration.declare => {
                declaration.declarations.iter().any(|declarator| {
                    // `declare const a = 1` is read, `declare const a: number = 1` is not
                    declarator.definite
                        || declarator.init.is_some()
                            && (!declaration.kind.is_const()
                                || declarator.type_annotation.is_some())
                })
            }
            AstKind::Function(function) => {
                function.declare && function.body.is_some()
                    || function.generator && function.r#type == FunctionType::TSDeclareFunction
            }
            // Only its type can follow `this`
            AstKind::FormalParameter(parameter) => {
                (parameter.initializer.is_some() || parameter.optional)
                    && parameter
                        .pattern
                        .get_binding_identifier()
                        .is_some_and(|name| name.name == "this")
            }
            AstKind::PropertyDefinition(property) => {
                property.definite
                    && property.r#type == PropertyDefinitionType::TSAbstractPropertyDefinition
            }
            AstKind::AccessorProperty(property) => {
                property.definite
                    && property.r#type == AccessorPropertyType::TSAbstractAccessorProperty
            }
            // `x as T = y` is refused, `(x as T) = y` is read
            AstKind::AssignmentExpression(assignment) => {
                is_bare_type_target(&assignment.left, assignment.span)
            }
            // `[x as T = 1] = y` and `[f()! = 1] = y` are refused, `[(x as T) = 1] = y` is read
            AstKind::AssignmentTargetWithDefault(target) => {
                is_bare_type_target(&target.binding, target.span)
                    || target.binding.get_expression().is_some_and(|expression| {
                        !matches!(
                            expression.get_inner_expression(),
                            Expression::Identifier(_) | match_member_expression!(Expression)
                        )
                    })
            }
            // `a?.#b` and `a?.b.#c`
            AstKind::ChainExpression(chain) => {
                matches!(chain.expression, ChainElement::PrivateFieldExpression(_))
            }
            // `(await) => 1` in an async function
            AstKind::ArrowFunctionExpression(arrow) => self.starts_with_keyword(arrow),
            // `async (a = await) => 1`
            AstKind::IdentifierReference(reference) => {
                reference.name == "await" && self.type_names == 0 && self.is_keyword("await")
            }
            // `type await = 1` in an async function
            AstKind::TSTypeAliasDeclaration(declaration) => self.is_keyword(&declaration.id.name),
            AstKind::TSInterfaceDeclaration(declaration) => self.is_keyword(&declaration.id.name),
            AstKind::TSEnumDeclaration(declaration) => self.is_keyword(&declaration.id.name),
            AstKind::TSImportEqualsDeclaration(declaration) => {
                self.is_keyword(&declaration.id.name)
            }
            AstKind::TSNamespaceDeclaration(declaration) => self.is_keyword(&declaration.id.name),
            _ => false,
        };
        match kind {
            AstKind::Function(function) => {
                self.contexts.push((function.r#async, function.generator));
            }
            AstKind::ArrowFunctionExpression(arrow) => self.contexts.push((arrow.r#async, false)),
            AstKind::StaticBlock(_) => self.contexts.push((true, false)),
            AstKind::PropertyDefinition(_) => self.contexts.push((false, false)),
            AstKind::TSTypeReference(_) | AstKind::TSTypeQuery(_) => self.type_names += 1,
            _ => {}
        }
    }

    fn leave_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::Function(_)
            | AstKind::ArrowFunctionExpression(_)
            | AstKind::StaticBlock(_)
            | AstKind::PropertyDefinition(_) => {
                self.contexts.pop();
            }
            AstKind::TSTypeReference(_) | AstKind::TSTypeQuery(_) => self.type_names -= 1,
            _ => {}
        }
    }
}

/// Whether an assignment starts with `x as T`, `x satisfies T` or `<T>x` without parentheses.
fn is_bare_type_target(target: &AssignmentTarget, assignment: Span) -> bool {
    matches!(
        target,
        AssignmentTarget::TSAsExpression(_)
            | AssignmentTarget::TSSatisfiesExpression(_)
            | AssignmentTarget::TSTypeAssertion(_)
    ) && target.span().start == assignment.start
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("accepted_errors");
}
