//! `@typescript-eslint/type-utils` 8 on the types of `tsrs`.
//!
//! Function names follow the original, so a rule reads the same in both languages.

use std::{borrow::Cow, fmt::Write, path::Path};

use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::ast::Expression;
use oxc_type_aware::{
    TypeServices,
    ast::{
        self, CheckFlags, INTERNAL_SYMBOL_NAME_PREFIX, Kind, Node, SourceFile, Symbol, SymbolFlags,
    },
    checker::{Checker, ContextFlags, ObjectFlags, Type, TypeFlags, TypeFormatFlags},
    compiler::Program,
    core::{P, tspath},
};

use super::{
    ecma_regex::EcmaRegex,
    js_text::{from_typescript, from_units, units},
    node_path,
    ts_api_utils::{
        self, call_signatures, construct_signatures, intersection_constituents, intrinsic_name,
        is_falsy_type, is_intrinsic_error_type, is_object_type, is_symbol_flag_set,
        is_thenable_type, is_true_literal_type, is_type_parameter, is_type_reference,
        type_constituents, union_constituents,
    },
    typescript::unparenthesized,
};

/// Looks at the type, or at every part if it is a union.
pub fn is_type_flag_set(ty: P<Type>, flags: TypeFlags) -> bool {
    union_constituents(&ty).iter().any(|part| part.flags().intersects(flags))
}

pub fn is_type_any_type(ty: P<Type>) -> bool {
    is_type_flag_set(ty, TypeFlags::Any)
}

pub fn is_type_unknown_type(ty: P<Type>) -> bool {
    is_type_flag_set(ty, TypeFlags::Unknown)
}

pub fn is_type_never_type(ty: P<Type>) -> bool {
    is_type_flag_set(ty, TypeFlags::Never)
}

/// A string, number or bigint literal type.
pub fn is_type_literal_type(ty: P<Type>) -> bool {
    ty.flags()
        .intersects(TypeFlags::StringLiteral | TypeFlags::NumberLiteral | TypeFlags::BigIntLiteral)
}

/// Whether writing this property on a value of this type is an error.
pub fn is_property_readonly_in_type(
    checker: &mut Checker,
    program: &Program,
    ty: P<Type>,
    property: P<Symbol>,
) -> bool {
    property.check_flags().intersects(CheckFlags::Readonly)
        || ts_api_utils::is_property_readonly_in_type(checker, program, ty, property.name())
}

/// Whether the type is or accepts `null` or `undefined`.
pub fn is_nullable_type(ty: P<Type>) -> bool {
    is_type_flag_set(
        ty,
        TypeFlags::Any
            | TypeFlags::Unknown
            | TypeFlags::Null
            | TypeFlags::Undefined
            | TypeFlags::Void,
    )
}

/// Whether the type is `any[]` or `readonly any[]`.
pub fn is_type_any_array_type(checker: &mut Checker, ty: P<Type>) -> bool {
    checker.is_array_type(ty)
        && checker.get_type_arguments(ty).first().is_some_and(|element| is_type_any_type(*element))
}

/// Whether the type is `unknown[]` or `readonly unknown[]`.
pub fn is_type_unknown_array_type(checker: &mut Checker, ty: P<Type>) -> bool {
    checker.is_array_type(ty)
        && checker
            .get_type_arguments(ty)
            .first()
            .is_some_and(|element| is_type_unknown_type(*element))
}

/// The type of a node, or what a type parameter there extends.
pub fn get_constrained_type_at_location(checker: &mut Checker, node: P<Node>) -> P<Type> {
    let ty = checker.get_type_at_location(node);
    checker.get_base_constraint_of_type(ty).unwrap_or(ty)
}

pub fn is_symbol_from_default_library(program: &Program, symbol: Option<P<Symbol>>) -> bool {
    symbol.is_some_and(|symbol| {
        symbol
            .declarations()
            .iter()
            .filter_map(|declaration| ast::get_source_file_of_node(*declaration))
            .any(|file| program.is_source_file_default_library(file.path()))
    })
}

/// Whether the type is `Promise` or a class that extends it.
pub fn is_promise_like(program: &Program, checker: &mut Checker, ty: P<Type>) -> bool {
    is_builtin_symbol_like(program, checker, ty, &["Promise"])
}

/// Whether the type is that of the `Promise` class itself.
pub fn is_promise_constructor_like(program: &Program, checker: &mut Checker, ty: P<Type>) -> bool {
    is_builtin_symbol_like(program, checker, ty, &["PromiseConstructor"])
}

/// Whether the type, or one that it extends, is one of these types from TypeScript's own library.
pub fn is_builtin_symbol_like(
    program: &Program,
    checker: &mut Checker,
    ty: P<Type>,
    names: &[&str],
) -> bool {
    is_builtin_symbol_like_recurser(checker, ty, &mut |_, part| {
        let Some(symbol) = part.symbol() else { return Some(false) };
        (names.contains(&symbol.name()) && is_symbol_from_default_library(program, Some(symbol)))
            .then_some(true)
    })
}

