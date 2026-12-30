//! Errors that the parser of typescript-eslint does not report.

use oxc_diagnostics::OxcDiagnostic;

/// Codes of TypeScript errors that typescript-eslint leaves to `tsc`.
const CODES: [&str; 24] = [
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
    "2369",  // a parameter property outside of an implementation
    "2371",  // a default value outside of an implementation
    "2390",  // a constructor without an implementation
    "2391",  // a function without an implementation
    "17000", // a JSX attribute with an empty expression
];

/// Parts of messages that name such an error, for the ones without a code or with one that this list
/// cannot take as a whole.
const MESSAGES: [&str; 53] = [
    "' modifier cannot be used with '",
    "' modifier cannot be used with a private identifier",
    "'!' at the end of a type is not valid TypeScript syntax",
    "'export statement' declaration can only be used at the top level of a module",
    "'infer' declarations are only permitted in the 'extends' clause",
    "A 'get' accessor must not have any formal parameters",
    "A rest parameter must be last in a parameter list",
    "A type predicate is only allowed in return type position",
    "An accessibility modifier cannot be used with a private identifier",
    "Augmentations for the global scope should have",
    // These five are for a declaration that stands alone behind `if (a)`, `while (a)` or a label
    "Async functions can only be declared at the top level or inside a block",
    "Generators can only be declared at the top level or inside a block",
    "Invalid class declaration",
    "Invalid function declaration",
    "eclaration cannot appear in a single-statement context",
    "Cannot assign to this expression",
    "Constructor can't have get/set modifier",
    "Enum member must have initializer",
    "Getters and setters must have an implementation",
    "Global module exports may only appear at top level",
    "Import declarations in a namespace cannot reference a module",
    "Missing initializer in const declaration",
    "Multiple constructor implementations are not allowed",
    "Static and instance elements cannot share the same private name",
    "The operand of a 'delete' operator cannot be a private identifier",
    "This syntax is reserved in files with the .mts or .cts extension",
    "Type annotation cannot appear on a constructor declaration",
    "expression is only allowed in a generator body",
    "is not allowed in property names",
    "is not allowed outside class bodies",
    "must be declared in an enclosing class",
    "' cannot be used as a parameter property name",
    "' in strict mode",
    "' modifier must precede '",
    "'arguments' is not allowed in static initialization block",
    "'super' can only be referenced in",
    "'with' statements are not allowed",
    "A 'declare' modifier cannot be used with an import declaration",
    "A 'set' accessor cannot have rest parameter",
    "Classes may not have a static property named 'prototype'",
    "Type parameter name cannot be '",
    "Type parameters cannot appear on a constructor declaration",
    "await expression not allowed in formal parameter",
    "Delete of an unqualified identifier in strict mode",
    "Illegal 'use strict' directive in function with non-simple parameter list",
    "Illegal break statement",
    "Illegal continue statement",
    "Invalid regular expression",
    "Super calls are not permitted outside constructors",
    "Unexpected new.target expression",
    "Use of undefined label",
    "is mentioned twice in regular expression literal",
    "yield expression not allowed in formal parameter",
];

/// Whether ESLint lints a TypeScript file in spite of this error.
///
/// Oxlint reports such an error instead of running any rule. ESLint does not see it, so with
/// `eslintParity` the rules run and the error stays with `tsc`. Without that,
/// `no-dupe-class-members` and `no-redeclare` could never report in a TypeScript file. The linter
/// asks for each error of a file that the parser read to the end.
pub fn is_accepted_by_typescript_eslint(error: &OxcDiagnostic) -> bool {
    if let (Some(scope), Some(number)) = (&error.code.scope, &error.code.number)
        && scope == "TS"
        && CODES.contains(&&**number)
    {
        return true;
    }
    let message = &error.message;
    // A label can be declared twice as well, with nearly the same text
    (message.starts_with("Identifier `") && message.ends_with("has already been declared"))
        || MESSAGES.iter().any(|part| message.contains(part))
}
