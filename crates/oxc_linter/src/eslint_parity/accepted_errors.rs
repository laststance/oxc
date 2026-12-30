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

/// How the messages without a code start and end.
const MESSAGES: [(&str, &str); 10] = [
    ("Identifier `", "has already been declared"),
    ("Private field '", "must be declared in an enclosing class"),
    ("Private identifier '", "is not allowed outside class bodies"),
    ("Multiple constructor implementations", ""),
    ("Enum member must have initializer", ""),
    ("A 'get' accessor must not have any formal parameters", ""),
    ("Getters and setters must have an implementation", ""),
    ("Missing initializer in const declaration", ""),
    ("Augmentations for the global scope should have", ""),
    ("A rest parameter must be last in a parameter list", ""),
];

/// Whether ESLint lints a TypeScript file in spite of this error.
///
/// Oxlint reports such an error instead of running any rule. ESLint does not see it, so with
/// `eslintParity` the rules run and the error stays with `tsc`. Without that,
/// `no-dupe-class-members` and `no-redeclare` could never report in a TypeScript file. The linter
/// asks for each error of a file that the parser read to the end.
pub fn is_accepted_by_typescript_eslint(error: &OxcDiagnostic) -> bool {
    match (&error.code.scope, &error.code.number) {
        (Some(scope), Some(number)) if scope == "TS" => CODES.contains(&&**number),
        _ => MESSAGES
            .iter()
            .any(|(start, end)| error.message.starts_with(start) && error.message.ends_with(end)),
    }
}