/// Asks `predicate` about each part of a type and about its base types. `None` means "go on".
pub fn is_builtin_symbol_like_recurser(
    checker: &mut Checker,
    ty: P<Type>,
    predicate: &mut dyn FnMut(&mut Checker, P<Type>) -> Option<bool>,
) -> bool {
    if ty.is_intersection() {
        return ty
            .types()
            .iter()
            .any(|part| is_builtin_symbol_like_recurser(checker, *part, predicate));
    }
    if ty.is_union() {
        return ty
            .types()
            .iter()
            .all(|part| is_builtin_symbol_like_recurser(checker, *part, predicate));
    }
    if is_type_parameter(ty) {
        return checker.get_base_constraint_of_type(ty).is_some_and(|constraint| {
            is_builtin_symbol_like_recurser(checker, constraint, predicate)
        });
    }
    if let Some(answer) = predicate(checker, ty) {
        return answer;
    }
    if let Some(symbol) = ty.symbol()
        && is_symbol_flag_set(symbol, SymbolFlags::Class | SymbolFlags::Interface)
    {
        let declared = checker.get_declared_type_of_symbol(symbol);
        return checker
            .get_base_types(declared)
            .iter()
            .any(|base| is_builtin_symbol_like_recurser(checker, *base, predicate));
    }
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnyType {
    Any,
    PromiseAny,
    AnyArray,
    Safe,
}

/// Tells `any`, `any[]` and `Promise<any>` from all other types.
pub fn discriminate_any_type(
    program: &Program,
    checker: &mut Checker,
    ty: P<Type>,
    node: P<Node>,
) -> AnyType {
    fn worker(
        program: &Program,
        checker: &mut Checker,
        ty: P<Type>,
        node: P<Node>,
        visited: &mut Vec<P<Type>>,
    ) -> AnyType {
        if visited.contains(&ty) {
            return AnyType::Safe;
        }
        visited.push(ty);
        if is_type_any_type(ty) {
            return AnyType::Any;
        }
        if is_type_any_array_type(checker, ty) {
            return AnyType::AnyArray;
        }
        for part in type_constituents(&ty) {
            let alias = part.alias().and_then(|alias| alias.symbol());
            if alias.is_some_and(|alias| alias.name() == "Awaited")
                && is_symbol_from_default_library(program, alias)
            {
                continue;
            }
            if is_thenable_type(checker, node, *part)
                && let Some(awaited) = checker.get_awaited_type(*part)
                && worker(program, checker, awaited, node, visited) == AnyType::Any
            {
                return AnyType::PromiseAny;
            }
        }
        AnyType::Safe
    }
    worker(program, checker, ty, node, &mut vec![])
}

/// The node that ESTree has for a parameter: its name, if there is no `...` and no default value.
///
/// A rule asks it before it looks up the type. In `rows.map(({ a }) => a)`, the name can be `unknown` where the
/// whole parameter is `{ a: any }`.
pub fn node_of_parameter(parameter: P<Node>) -> P<Node> {
    let declaration = parameter.as_parameter_declaration();
    if declaration.dot_dot_dot_token().is_some() || parameter.initializer().is_some() {
        return parameter;
    }
    parameter.name().unwrap_or(parameter)
}

/// The type of the place that a value goes to, for example of a parameter.
pub fn get_contextual_type(checker: &mut Checker, node: P<Node>) -> Option<P<Type>> {
    let parent = node.parent()?;
    match parent.kind() {
        // The checker gives nothing for a callee
        Kind::CallExpression | Kind::NewExpression | Kind::TemplateSpan => {
            checker.get_contextual_type_exported(node, ContextFlags::None)
        }
        Kind::VariableDeclaration | Kind::PropertyDeclaration | Kind::Parameter => {
            parent.type_node().map(|node| checker.get_type_from_type_node(node))
        }
        Kind::JsxExpression => checker.get_contextual_type_exported(parent, ContextFlags::None),
        Kind::PropertyAssignment | Kind::ShorthandPropertyAssignment
            if node.kind() == Kind::Identifier =>
        {
            checker.get_contextual_type_exported(node, ContextFlags::None)
        }
        Kind::BinaryExpression => {
            let binary = parent.as_binary_expression();
            // On the left side, this is the type of the node itself
            (binary.operator_token.kind() == Kind::EqualsToken)
                .then(|| checker.get_type_at_location(binary.left))
        }
        _ => None,
    }
}

/// The `extends` and `implements` parts of a class or interface.
pub fn heritage_clauses(node: P<Node>) -> &'static [P<Node>] {
    let clauses = match node.kind() {
        Kind::ClassDeclaration => node.as_class_declaration().heritage_clauses(),
        Kind::ClassExpression => node.as_class_expression().heritage_clauses(),
        Kind::InterfaceDeclaration => node.as_interface_declaration().heritage_clauses(),
        _ => None,
    };
    clauses.map_or(&[], |clauses| clauses.nodes())
}

/// Name of a type. Everything that is a string at runtime gives `string`.
pub fn get_type_name(checker: &mut Checker, ty: P<Type>) -> String {
    let string = || "string".to_string();
    if ty.flags().intersects(TypeFlags::StringLike) {
        return string();
    }
    // Without a base constraint, `T extends T` would lead back here forever
    if is_type_parameter(ty)
        && checker.get_base_constraint_of_type(ty).is_some()
        && let Some(symbol) = ty.symbol()
        && let Some(declaration) = symbol.declarations().first()
        && declaration.kind() == Kind::TypeParameter
        && let Some(constraint) = declaration.as_type_parameter_declaration().constraint
    {
        let constraint = checker.get_type_from_type_node(constraint);
        return get_type_name(checker, constraint);
    }
    let parts = type_constituents(&ty);
    if ty.is_union() && parts.iter().all(|part| get_type_name(checker, *part) == "string")
        || ty.is_intersection()
            && parts.iter().any(|part| get_type_name(checker, *part) == "string")
    {
        return string();
    }
    checker.type_text(ty)
}

/// Finds an `any` that goes to a place of another type, also inside of type arguments.
///
/// # Returns
/// The type of the value and the type of the place, or `None` if the assignment is safe.
pub fn is_unsafe_assignment(
    checker: &mut Checker,
    ty: P<Type>,
    receiver: P<Type>,
    sender: Option<&Expression<'_>>,
) -> Option<(P<Type>, P<Type>)> {
    fn worker(
        checker: &mut Checker,
        ty: P<Type>,
        receiver: P<Type>,
        is_empty_map: bool,
        visited: &mut Vec<(P<Type>, P<Type>)>,
    ) -> Option<(P<Type>, P<Type>)> {
        if is_type_any_type(ty) {
            // `unknown` accepts `any`
            if is_type_unknown_type(receiver) {
                return None;
            }
            if !is_type_any_type(receiver) {
                return Some((ty, receiver));
            }
        }
        if visited.contains(&(ty, receiver)) {
            return None;
        }
        visited.push((ty, receiver));
        if !is_type_reference(ty)
            || !is_type_reference(receiver)
            || ty.target() != receiver.target()
        {
            return None;
        }
        if is_empty_map {
            return None;
        }
        let arguments = checker.get_type_arguments(ty);
        let receiver_arguments = checker.get_type_arguments(receiver);
        arguments
            .iter()
            .zip(receiver_arguments)
            .any(|(argument, receiver)| {
                worker(checker, *argument, *receiver, is_empty_map, visited).is_some()
            })
            .then_some((ty, receiver))
    }
    // `new Map()` is typed as `Map<any, any>`, which no one means
    let is_empty_map = matches!(sender, Some(Expression::NewExpression(it))
        if it.arguments.is_empty()
            && it.type_arguments.is_none()
            && matches!(unparenthesized(&it.callee), Expression::Identifier(it) if it.name == "Map"));
    worker(checker, ty, receiver, is_empty_map, &mut vec![])
}

/// Names a type or a value in rule options such as `allowForKnownSafeCalls`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum TypeOrValueSpecifier {
    /// Matches by name, wherever the type is declared.
    Name(#[schemars(with = "String")] Pattern),
    /// Matches by name and by the place of the declaration.
    From(Specifier),
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "from", rename_all = "lowercase", deny_unknown_fields)]
pub enum Specifier {
    /// Declared in this project.
    File {
        name: Patterns,
        /// Path of the declaring file, relative to the project folder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// Whether types that extend this one match too.
        #[serde(default, rename = "includeDerived")]
        include_derived: bool,
    },
    /// Declared in TypeScript's own `lib.*.d.ts` files.
    Lib {
        name: Patterns,
        /// Whether types that extend this one match too.
        #[serde(default, rename = "includeDerived")]
        include_derived: bool,
    },
    /// Declared in an npm package.
    Package {
        name: Patterns,
        /// Name of the package.
        #[schemars(with = "String")]
        package: Pattern,
        /// Whether types that extend this one match too.
        #[serde(default, rename = "includeDerived")]
        include_derived: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Patterns {
    One(#[schemars(with = "String")] Pattern),
    Many(#[schemars(with = "Vec<String>")] Vec<Pattern>),
}

/// A name, or a regular expression written as `/pattern/flags`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Pattern {
    text: String,
    regex: Option<EcmaRegex>,
}

impl TypeOrValueSpecifier {
    /// Names types of TypeScript's own library, for the default options of a rule.
    pub fn from_lib(names: &[&str]) -> Self {
        let names = names.iter().map(|name| Pattern { text: (*name).to_string(), regex: None });
        Self::From(Specifier::Lib { name: Patterns::Many(names.collect()), include_derived: false })
    }
}

impl TryFrom<String> for Pattern {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let parts = text.strip_prefix('/').and_then(|rest| rest.rsplit_once('/')).filter(
            |(source, flags)| {
                !source.is_empty()
                    && !source.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
                    && flags.chars().all(|flag| "dgimsuvy".contains(flag))
            },
        );
        let regex = parts.map(|(source, flags)| EcmaRegex::new(source, flags)).transpose()?;
        Ok(Self { text, regex })
    }
}

impl From<Pattern> for String {
    fn from(pattern: Pattern) -> Self {
        pattern.text
    }
}

impl Pattern {
    fn matches(&self, name: &str) -> bool {
        self.regex.as_ref().map_or_else(|| self.text == name, |regex| regex.is_match(name))
    }
}

impl Patterns {
    fn matches(&self, name: &str) -> bool {
        match self {
            Self::One(pattern) => pattern.matches(name),
            Self::Many(patterns) => patterns.iter().any(|pattern| pattern.matches(name)),
        }
    }
}

impl Specifier {
    fn name(&self) -> &Patterns {
        let (Self::File { name, .. } | Self::Lib { name, .. } | Self::Package { name, .. }) = self;
        name
    }

    fn include_derived(&self) -> bool {
        let (Self::File { include_derived, .. }
        | Self::Lib { include_derived, .. }
        | Self::Package { include_derived, .. }) = self;
        *include_derived
    }

    fn matches_source(
        &self,
        program: &Program,
        checker: &mut Checker,
        symbol: Option<P<Symbol>>,
        alias: Option<P<Symbol>>,
    ) -> bool {
        let declarations = symbol.map_or(&[][..], |symbol| symbol.declarations());
        let mut files = declarations.iter().filter_map(|it| ast::get_source_file_of_node(*it));
        let folder = program.host().get_current_directory();
        // `getCanonicalFileName`, which also cuts off a slash at the end
        let has_case_sensitive_files = program.host().fs().use_case_sensitive_file_names();
        let canonical = |path: &str| {
            tspath::get_canonical_file_name(path.trim_end_matches('/'), has_case_sensitive_files)
        };
        match self {
            Self::File { path: None, .. } => {
                let folder = canonical(folder);
                files.any(|file| {
                    !program.is_source_file_from_external_library(file)
                        && !program.is_source_file_default_library(file.path())
                        && canonical(file.file_name()).starts_with(&folder)
                })
            }
            Self::File { path: Some(path), .. } => {
                // Only Windows takes `\\` for a slash
                let path =
                    if cfg!(windows) { tspath::normalize_slashes(path) } else { path.clone() };
                let path = canonical(&node_path::join(folder, &path));
                files.any(|file| canonical(file.file_name()) == path)
            }
            // Types such as `string` have no declaration, they count as part of the library
            Self::Lib { .. } => {
                declarations.is_empty()
                    || files.any(|file| program.is_source_file_default_library(file.path()))
            }
            Self::Package { package, .. } => {
                is_declared_in_package(program, checker, package, &[symbol, alias], declarations)
            }
        }
    }
}

fn is_declared_in_package(
    program: &Program,
    checker: &mut Checker,
    package: &Pattern,
    symbols: &[Option<P<Symbol>>],
    declarations: &[P<Node>],
) -> bool {
    // `declare module 'package' { ... }`
    let is_in_module = |declaration: &P<Node>| {
        let mut node = Some(*declaration);
        while let Some(current) = node {
            if current.kind() == Kind::ModuleDeclaration
                && let Some(name) = current.name()
            {
                if name.kind() == Kind::StringLiteral {
                    return package.matches(name.text());
                }
                // `namespace x {}` and `global {}` can lie inside of a module
                if current.as_module_declaration().keyword == Kind::ModuleKeyword {
                    return false;
                }
            }
            node = current.parent();
        }
        false
    };
    declarations.iter().any(is_in_module)
        || declarations.iter().filter_map(|it| ast::get_source_file_of_node(*it)).any(|file| {
            program.is_source_file_from_external_library(file)
                && package_path_of(program, file).is_some_and(|path| is_path_of(package, &path))
        })
        || is_exported_from(program, checker, package, symbols)
}

/// Whether a path such as `@types/semver/classes/semver.d.ts` lies in this package.
fn is_path_of(package: &Pattern, path: &str) -> bool {
    if package.regex.is_some() {
        let mut parts = path.split('/');
        let first = parts.next().unwrap_or_default();
        let name = if first.starts_with('@') {
            format!("{first}/{}", parts.next().unwrap_or_default())
        } else {
            first.to_string()
        };
        // `@types/babel__core` holds the types of `@babel/core`
        let typed = name.strip_prefix("@types/").map(|name| {
            name.rsplit_once("__")
                .map_or_else(|| name.to_string(), |(scope, name)| format!("@{scope}/{name}"))
        });
        return package.matches(&name) || typed.is_some_and(|name| package.matches(&name));
    }
    let is_in = |path: &str, name: &str| {
        path.strip_prefix(name).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    let types_name = package
        .text
        .strip_prefix('@')
        .and_then(|name| name.split_once('/'))
        .map_or_else(|| package.text.clone(), |(scope, name)| format!("{scope}__{name}"));
    is_in(path, &package.text) || is_in(path.strip_prefix("@types/").unwrap_or(path), &types_name)
}

/// Path of a file that starts with the name of its package instead of the folder.
fn package_path_of(program: &Program, file: P<SourceFile>) -> Option<String> {
    let file_name = file.file_name();
    let mut folder = Path::new(file_name).parent();
    while let Some(current) = folder {
        let config = program.host().fs().read_file(&current.join("package.json").to_string_lossy());
        if let Some(config) = config
            && let Ok(config) = serde_json::from_str::<serde_json::Value>(&config)
            && let Some(name) = config["name"].as_str().filter(|name| !name.is_empty())
        {
            return Some(format!("{name}{}", &file_name[current.to_string_lossy().len()..]));
        }
        folder = current.parent();
    }
    None
}

/// Whether the entry file of the package exports one of the symbols, wherever it is declared.
fn is_exported_from(
    program: &Program,
    checker: &mut Checker,
    package: &Pattern,
    symbols: &[Option<P<Symbol>>],
) -> bool {
    if package.regex.is_some() {
        return false;
    }
    let mut modules = vec![];
    modules.extend(checker.try_find_ambient_module_exported(&package.text));
    // The original resolves the package from each project folder. A file that imports the package
    // has done that already.
    for file in program.get_source_files() {
        for import in file.imports() {
            if import.text() == package.text
                && let Some(symbol) = checker.get_symbol_at_location_exported(*import)
                && !modules.contains(&symbol)
            {
                modules.push(symbol);
            }
        }
    }
    modules.into_iter().any(|module| {
        checker.get_exports_of_module_exported(module).into_iter().any(|export| {
            let export = if is_symbol_flag_set(export, SymbolFlags::Alias) {
                checker.get_aliased_symbol(export)
            } else {
                export
            };
            symbols.contains(&Some(export))
        })
    })
}

/// Whether a specifier in the options names this type.
pub fn type_matches_some_specifier(
    types: &TypeServices,
    ty: P<Type>,
    specifiers: &[TypeOrValueSpecifier],
) -> bool {
    specifiers
        .iter()
        .any(|specifier| type_matches_specifier(types.program, &mut types.checker(), ty, specifier))
}

fn type_matches_specifier(
    program: &Program,
    checker: &mut Checker,
    ty: P<Type>,
    specifier: &TypeOrValueSpecifier,
) -> bool {
    if ty.is_union() {
        return ty
            .types()
            .iter()
            .all(|part| type_matches_specifier(program, checker, *part, specifier));
    }
    let alias = ty.alias().and_then(|alias| alias.symbol());
    let matches_name = |matches: &dyn Fn(&str) -> bool| {
        alias.or_else(|| ty.symbol()).is_some_and(|symbol| matches(symbol.name()))
            || intrinsic_name(ty).is_some_and(matches)
    };
    let matches_whole = !is_intrinsic_error_type(ty)
        && match specifier {
            TypeOrValueSpecifier::Name(name) => matches_name(&|it| name.matches(it)),
            TypeOrValueSpecifier::From(from) => {
                matches_name(&|it| from.name().matches(it))
                    && from.matches_source(program, checker, ty.symbol().or(alias), alias)
            }
        };
    if matches_whole {
        return true;
    }
    if ty.is_intersection()
        && ty.types().iter().any(|part| type_matches_specifier(program, checker, *part, specifier))
    {
        return true;
    }
    if let TypeOrValueSpecifier::From(from) = specifier
        && from.include_derived()
    {
        return get_base_types(checker, ty)
            .iter()
            .any(|base| type_matches_specifier(program, checker, *base, specifier));
    }
    false
}

fn get_base_types(checker: &mut Checker, ty: P<Type>) -> Vec<P<Type>> {
    if is_type_parameter(ty) {
        return checker.get_base_constraint_of_type(ty).into_iter().collect();
    }
    if let Some(symbol) = ty.symbol()
        && is_symbol_flag_set(symbol, SymbolFlags::Class | SymbolFlags::Interface)
    {
        let declared = checker.get_declared_type_of_symbol(symbol);
        return checker.get_base_types(declared).to_vec();
    }
    vec![]
}

/// Whether a specifier in the options names this value.
///
/// @param `name` - `getStaticName(node)`, which knows identifiers and string literals.
/// @param `ty` - Type of the value.
pub fn value_matches_some_specifier(
    types: &TypeServices,
    name: Option<&str>,
    specifiers: &[TypeOrValueSpecifier],
    ty: P<Type>,
) -> bool {
    let Some(name) = name.filter(|name| !name.is_empty()) else { return false };
    specifiers.iter().any(|specifier| match specifier {
        TypeOrValueSpecifier::Name(pattern) => pattern.matches(name),
        TypeOrValueSpecifier::From(from) if !from.name().matches(name) => false,
        // Only packages are checked for the place of a value
        TypeOrValueSpecifier::From(Specifier::Package { package, .. }) => {
            let alias = ty.alias().and_then(|alias| alias.symbol());
            let symbol = ty.symbol().or(alias);
            let declarations = symbol.map_or(&[][..], |symbol| symbol.declarations());
            is_declared_in_package(
                types.program,
                &mut types.checker(),
                package,
                &[symbol, alias],
                declarations,
            )
        }
        TypeOrValueSpecifier::From(_) => true,
    })
}

/// Whether every part of a union is an array.
pub fn is_type_array_type_or_union_of_array_types(checker: &Checker, ty: P<Type>) -> bool {
    union_constituents(&ty).iter().all(|part| checker.is_array_type(*part))
}

/// Whether a value of this type can be falsy.
pub fn is_possibly_falsy(checker: &Checker, ty: P<Type>) -> bool {
    union_constituents(&ty)
        .iter()
        .flat_map(|part| intersection_constituents(part).iter())
        // `PossiblyFalsy` holds the literals too, and most of them are truthy
        .filter(|part| !is_truthy_literal(checker, **part))
        .any(|part| part.flags().intersects(TypeFlags::PossiblyFalsy))
}

fn is_truthy_literal(checker: &Checker, ty: P<Type>) -> bool {
    is_true_literal_type(checker, ty) || is_type_literal_type(ty) && !is_falsy_type(checker, ty)
}

/// Whether a value of this type can be truthy.
pub fn is_possibly_truthy(checker: &Checker, ty: P<Type>) -> bool {
    union_constituents(&ty).iter().any(|part| {
        // An intersection such as `"" & { brand: string }` is always falsy
        intersection_constituents(part).iter().all(|part| !is_falsy_type(checker, *part))
    })
}

/// Whether every part of the type is a number.
pub fn is_number_like(ty: P<Type>) -> bool {
    is_like(ty, TypeFlags::NumberLike)
}

/// Whether every part of the type is text.
pub fn is_string_like(ty: P<Type>) -> bool {
    is_like(ty, TypeFlags::StringLike)
}

fn is_like(ty: P<Type>, flags: TypeFlags) -> bool {
    union_constituents(&ty).iter().all(|part| {
        intersection_constituents(part).iter().any(|part| part.flags().intersects(flags))
    })
}

/// `checker.typeToString(type)` as TypeScript 6 writes it.
pub trait TypeText {
    fn type_text(&mut self, ty: P<Type>) -> String;

    /// [`Self::type_text`] with the namespace in front of each name, as in `Shapes.Circle`.
    fn qualified_type_text(&mut self, ty: P<Type>) -> String;
}

impl TypeText for Checker {
    fn type_text(&mut self, ty: P<Type>) -> String {
        as_version_6(self.type_to_string_exported(ty))
    }

    fn qualified_type_text(&mut self, ty: P<Type>) -> String {
        let flags = TypeFormatFlags::AllowUniqueESSymbolType
            | TypeFormatFlags::UseAliasDefinedOutsideCurrentScope
            | TypeFormatFlags::UseFullyQualifiedType;
        as_version_6(self.type_to_string_ex_exported(ty, None, flags, None))
    }
}

/// `symbol.name`, for a message or to compare it with a name in the file.
pub fn symbol_name(symbol: &P<Symbol>) -> Cow<'_, str> {
    from_typescript(symbol.name())
}

/// `symbol.escapedName`. TypeScript puts one more `_` in front of a name that starts with `__`.
pub fn escaped_name(symbol: P<Symbol>) -> String {
    let name = symbol_name(&symbol);
    if let Some(internal) = name.strip_prefix(INTERNAL_SYMBOL_NAME_PREFIX) {
        return format!("__{internal}");
    }
    if name.starts_with("__") { format!("_{name}") } else { name.to_string() }
}

/// Changes the text of a type from version 7 of TypeScript to the one of version 6.
fn as_version_6(text: String) -> String {
    /// Both versions cut a longer text off, and `...` takes its last three places.
    const LONGEST: usize = 320;
    let text = with_parentheses_around_generics(with_literals(text));
    // The changes make a text longer that is cut off already, or one that fits without them
    let mut units = units(&text);
    if units.len() < LONGEST {
        return text;
    }
    units.truncate(LONGEST - 3);
    from_units(units) + "..."
}

/// Changes `Promise<<T>(a: T) => T>` to `Promise<(<T>(a: T) => T)>`.
///
/// Version 6 has the parentheses around a generic function that is the first type argument.
fn with_parentheses_around_generics(mut text: String) -> String {
    // The new parenthesis comes between the two parts, so each place is found once
    let starts = ["<<", "<new <", "<abstract new <"];
    while let Some(start) = starts.iter().find_map(|it| find_in_code(&text, it)) {
        text.insert(start + 1, '(');
        let end = start + 2 + end_of_type(&text[start + 2..]);
        text.insert(end, ')');
    }
    text
}

/// Changes the texts in quotes to the ones of version 6.
///
/// Version 7 copies the constraint of a type parameter from the code. Version 6 writes each text in it again, also
/// the names of properties: `<T extends { 'x-y': 'é' }>` becomes `<T extends { "x-y": "\u00E9" }>`.
/// Everywhere else, version 6 writes half an emoji as it is, and version 7 its number.
fn with_literals(text: String) -> String {
    const KEYWORD: &str = " extends ";
    let mut result = String::new();
    let mut rest = text.as_str();
    while let Some(start) = find_in_code(rest, KEYWORD) {
        let (before, after) = rest.split_at(start + KEYWORD.len());
        let (constraint, after) = after.split_at(end_of_type(after));
        write_halves(before, &mut result);
        // `T extends 'a' ? 1 : 2` is no constraint
        if after.starts_with('?') {
            write_halves(constraint, &mut result);
        } else {
            write_literals(constraint, &mut result);
        }
        rest = after;
    }
    write_halves(rest, &mut result);
    result
}

/// Copies a type with half an emoji for the `\uD800` in a text. The name of a property keeps the number, and so
/// does a template.
fn write_halves(text: &str, result: &mut String) {
    let mut copied = 0;
    if text.contains("\\uD") {
        for (start, _) in code_of(text).filter(|(_, char)| matches!(char, '\'' | '"')) {
            let end = start + length_of_literal(&text[start..]);
            let is_name = text[end..].starts_with([':', '?', '(', '<'])
                // `(typeof Enum)["x-y"]`
                || text[..start].ends_with(")[");
            if !is_name {
                result.push_str(&text[copied..start]);
                result.push_str(&with_halves(&text[start..end]));
                copied = end;
            }
        }
    }
    result.push_str(&text[copied..]);
}

/// Changes `\uD800` in a text to a character that stands for this half of an emoji.
fn with_halves(literal: &str) -> Cow<'_, str> {
    if !literal.contains("\\u") {
        return Cow::Borrowed(literal);
    }
    let mut units = units(literal);
    let mut at = 0;
    while at < units.len() {
        if units[at] == u16::from(b'\\') {
            let half = units.get(at + 2..at + 6).and_then(|digits| {
                let digits = String::from_utf16(digits).ok()?;
                u16::from_str_radix(&digits, 16).ok().filter(|it| (0xD800..0xE000).contains(it))
            });
            if let Some(half) = half.filter(|_| units[at + 1] == u16::from(b'u')) {
                units.splice(at..at + 6, [half]);
            } else {
                at += 1;
            }
        }
        at += 1;
    }
    Cow::Owned(from_units(units))
}

/// Copies a type with `"` around each text, and `\u00E9` for `é`.
fn write_literals(text: &str, result: &mut String) {
    let mut copied = 0;
    for (start, quote) in code_of(text).filter(|(_, char)| matches!(char, '\'' | '"')) {
        let end = start + length_of_literal(&text[start..]);
        result.push_str(&text[copied..=start]);
        result.pop();
        result.push('"');
        let inner = &text[start + 1..end];
        // The text of a long type can end inside
        let inner = inner.strip_suffix(quote).unwrap_or(inner);
        let inner = if quote == '\'' {
            inner.cow_replace("\\'", "'").cow_replace('"', "\\\"").into_owned()
        } else {
            inner.to_string()
        };
        for char in with_halves(&inner).chars() {
            if char.is_ascii() {
                result.push(char);
            } else {
                for unit in units(char.encode_utf8(&mut [0; 4])) {
                    let _ = write!(result, "\\u{unit:04X}");
                }
            }
        }
        result.push('"');
        copied = end;
    }
    result.push_str(&text[copied..]);
}

/// Where a type ends that the text starts with, such as a type argument or a constraint.
fn end_of_type(text: &str) -> usize {
    let mut depth = 0;
    let mut previous = ' ';
    for (index, char) in code_of(text) {
        match char {
            // The `>` of an arrow closes nothing
            '>' if previous == '=' => {}
            '=' if text[index..].starts_with("=>") => {}
            '>' | ')' | ']' | '}' | ',' | '?' | '=' if depth == 0 => return index,
            '<' | '(' | '[' | '{' => depth += 1,
            '>' | ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        previous = char;
    }
    text.len()
}

/// Where a part starts that is not inside of a text in quotes.
fn find_in_code(text: &str, part: &str) -> Option<usize> {
    code_of(text).map(|(index, _)| index).find(|index| text[*index..].starts_with(part))
}

/// The characters of a type outside of texts in quotes, with their places. A text counts as its first quote, and
/// so does the part of a template after a `${…}`.
fn code_of(text: &str) -> impl Iterator<Item = (usize, char)> + '_ {
    // Braces that are open, with `$` for `${`
    let mut open = vec![];
    let mut next = 0;
    std::iter::from_fn(move || {
        let index = next;
        let mut char = text[index..].chars().next()?;
        if char == '{' {
            open.push('{');
        } else if char == '}' && open.pop() == Some('$') {
            char = '`';
        }
        next += match char {
            '\'' | '"' => length_of_literal(&text[index..]),
            '`' => length_of_template(&text[index..], &mut open),
            _ => char.len_utf8(),
        };
        Some((index, char))
    })
}

/// Length of the text in quotes that a text starts with, in bytes.
fn length_of_literal(text: &str) -> usize {
    let quote = text.chars().next();
    let mut is_escaped = false;
    for (index, char) in text.char_indices().skip(1) {
        if Some(char) == quote && !is_escaped {
            return index + 1;
        }
        is_escaped = char == '\\' && !is_escaped;
    }
    text.len()
}

/// Length of a template, or of a part of it, up to its end or to the next `${`.
///
/// @param `open` - Gets a `$` if it is `${`.
fn length_of_template(text: &str, open: &mut Vec<char>) -> usize {
    let mut is_escaped = false;
    for (index, char) in text.char_indices().skip(1) {
        if char == '`' && !is_escaped {
            return index + 1;
        }
        if !is_escaped && text[index..].starts_with("${") {
            open.push('$');
            return index + 2;
        }
        is_escaped = char == '\\' && !is_escaped;
    }
    text.len()
}

/// Whether the type is `Readonly<Error>`.
pub fn is_readonly_error_like(program: &Program, checker: &mut Checker, ty: P<Type>) -> bool {
    is_builtin_symbol_like_recurser(checker, ty, &mut |checker, part| {
        let Some(alias) = part.alias() else { return Some(false) };
        let [argument, ..] = alias.type_arguments() else { return Some(false) };
        let is_readonly = alias.symbol().is_some_and(|symbol| symbol.name() == "Readonly");
        (is_symbol_from_default_library(program, alias.symbol())
            && is_readonly
            && (is_error_like(program, checker, *argument)
                || is_readonly_error_like(program, checker, *argument)))
        .then_some(true)
    })
}

pub fn is_error_like(program: &Program, checker: &mut Checker, ty: P<Type>) -> bool {
    is_builtin_symbol_like(program, checker, ty, &["Error"])
}

/// Whether the type is, extends or is made of the named types. `any` and `unknown` are other types.
///
/// @param `match_any_instead` - Whether one matching part is enough.
pub fn contains_all_types_by_name(
    checker: &mut Checker,
    ty: P<Type>,
    names: &[&str],
    match_any_instead: bool,
) -> bool {
    let ty = if is_type_reference(ty) { ty.target().unwrap_or(ty) } else { ty };
    if ty.symbol().is_some_and(|symbol| names.contains(&symbol.name())) {
        return true;
    }
    let is_composed = ty.is_union() || ty.is_intersection();
    let parts = if is_composed {
        ty.types()
    } else if ty.object_flags().intersects(ObjectFlags::ClassOrInterface) {
        checker.get_base_types(ty)
    } else {
        return false;
    };
    let mut matches =
        |part: &P<Type>| contains_all_types_by_name(checker, *part, names, match_any_instead);
    if match_any_instead {
        parts.iter().any(matches)
    } else {
        // A type that extends nothing does not match
        (is_composed || !parts.is_empty()) && parts.iter().all(&mut matches)
    }
}

/// Whether the type is a branded literal, such as `'a' & { __brand: 'id' }`, or a union of those.
pub fn is_type_branded_literal_like(checker: &mut Checker, ty: P<Type>) -> bool {
    union_constituents(&ty).iter().all(|part| {
        if !part.is_intersection() {
            return false;
        }
        let (mut had_object, mut had_primitive) = (false, false);
        for constituent in part.types() {
            if is_object_type(*constituent)
                && call_signatures(checker, *constituent).is_empty()
                && construct_signatures(checker, *constituent).is_empty()
            {
                had_object = true;
            } else if constituent.flags().intersects(
                TypeFlags::StringLiteral
                    | TypeFlags::NumberLiteral
                    | TypeFlags::BigIntLiteral
                    | TypeFlags::BigInt
                    | TypeFlags::Number
                    | TypeFlags::String
                    | TypeFlags::TemplateLiteral,
            ) {
                had_primitive = true;
            } else {
                return false;
            }
        }
        had_object && had_primitive
    })
}

/// Whether a specifier names the alias that the type was written with.
///
/// [`super::type_readonly::is_type_readonly`] asks this before it looks at the type itself.
pub fn alias_matches_some_specifier(
    types: &TypeServices,
    ty: P<Type>,
    specifiers: &[TypeOrValueSpecifier],
) -> bool {
    let Some(alias) = ty.alias().and_then(|alias| alias.symbol()) else { return false };
    specifiers.iter().any(|specifier| match specifier {
        TypeOrValueSpecifier::Name(name) => name.matches(alias.name()),
        TypeOrValueSpecifier::From(from) => {
            from.name().matches(alias.name())
                && from.matches_source(
                    types.program,
                    &mut types.checker(),
                    Some(alias),
                    Some(alias),
                )
        }
    })
}

#[cfg(test)]
mod test {
    use super::{as_version_6, from_units};

    /// Expected texts are what `checker.typeToString` of TypeScript 6 gives. No recorded case can
    /// hold them, because Rust has no text with half an emoji.
    #[test]
    fn a_literal_holds_half_an_emoji_and_a_name_its_number() {
        let half = from_units([0xD800]);
        let cases = [
            (r#"{ a: "b\uD800"; }"#, format!(r#"{{ a: "b{half}"; }}"#)),
            (r#"{ "a\uD800": 1; }"#, r#"{ "a\uD800": 1; }"#.to_string()),
            (r#"(typeof E)["a\uD800"]"#, r#"(typeof E)["a\uD800"]"#.to_string()),
            (r#""a\\uD800""#, r#""a\\uD800""#.to_string()),
            (r#"`a${string}\uD800`"#, r#"`a${string}\uD800`"#.to_string()),
            // A constraint, and a type that only looks like one
            (
                r#"<T extends { 'n\ud800': '\ud800' }>(a: T) => T"#,
                r#"<T extends { "n\uD800": "\uD800" }>(a: T) => T"#.to_string(),
            ),
            (
                r#"<T>(a: T extends "\uD800" ? 1 : 2) => T"#,
                format!(r#"<T>(a: T extends "{half}" ? 1 : 2) => T"#),
            ),
        ];
        for (text, wanted) in cases {
            assert_eq!(as_version_6(text.to_string()), wanted);
        }
    }
}
