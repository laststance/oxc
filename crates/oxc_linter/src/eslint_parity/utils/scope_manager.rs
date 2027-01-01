//! The scopes, variables and references that ESLint rules see.
//!
//! JavaScript files get what `eslint-scope` builds, TypeScript files get what
//! `@typescript-eslint/scope-manager` builds. `oxc_semantic` resolves names the way a runtime does,
//! so it differs in ways that rules can observe:
//!
//! - A class name is two variables, one outside of the class and one inside.
//! - A default value adds one more write reference to the same identifier.
//! - Every function that is not an arrow function has an `arguments` variable.
//! - A reference in a parameter cannot see a variable of the function body.
//! - A function in a block stays in that block, also in sloppy mode.
//!
//! Building it walks the whole program, so a rule creates it once per file, and only after it found
//! something to check.

use std::{borrow::Cow, cell::OnceCell};

use javascript_globals::GLOBALS;
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::*};
use oxc_ast_visit::{Visit, walk};
use oxc_index::{IndexVec, define_index_type, index_vec};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::{identifier::is_identifier_name, scope::ScopeFlags};

use crate::{
    config::{GlobalValue, OxlintSettings},
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            comments::directive,
            estree_nodes::{estree_span, is_commonjs, is_module},
            js_text::js_text,
            ts_lib::{LibGlobals, globals_of},
        },
    },
};

define_index_type! {
    pub struct ScopeIndex = u32;
}
define_index_type! {
    pub struct VariableIndex = u32;
}
define_index_type! {
    pub struct ReferenceIndex = u32;
}

/// ESLint calls this `scope.type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    Global,
    Module,
    Function,
    FunctionExpressionName,
    Class,
    ClassFieldInitializer,
    ClassStaticBlock,
    Block,
    Catch,
    For,
    Switch,
    With,
    // Only TypeScript files have the kinds below
    Type,
    FunctionType,
    ConditionalType,
    MappedType,
    TsEnum,
    TsModule,
}

impl ScopeKind {
    /// Whether `var` declarations stop here.
    fn is_variable_scope(self) -> bool {
        matches!(
            self,
            Self::Global
                | Self::Module
                | Self::Function
                | Self::ClassFieldInitializer
                | Self::ClassStaticBlock
                | Self::TsModule
        )
    }

    /// Whether code inside is strict without any directive.
    fn is_always_strict(self) -> bool {
        matches!(
            self,
            Self::Module
                | Self::Class
                | Self::ClassFieldInitializer
                | Self::ClassStaticBlock
                | Self::Type
                | Self::FunctionType
                | Self::ConditionalType
                | Self::MappedType
                | Self::TsEnum
                | Self::TsModule
        )
    }
}

#[derive(Debug)]
#[expect(clippy::struct_field_names, reason = "ESLint has these names")]
pub struct Scope<'a> {
    pub kind: ScopeKind,
    /// Node that opens the scope, which ESLint calls `scope.block`.
    pub block: NodeId,
    pub upper: Option<ScopeIndex>,
    pub child_scopes: Vec<ScopeIndex>,
    /// Closest scope that holds `var` declarations.
    pub variable_scope: ScopeIndex,
    pub is_strict: bool,
    pub variables: Vec<VariableIndex>,
    /// References written directly in this scope.
    pub references: Vec<ReferenceIndex>,
    /// References that no variable in this scope resolves.
    pub through: Vec<ReferenceIndex>,
    set: FxHashMap<&'a str, VariableIndex>,
    /// Where the body of a function starts, zero for other scopes.
    pub body_start: u32,
    left: Vec<ReferenceIndex>,
}

#[derive(Debug)]
pub struct Variable<'a> {
    pub name: &'a str,
    pub scope: ScopeIndex,
    /// Empty for globals that only the config declares, and for `arguments`.
    pub defs: Vec<Definition>,
    pub identifiers: Vec<Identifier<'a>>,
    pub references: Vec<ReferenceIndex>,
    /// Set for globals from the config, an environment, or a `/* global */` comment.
    pub global: Option<GlobalValue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefinitionKind {
    Variable,
    FunctionName,
    ClassName,
    Parameter,
    CatchClause,
    ImportBinding,
    Type,
    TsEnumName,
    TsEnumMember,
    TsModuleName,
}

#[derive(Debug, Clone, Copy)]
pub struct Definition {
    pub kind: DefinitionKind,
    pub name: Span,
    /// The declarator, function, class, catch clause or import specifier.
    pub node: NodeId,
}

#[derive(Debug, Clone, Copy)]
pub struct Identifier<'a> {
    pub name: &'a str,
    pub span: Span,
    pub node: NodeId,
}

#[derive(Debug)]
pub struct Reference<'a> {
    pub identifier: Identifier<'a>,
    pub from: ScopeIndex,
    pub is_read: bool,
    pub is_write: bool,
    /// Whether this write is the first value of a declaration.
    pub is_init: bool,
    /// The expression that gets assigned, without parentheses.
    pub write_expr: Option<NodeId>,
    pub resolved: Option<VariableIndex>,
    space: Space,
}

impl Reference<'_> {
    /// `isTypeReference` of the TypeScript scope manager. `export { x }` is one too.
    pub fn is_type_reference(&self) -> bool {
        self.space != Space::Value
    }

    /// `isValueReference` of the TypeScript scope manager.
    pub fn is_value_reference(&self) -> bool {
        matches!(self.space, Space::Value | Space::Both)
    }
}

/// TypeScript keeps names of types and names of values apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Space {
    Value,
    Type,
    /// `export { x }` can mean a type or a value.
    Both,
    /// `N` in the type `N.T`.
    TypeQualifier,
}

#[derive(Debug)]
pub struct ScopeManager<'a> {
    pub scopes: IndexVec<ScopeIndex, Scope<'a>>,
    pub variables: IndexVec<VariableIndex, Variable<'a>>,
    pub references: IndexVec<ReferenceIndex, Reference<'a>>,
    scopes_of_node: FxHashMap<NodeId, SmallVec<ScopeIndex, 2>>,
    /// The innermost scope around each node, once a rule asked for one.
    scope_around: OnceCell<IndexVec<NodeId, Option<ScopeIndex>>>,
    variables_of_node: FxHashMap<NodeId, Vec<VariableIndex>>,
    /// Globals from `/* global */` comments.
    inline_globals: FxHashMap<&'a str, GlobalValue>,
    /// What the option `parserOptions.lib` declares, if the config has it.
    lib: Option<LibGlobals>,
}

impl<'a> ScopeManager<'a> {
    pub const GLOBAL: ScopeIndex = ScopeIndex::from_usize(0);

    pub fn new(ctx: &LintContext<'a>) -> Self {
        let program = ctx.nodes().program();
        let (jsx_factory, jsx_fragment) =
            if ctx.source_type().is_typescript() && ctx.source_type().is_jsx() {
                jsx_pragmas(program, ctx)
            } else {
                (None, None)
            };
        let mut builder = Builder {
            manager: Self {
                scopes: IndexVec::new(),
                variables: IndexVec::new(),
                references: IndexVec::new(),
                scopes_of_node: FxHashMap::default(),
                scope_around: OnceCell::new(),
                variables_of_node: FxHashMap::default(),
                inline_globals: inline_globals(ctx),
                lib: language_option(ctx, "/parserOptions/lib")
                    .and_then(|option| option.as_array())
                    .map(|option| globals_of(option)),
            },
            allocator: ctx.allocator(),
            current: Self::GLOBAL,
            infer_scope: None,
            is_typescript: ctx.source_type().is_typescript(),
            is_module: is_module(ctx),
            // typescript-eslint knows no CommonJS and reads such a file as a script
            has_program_function: ctx.source_type().is_commonjs()
                && (!ctx.source_type().is_typescript() || has_global_return(ctx)),
            has_block_scopes: ctx.source_type().is_typescript() || ecma_version(ctx) >= 2015,
            has_strict_mode: has_strict_mode(ctx),
            jsx_factory,
            jsx_fragment,
        };
        builder.build(program);
        let mut manager = builder.manager;
        // Only TypeScript code has names with a type annotation
        if ctx.source_type().is_typescript() {
            manager.widen_annotated_names(ctx);
        }
        manager.add_configured_globals(ctx);
        manager
    }

    /// Makes the span of each declared name reach to the end of its type annotation, as in ESTree.
    fn widen_annotated_names(&mut self, ctx: &LintContext<'a>) {
        let widen = |identifier: &mut Identifier<'a>| {
            let node = ctx.nodes().get_node(identifier.node);
            if matches!(node.kind(), AstKind::BindingIdentifier(_)) {
                identifier.span = estree_span(ctx, node);
            }
        };
        for variable in &mut self.variables {
            // An enum member with a string name has a definition without an identifier
            for identifier in &mut variable.identifiers {
                let definition = variable
                    .defs
                    .iter_mut()
                    .find(|definition| definition.name.start == identifier.span.start);
                widen(identifier);
                if let Some(definition) = definition {
                    definition.name = identifier.span;
                }
            }
        }
        // `let a: string = b` also writes to `a`, and that reference is the same node
        for reference in &mut self.references {
            widen(&mut reference.identifier);
        }
    }

    pub fn global_scope(&self) -> &Scope<'a> {
        &self.scopes[Self::GLOBAL]
    }

    /// Innermost scope around a node, which ESLint calls `sourceCode.getScope(node)`.
    ///
    /// A node that opens a scope counts as inside of it. The program itself is the exception, there
    /// this is the global scope and never the module scope.
    pub fn scope_of(&self, node: NodeId, ctx: &LintContext<'a>) -> ScopeIndex {
        let nodes = ctx.nodes();
        if node == nodes.program().node_id() {
            return Self::GLOBAL;
        }
        let scope_around = self.scope_around.get_or_init(|| {
            let mut scopes = index_vec![None; nodes.len()];
            for (node, own) in &self.scopes_of_node {
                scopes[*node] = own.last().copied();
            }
            // A parent comes before its children, so it has its answer already
            for (node, _) in nodes.iter_enumerated() {
                if scopes[node].is_none() {
                    scopes[node] = scopes[nodes.parent_id(node)];
                }
            }
            scopes
        });
        scope_around[node].unwrap_or(Self::GLOBAL)
    }

    /// Outermost scope that a node opens, which ESLint calls `scopeManager.acquire(node)`.
    ///
    /// For a function expression with a name, this is the scope that only holds the name.
    pub fn acquire(&self, node: NodeId) -> Option<ScopeIndex> {
        self.scopes_of_node.get(&node)?.first().copied()
    }

    /// Every node that opens scopes, with those scopes from the outside in.
    pub fn nodes_with_scopes(&self) -> impl Iterator<Item = (NodeId, &[ScopeIndex])> {
        self.scopes_of_node.iter().map(|(node, scopes)| (*node, scopes.as_slice()))
    }

    /// Variables that a node declares, in source order.
    pub fn declared_variables(&self, node: NodeId) -> &[VariableIndex] {
        self.variables_of_node.get(&node).map_or(&[], Vec::as_slice)
    }

    /// Variable that exactly this scope holds, which ESLint calls `scope.set.get(name)`.
    ///
    /// Globals that the config declares are only there if the file mentions them.
    pub fn variable_in(&self, scope: ScopeIndex, name: &str) -> Option<VariableIndex> {
        self.scopes[scope].set.get(name).copied()
    }

    /// Variable that a name means in a scope, which ESLint calls `astUtils.getVariableByName`.
    pub fn variable_by_name(&self, scope: ScopeIndex, name: &str) -> Option<VariableIndex> {
        let mut scope = Some(scope);
        while let Some(current) = scope {
            if let Some(variable) = self.variable_in(current, name) {
                return Some(variable);
            }
            scope = self.scopes[current].upper;
        }
        None
    }

    /// Setting of a global that is not declared in the code.
    ///
    /// The order is the one ESLint uses: comment, `globals`, then environments.
    pub fn configured_global(&self, name: &str, ctx: &LintContext<'a>) -> Option<GlobalValue> {
        let value = self
            .inline_globals
            .get(name)
            .or_else(|| ctx.globals().get(name))
            .copied()
            .or_else(|| environment_global(name, ctx))?;
        (value != GlobalValue::Off).then_some(value)
    }

    /// Setting of a global from `globals` and environments, without `/* global */` comments.
    pub fn config_global(name: &str, ctx: &LintContext<'a>) -> Option<GlobalValue> {
        let value = ctx.globals().get(name).copied().or_else(|| environment_global(name, ctx))?;
        (value != GlobalValue::Off).then_some(value)
    }

    /// Whether `lib.d.ts` of TypeScript declares the name, as a value and as a type.
    pub fn lib_global(&self, name: &str) -> Option<(bool, bool)> {
        if let Some(lib) = &self.lib {
            lib.get(name).copied()
        } else if TS_LIB_VALUES.binary_search(&name).is_ok() {
            Some((true, true))
        } else {
            TS_LIB_TYPES.binary_search(&name).is_ok().then_some((false, true))
        }
    }

    /// Whether the global scope has a variable that is not declared in the code.
    pub fn has_undeclared_global(&self, name: &str, ctx: &LintContext<'a>) -> bool {
        self.configured_global(name, ctx).is_some()
            || (ctx.source_type().is_typescript() && self.lib_global(name).is_some())
    }

    /// Resolves references to globals that the code does not declare.
    fn add_configured_globals(&mut self, ctx: &LintContext<'a>) {
        let is_typescript = ctx.source_type().is_typescript();
        // typescript-eslint declares each name of its `lib` as a read-only global, whatever
        // `ecmaVersion` says. The config can still make it writable.
        // `var Object` at the top of a script is still the built-in global
        for variable in self.scopes[Self::GLOBAL].variables.clone() {
            let name = self.variables[variable].name;
            self.variables[variable].global = self.configured_global(name, ctx).or_else(|| {
                let lib = self.lib_global(name).filter(|_| is_typescript);
                lib.map(|_| GlobalValue::Readonly)
            });
        }
        for reference in std::mem::take(&mut self.scopes[Self::GLOBAL].through) {
            let name = self.references[reference].identifier.name;
            let global = self.configured_global(name, ctx);
            if global.is_none() {
                self.scopes[Self::GLOBAL].through.push(reference);
                continue;
            }
            let variable = self.variable(Self::GLOBAL, name);
            self.variables[variable].global = global;
            self.references[reference].resolved = Some(variable);
            self.variables[variable].references.push(reference);
        }
    }

    /// Finds or creates a variable in a scope.
    fn variable(&mut self, scope: ScopeIndex, name: &'a str) -> VariableIndex {
        if let Some(variable) = self.variable_in(scope, name) {
            return variable;
        }
        let variable = self.variables.push(Variable {
            name,
            scope,
            defs: Vec::new(),
            identifiers: Vec::new(),
            references: Vec::new(),
            global: None,
        });
        self.scopes[scope].set.insert(name, variable);
        self.scopes[scope].variables.push(variable);
        variable
    }

    fn define(
        &mut self,
        scope: ScopeIndex,
        identifier: Identifier<'a>,
        kind: DefinitionKind,
        node: NodeId,
        parent: Option<NodeId>,
    ) {
        let variable = self.variable(scope, identifier.name);
        for owner in std::iter::once(node).chain(parent) {
            let declared = self.variables_of_node.entry(owner).or_default();
            if !declared.contains(&variable) {
                declared.push(variable);
            }
        }
        let variable = &mut self.variables[variable];
        variable.defs.push(Definition { kind, name: identifier.span, node });
        // A string can name an enum member, and then there is no identifier
        variable.identifiers.push(identifier);
    }

    /// Whether a variable of this scope can be what the reference means.
    fn resolve(
        &mut self,
        scope: ScopeIndex,
        reference: ReferenceIndex,
        is_typescript: bool,
    ) -> Option<VariableIndex> {
        let name = self.references[reference].identifier.name;
        // typescript-eslint has the names of `lib.d.ts` in the global scope before it reads the code. A
        // declaration there adds to such a variable, and `var Partial` does not make it a value.
        let lib = (is_typescript && scope == Self::GLOBAL).then(|| self.lib_global(name)).flatten();
        let index = match lib {
            Some(_) => self.variable(scope, name),
            None => self.variable_in(scope, name)?,
        };
        let reference = &self.references[reference];
        let variable = &self.variables[index];
        let body_start = self.scopes[scope].body_start;
        // A parameter cannot use a variable of the function body
        if reference.identifier.span.start < body_start
            && variable.defs.iter().all(|def| def.name.start >= body_start)
        {
            return None;
        }
        // `arguments` has no definition, and fits every reference
        let has = |matches: fn(DefinitionKind) -> bool| {
            variable.defs.is_empty() || variable.defs.iter().any(|def| matches(def.kind))
        };
        let is_type = |kind| {
            use DefinitionKind::{
                ClassName, ImportBinding, TsEnumMember, TsEnumName, TsModuleName, Type,
            };
            matches!(
                kind,
                ClassName | ImportBinding | TsEnumMember | TsEnumName | TsModuleName | Type
            )
        };
        let fits = match (reference.space, lib) {
            (Space::TypeQualifier, _) => has(|kind| {
                use DefinitionKind::{ImportBinding, TsEnumName, TsModuleName};
                matches!(kind, ImportBinding | TsEnumName | TsModuleName)
            }),
            (Space::Value, Some((is_value, _))) => is_value,
            (_, Some(_)) | (Space::Both, None) => true,
            (Space::Value, None) => has(|kind| kind != DefinitionKind::Type),
            (Space::Type, None) => has(is_type),
        };
        fits.then_some(index)
    }
}

/// The names that JSX stands for in this file, as `@typescript-eslint/parser` picks them: `React`,
/// unless `parserOptions`, a `@jsx` comment or the automatic runtime says otherwise.
fn jsx_pragmas(program: &Program, ctx: &LintContext) -> (Option<String>, Option<String>) {
    // Only block comments before the first token count
    let code_start = program
        .directives
        .first()
        .map(|directive| directive.span.start)
        .into_iter()
        .chain(program.body.first().map(|statement| statement.span().start))
        .min()
        .unwrap_or(u32::MAX);
    let (mut factory, mut fragment, mut import_source, mut runtime) = (None, None, None, None);
    for comment in ctx.comments() {
        if !comment.is_block() || comment.span.end > code_start {
            continue;
        }
        let mut rest = ctx.source_range(comment.span);
        while let Some(at) = rest.find('@') {
            rest = &rest[at + 1..];
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let (tag, after) = rest.split_at(end);
            if tag.is_empty() {
                continue;
            }
            // The value can stand on the next line, the rest of its line goes with it
            let after = after.trim_start();
            let line_end = after.find(['\n', '\r']).unwrap_or(after.len());
            let value = after[..line_end].split_whitespace().next();
            rest = &after[line_end..];
            match tag {
                _ if tag.eq_ignore_ascii_case("jsx") => factory = factory.or(value),
                _ if tag.eq_ignore_ascii_case("jsxfrag") => fragment = fragment.or(value),
                _ if tag.eq_ignore_ascii_case("jsximportsource") => import_source = value,
                _ if tag.eq_ignore_ascii_case("jsxruntime") => runtime = value,
                _ => {}
            }
        }
    }
    let is_classic = runtime == Some("classic");
    if !is_classic && (runtime == Some("automatic") || import_source.is_some()) {
        return (None, None);
    }
    let option =
        |path| language_option(ctx, path).map(|value| value.as_str().map(ToString::to_string));
    // `None` inside stands for the automatic runtime
    let factory_option =
        option("/parserOptions/jsxPragma").unwrap_or_else(|| Some("React".to_string()));
    let fragment_option = option("/parserOptions/jsxFragmentName").flatten();
    if factory_option.is_none() && !is_classic {
        return (None, fragment_option);
    }
    // The first part of a name such as `preact.h`
    let root = |name: Option<&str>| {
        let name = name?;
        let is_name = name.split('.').all(is_identifier_name);
        is_name.then(|| name.split('.').next()).flatten().map(ToString::to_string)
    };
    let factory = root(factory).or(factory_option).unwrap_or_else(|| "React".to_string());
    (Some(factory), root(fragment).or(fragment_option))
}

/// Globals from the `lib.d.ts` files of TypeScript that are both a value and a type.
///
/// `@typescript-eslint/scope-manager` declares them in every file, whatever the config says. The
/// list is sorted.
#[rustfmt::skip]
const TS_LIB_VALUES: [&str; 48] = [
    "AggregateError", "Array", "ArrayBuffer", "AsyncDisposableStack", "Atomics", "BigInt",
    "BigInt64Array", "BigUint64Array", "Boolean", "DataView", "Date", "DisposableStack",
    "Error", "EvalError", "FinalizationRegistry", "Float16Array", "Float32Array",
    "Float64Array", "Function", "Int16Array", "Int32Array", "Int8Array", "Intl", "Iterator",
    "JSON", "Map", "Math", "Number", "Object", "RangeError", "ReferenceError", "Reflect",
    "RegExp", "Set", "SharedArrayBuffer", "String", "SuppressedError", "SyntaxError",
    "Temporal", "TypeError", "URIError", "Uint16Array", "Uint32Array", "Uint8Array",
    "Uint8ClampedArray", "WeakMap", "WeakRef", "WeakSet",
];

/// Same for names that it knows as a type only. `Promise` and `Symbol` are among them.
#[rustfmt::skip]
const TS_LIB_TYPES: [&str; 148] = [
    "AbstractModuleSource", "AggregateErrorConstructor", "ArrayBufferConstructor",
    "ArrayBufferLike", "ArrayBufferTypes", "ArrayBufferView", "ArrayConstructor",
    "ArrayIterator", "ArrayLike", "AsyncDisposable", "AsyncDisposableStackConstructor",
    "AsyncGenerator", "AsyncGeneratorFunction", "AsyncGeneratorFunctionConstructor",
    "AsyncIterable", "AsyncIterableIterator", "AsyncIterator", "AsyncIteratorObject",
    "Awaited", "BigInt64ArrayConstructor", "BigIntConstructor",
    "BigIntToLocaleStringOptions", "BigUint64ArrayConstructor", "BooleanConstructor",
    "BuiltinIteratorReturn", "CallableFunction", "Capitalize",
    "ClassAccessorDecoratorContext", "ClassAccessorDecoratorResult",
    "ClassAccessorDecoratorTarget", "ClassDecorator", "ClassDecoratorContext",
    "ClassFieldDecoratorContext", "ClassGetterDecoratorContext",
    "ClassMemberDecoratorContext", "ClassMethodDecoratorContext",
    "ClassSetterDecoratorContext", "ConcatArray", "ConstructorParameters",
    "DataViewConstructor", "DateConstructor", "DecoratorContext", "DecoratorMetadata",
    "DecoratorMetadataObject", "Disposable", "DisposableStackConstructor",
    "ErrorConstructor", "ErrorOptions", "EvalErrorConstructor", "Exclude", "Extract",
    "FinalizationRegistryConstructor", "FlatArray", "Float16ArrayConstructor",
    "Float32ArrayConstructor", "Float64ArrayConstructor", "FunctionConstructor",
    "Generator", "GeneratorFunction", "GeneratorFunctionConstructor", "IArguments",
    "ImportAssertions", "ImportAttributes", "ImportCallOptions", "ImportMeta",
    "InstanceType", "Int16ArrayConstructor", "Int32ArrayConstructor",
    "Int8ArrayConstructor", "Iterable", "IterableIterator", "IteratorConstructor",
    "IteratorObject", "IteratorResult", "IteratorReturnResult", "IteratorYieldResult",
    "Lowercase", "MapConstructor", "MapIterator", "MethodDecorator", "NewableFunction",
    "NoInfer", "NonNullable", "NumberConstructor", "ObjectConstructor", "Omit",
    "OmitThisParameter", "ParameterDecorator", "Parameters", "Partial", "Pick", "Promise",
    "PromiseConstructor", "PromiseConstructorLike", "PromiseFulfilledResult", "PromiseLike",
    "PromiseRejectedResult", "PromiseSettledResult", "PromiseWithResolvers",
    "PropertyDecorator", "PropertyDescriptor", "PropertyDescriptorMap", "PropertyKey",
    "ProxyConstructor", "ProxyHandler", "RangeErrorConstructor", "RawJSON", "Readonly",
    "ReadonlyArray", "ReadonlyMap", "ReadonlySet", "ReadonlySetLike", "Record",
    "ReferenceErrorConstructor", "RegExpConstructor", "RegExpExecArray",
    "RegExpIndicesArray", "RegExpMatchArray", "RegExpStringIterator", "Required",
    "ReturnType", "SetConstructor", "SetIterator", "SharedArrayBufferConstructor",
    "StringConstructor", "StringIterator", "SuppressedErrorConstructor", "Symbol",
    "SymbolConstructor", "SyntaxErrorConstructor", "TemplateStringsArray",
    "ThisParameterType", "ThisType", "TypeErrorConstructor", "TypedPropertyDescriptor",
    "URIErrorConstructor", "Uint16ArrayConstructor", "Uint32ArrayConstructor",
    "Uint8ArrayConstructor", "Uint8ClampedArrayConstructor", "Uncapitalize", "Uppercase",
    "WeakKey", "WeakKeyTypes", "WeakMapConstructor", "WeakRefConstructor",
    "WeakSetConstructor", "const",
];

/// Reads an option from `languageOptions` of an ESLint config.
///
/// Oxlint has no such options, so the comparison with the original passes them in `settings`.
///
/// @param `path` - Path below `languageOptions`, such as `/ecmaVersion`.
pub fn language_option<'c>(ctx: &'c LintContext, path: &str) -> Option<&'c serde_json::Value> {
    language_option_of(ctx.settings(), path)
}

fn language_option_of<'c>(
    settings: &'c OxlintSettings,
    path: &str,
) -> Option<&'c serde_json::Value> {
    settings.json.as_ref()?.get("languageOptions")?.pointer(path)
}

/// Whether the config lets a script use `return`, which puts it in a function scope.
fn has_global_return(ctx: &LintContext) -> bool {
    language_option(ctx, "/parserOptions/ecmaFeatures/globalReturn")
        .is_some_and(|value| value == true)
}

/// Year of the ECMAScript version that a config asks for with `languageOptions.ecmaVersion`.
///
/// ES3 and ES5 keep their numbers. Without the option, this is the version that ESLint uses by
/// default.
pub fn ecma_version(ctx: &LintContext) -> u64 {
    ecma_version_of(ctx.settings())
}

/// ECMAScript version that ESLint reads a JavaScript file with. Babel always reads the newest one.
pub fn parsed_ecma_version(settings: &OxlintSettings) -> u64 {
    let parser = language_option_of(settings, "/parser").and_then(serde_json::Value::as_str);
    if parser.is_some_and(|name| name.contains("babel")) { 2026 } else { ecma_version_of(settings) }
}

fn ecma_version_of(settings: &OxlintSettings) -> u64 {
    let version = language_option_of(settings, "/ecmaVersion").and_then(serde_json::Value::as_u64);
    match version {
        Some(version @ 6..2015) => version + 2009,
        Some(version) => version,
        None => 2026,
    }
}

/// Whether the language of the file knows `"use strict"`. ES3 does not, and TypeScript always does.
pub fn has_strict_mode(ctx: &LintContext) -> bool {
    ctx.source_type().is_typescript() || ecma_version(ctx) >= 5
}

/// ECMAScript version that added a global. This is the list in `eslint/conf/globals.js`.
///
/// `javascript_globals` leaves out names such as `toString`, and has no list for ES5.
fn builtin_since(name: &str) -> Option<u64> {
    Some(match name {
        "Array"
        | "Boolean"
        | "constructor"
        | "Date"
        | "decodeURI"
        | "decodeURIComponent"
        | "encodeURI"
        | "encodeURIComponent"
        | "Error"
        | "escape"
        | "eval"
        | "EvalError"
        | "Function"
        | "hasOwnProperty"
        | "Infinity"
        | "isFinite"
        | "isNaN"
        | "isPrototypeOf"
        | "Math"
        | "NaN"
        | "Number"
        | "Object"
        | "parseFloat"
        | "parseInt"
        | "propertyIsEnumerable"
        | "RangeError"
        | "ReferenceError"
        | "RegExp"
        | "String"
        | "SyntaxError"
        | "toLocaleString"
        | "toString"
        | "TypeError"
        | "undefined"
        | "unescape"
        | "URIError"
        | "valueOf" => 3,
        "JSON" => 5,
        "ArrayBuffer" | "DataView" | "Float32Array" | "Float64Array" | "Int16Array"
        | "Int32Array" | "Int8Array" | "Intl" | "Map" | "Promise" | "Proxy" | "Reflect" | "Set"
        | "Symbol" | "Uint16Array" | "Uint32Array" | "Uint8Array" | "Uint8ClampedArray"
        | "WeakMap" | "WeakSet" => 2015,
        "Atomics" | "SharedArrayBuffer" => 2017,
        "BigInt" | "BigInt64Array" | "BigUint64Array" | "globalThis" => 2020,
        "AggregateError" | "FinalizationRegistry" | "WeakRef" => 2021,
        "Float16Array" | "Iterator" => 2025,
        "AsyncDisposableStack" | "DisposableStack" | "SuppressedError" | "Temporal" => 2026,
        _ => return None,
    })
}

/// Reads a global that an environment or the file type provides.
fn environment_global(name: &str, ctx: &LintContext) -> Option<GlobalValue> {
    if let Some(since) = builtin_since(name)
        && since <= ecma_version(ctx)
    {
        return Some(GlobalValue::Readonly);
    }
    // A script with `globalReturn` runs as CommonJS too, but it does not get these names. Nor does a
    // `.cts` file, which ESLint reads as a module
    if is_commonjs(ctx) && !has_global_return(ctx) {
        match name {
            "exports" => return Some(GlobalValue::Writable),
            "global" | "module" | "require" => return Some(GlobalValue::Readonly),
            _ => {}
        }
    }
    ctx.env()
        .iter()
        // Oxlint turns on this environment by default. The list above replaces it.
        .filter(|env| *env != "builtin")
        .find_map(|env| GLOBALS.get(env)?.get(name))
        .map(|value| (*value).into())
}

/// Collects `/* global a, b:writable */` comments.
fn inline_globals<'a>(ctx: &LintContext<'a>) -> FxHashMap<&'a str, GlobalValue> {
    let mut globals = FxHashMap::default();
    for comment in ctx.comments().iter().filter(|comment| comment.is_block()) {
        globals.extend(global_directive(ctx.source_range(comment.content_span())));
    }
    globals
}

/// Names and values that one `/* global */` comment declares, in the order it lists them.
///
/// Other comments give nothing. `no-redeclare` also calls it, to point at the comment.
///
/// @param `text` - The comment without `/*` and `*/`.
pub fn global_directive(text: &str) -> Vec<(&str, GlobalValue)> {
    let Some((_, list)) = directive(text, |label| matches!(label, "global" | "globals")) else {
        return vec![];
    };
    let mut words: Vec<(&str, Option<&str>)> = Vec::new();
    for entry in list.split(',') {
        let first = words.len();
        for word in entry.split(is_whitespace) {
            // Spaces can surround the colon, so `a : true` arrives as three words
            match words[first..].last_mut() {
                Some((_, value @ None)) if word.starts_with(':') => {
                    *value = Some(&word[1..]);
                }
                Some((_, Some(value))) if value.is_empty() && !word.is_empty() => *value = word,
                _ if word.is_empty() => {}
                _ => words.push(match word.split_once(':') {
                    Some((name, value)) => (name, Some(value)),
                    None => (word, None),
                }),
            }
        }
    }
    words
        .into_iter()
        .filter_map(|(name, value)| {
            // ESLint drops what follows a second colon
            let value = match value.unwrap_or_default().split(':').next().unwrap_or_default() {
                "" | "false" | "readable" | "readonly" => GlobalValue::Readonly,
                "true" | "writable" | "writeable" => GlobalValue::Writable,
                "off" => GlobalValue::Off,
                _ => return None,
            };
            Some((name, value))
        })
        .collect()
}

/// An identifier in a pattern, with the defaults that can also set it.
struct PatternIdentifier<'a> {
    identifier: Identifier<'a>,
    defaults: SmallVec<NodeId, 1>,
}

/// An expression inside of a pattern. It runs after all names of the pattern are known.
enum PatternExpression<'p, 'a> {
    Expression(&'p Expression<'a>),
    Key(&'p PropertyKey<'a>),
}

#[derive(Default)]
struct Pattern<'p, 'a> {
    identifiers: Vec<PatternIdentifier<'a>>,
    expressions: Vec<PatternExpression<'p, 'a>>,
    defaults: SmallVec<NodeId, 1>,
}

impl<'p, 'a> Pattern<'p, 'a> {
    fn of_binding(pattern: &'p BindingPattern<'a>) -> Self {
        let mut parts = Self::default();
        parts.binding(pattern);
        parts
    }

    fn of_parameter(parameter: &'p FormalParameter<'a>) -> Self {
        let mut parts = Self::default();
        match &parameter.initializer {
            Some(initializer) => {
                parts.with_default(initializer, |parts| parts.binding(&parameter.pattern));
            }
            None => parts.binding(&parameter.pattern),
        }
        parts
    }

    fn of_target(target: &'p AssignmentTarget<'a>) -> Self {
        let mut parts = Self::default();
        parts.target(target);
        parts
    }

    fn identifier(&mut self, identifier: Identifier<'a>) {
        self.identifiers.push(PatternIdentifier { identifier, defaults: self.defaults.clone() });
    }

    fn with_default(&mut self, default: &'p Expression<'a>, visit: impl FnOnce(&mut Self)) {
        self.defaults.push(default.without_parentheses().node_id());
        visit(self);
        self.expressions.push(PatternExpression::Expression(default));
        self.defaults.pop();
    }

    fn key(&mut self, key: &'p PropertyKey<'a>) {
        if key.is_expression() {
            self.expressions.push(PatternExpression::Key(key));
        }
    }

    fn binding(&mut self, pattern: &'p BindingPattern<'a>) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => self.identifier(binding(id)),
            BindingPattern::ObjectPattern(object) => {
                for property in &object.properties {
                    self.key(&property.key);
                    self.binding(&property.value);
                }
                if let Some(rest) = &object.rest {
                    self.binding(&rest.argument);
                }
            }
            BindingPattern::ArrayPattern(array) => {
                for element in &array.elements {
                    if let Some(element) = element.as_binding_pattern() {
                        self.binding(element);
                    }
                }
                if let Some(rest) = &array.rest {
                    self.binding(&rest.argument);
                }
            }
            BindingPattern::AssignmentPattern(assignment) => {
                self.with_default(&assignment.right, |parts| parts.binding(&assignment.left));
            }
        }
    }

    fn target(&mut self, target: &'p AssignmentTarget<'a>) {
        match target {
            AssignmentTarget::AssignmentTargetIdentifier(id) => self.identifier(reference(id)),
            AssignmentTarget::ComputedMemberExpression(member) => {
                self.expressions.push(PatternExpression::Expression(&member.expression));
                self.expressions.push(PatternExpression::Expression(&member.object));
            }
            AssignmentTarget::StaticMemberExpression(member) => {
                self.expressions.push(PatternExpression::Expression(&member.object));
            }
            AssignmentTarget::PrivateFieldExpression(member) => {
                self.expressions.push(PatternExpression::Expression(&member.object));
            }
            AssignmentTarget::ArrayAssignmentTarget(array) => {
                for element in &array.elements {
                    if let Some(element) = element.as_assignment_target_maybe_default() {
                        self.target_maybe_default(element);
                    }
                }
                if let Some(rest) = &array.rest {
                    self.target(&rest.target);
                }
            }
            AssignmentTarget::ObjectAssignmentTarget(object) => {
                for property in &object.properties {
                    match property {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(property) => {
                            let id = reference(&property.binding);
                            match &property.init {
                                Some(init) => self.with_default(init, |parts| parts.identifier(id)),
                                None => self.identifier(id),
                            }
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(property) => {
                            self.key(&property.name);
                            self.target_maybe_default(&property.binding);
                        }
                    }
                }
                if let Some(rest) = &object.rest {
                    self.target(&rest.target);
                }
            }
            AssignmentTarget::TSAsExpression(it) => {
                self.assertion(&it.expression);
                self.asserted_type(&it.type_annotation);
            }
            AssignmentTarget::TSSatisfiesExpression(it) => {
                self.assertion(&it.expression);
                self.asserted_type(&it.type_annotation);
            }
            AssignmentTarget::TSNonNullExpression(it) => self.assertion(&it.expression),
            AssignmentTarget::TSTypeAssertion(it) => {
                self.asserted_type(&it.type_annotation);
                self.assertion(&it.expression);
            }
        }
    }

    /// `T` in `[a as T] = b`. The pattern visitor of typescript-eslint takes every name in it for one
    /// that is written to.
    fn asserted_type(&mut self, asserted: &'p TSType<'a>) {
        let mut names = Names(Vec::new());
        names.visit_ts_type(asserted);
        for name in names.0 {
            self.identifier(name);
        }
    }

    /// `a` in `[a as any] = b`. The pattern visitor of typescript-eslint walks into it, and into the
    /// type of an assertion inside it.
    fn assertion(&mut self, expression: &'p Expression<'a>) {
        match expression.without_parentheses() {
            Expression::Identifier(id) => self.identifier(reference(id)),
            // The pattern visitor takes the key before the object
            Expression::ComputedMemberExpression(member) => {
                self.expressions.push(PatternExpression::Expression(&member.expression));
                self.expressions.push(PatternExpression::Expression(&member.object));
            }
            Expression::TSAsExpression(it) => {
                self.assertion(&it.expression);
                self.asserted_type(&it.type_annotation);
            }
            Expression::TSSatisfiesExpression(it) => {
                self.assertion(&it.expression);
                self.asserted_type(&it.type_annotation);
            }
            Expression::TSNonNullExpression(it) => self.assertion(&it.expression),
            Expression::TSTypeAssertion(it) => {
                self.asserted_type(&it.type_annotation);
                self.assertion(&it.expression);
            }
            _ => self.expressions.push(PatternExpression::Expression(expression)),
        }
    }

    fn target_maybe_default(&mut self, target: &'p AssignmentTargetMaybeDefault<'a>) {
        match target {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(target) => {
                self.with_default(&target.init, |parts| parts.target(&target.binding));
            }
            _ => self.target(target.to_assignment_target()),
        }
    }
}

/// The identifiers of a type, leaving out type annotations as the pattern visitor does.
struct Names<'a>(Vec<Identifier<'a>>);

impl<'a> Visit<'a> for Names<'a> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.0.push(reference(id));
    }

    fn visit_identifier_name(&mut self, id: &IdentifierName<'a>) {
        self.0.push(Identifier { name: id.name.as_str(), span: id.span, node: id.node_id() });
    }

    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        self.0.push(binding(id));
    }

    fn visit_ts_index_signature_name(&mut self, id: &TSIndexSignatureName<'a>) {
        self.0.push(Identifier { name: id.name.as_str(), span: id.span, node: id.node_id() });
    }

    fn visit_ts_type_annotation(&mut self, _annotation: &TSTypeAnnotation<'a>) {}
}

fn binding<'a>(id: &BindingIdentifier<'a>) -> Identifier<'a> {
    Identifier { name: id.name.as_str(), span: id.span, node: id.node_id() }
}

fn reference<'a>(id: &IdentifierReference<'a>) -> Identifier<'a> {
    Identifier { name: id.name.as_str(), span: id.span, node: id.node_id() }
}

/// `a` in `(a as any) = b`. typescript-eslint looks through one assertion around a target.
fn asserted_identifier<'p, 'a>(
    target: &'p SimpleAssignmentTarget<'a>,
) -> Option<(&'p IdentifierReference<'a>, Option<&'p TSType<'a>>)> {
    let (expression, asserted_type) = match target {
        SimpleAssignmentTarget::TSAsExpression(it) => (&it.expression, Some(&it.type_annotation)),
        SimpleAssignmentTarget::TSTypeAssertion(it) => (&it.expression, Some(&it.type_annotation)),
        SimpleAssignmentTarget::TSNonNullExpression(it) => (&it.expression, None),
        _ => return None,
    };
    match expression.without_parentheses() {
        Expression::Identifier(id) => Some((id, asserted_type)),
        _ => None,
    }
}

struct Builder<'a> {
    manager: ScopeManager<'a>,
    allocator: &'a Allocator,
    current: ScopeIndex,
    /// Scope that `infer T` declares its type in.
    infer_scope: Option<ScopeIndex>,
    is_typescript: bool,
    is_module: bool,
    /// Whether the file runs like the body of a function.
    has_program_function: bool,
    /// Blocks have no scope before ES2015.
    has_block_scopes: bool,
    /// There is no strict mode before ES5.
    has_strict_mode: bool,
    /// Names that JSX compiles to, which typescript-eslint counts as used once.
    jsx_factory: Option<String>,
    jsx_fragment: Option<String>,
}

/// What a write reference assigns.
#[derive(Clone, Copy)]
struct Write {
    value: Option<NodeId>,
    is_init: bool,
}

impl<'a> Builder<'a> {
    /// Walks a target of `=` or `++` that writes to no name. typescript-eslint reads the type of
    /// `a.b as T` and `<T>a.b` there before the expression.
    fn visit_unnamed_target(&mut self, target: &SimpleAssignmentTarget<'a>) {
        match target {
            SimpleAssignmentTarget::TSAsExpression(it) => {
                self.visit_ts_type(&it.type_annotation);
                self.visit_expression(&it.expression);
            }
            SimpleAssignmentTarget::TSTypeAssertion(it) => {
                self.visit_ts_type(&it.type_annotation);
                self.visit_expression(&it.expression);
            }
            _ => self.visit_simple_assignment_target(target),
        }
    }

    fn build(&mut self, program: &Program<'a>) {
        let has_directive = program.has_use_strict_directive();
        let block = program.node_id();
        self.enter_first(block);
        if self.has_program_function {
            self.enter(ScopeKind::Function, block, has_directive);
            self.define_arguments();
        } else {
            self.manager.scopes[ScopeManager::GLOBAL].is_strict =
                self.has_strict_mode && has_directive;
            if self.is_module {
                self.enter(ScopeKind::Module, block, false);
            }
        }
        self.visit_directives(&program.directives);
        self.visit_statements(&program.body);
        if self.current != ScopeManager::GLOBAL {
            self.leave();
        }
        self.close(ScopeManager::GLOBAL);
    }

    fn enter_first(&mut self, block: NodeId) {
        self.manager.scopes.push(Scope {
            kind: ScopeKind::Global,
            block,
            upper: None,
            child_scopes: Vec::new(),
            variable_scope: ScopeManager::GLOBAL,
            is_strict: false,
            variables: Vec::new(),
            references: Vec::new(),
            through: Vec::new(),
            set: FxHashMap::default(),
            body_start: 0,
            left: Vec::new(),
        });
        self.manager.scopes_of_node.entry(block).or_default().push(ScopeManager::GLOBAL);
    }

    fn enter(&mut self, kind: ScopeKind, block: NodeId, has_directive: bool) {
        let upper = self.current;
        let scopes = &mut self.manager.scopes;
        let index = scopes.next_idx();
        let is_strict = self.has_strict_mode
            && (scopes[upper].is_strict || kind.is_always_strict() || has_directive);
        let variable_scope =
            if kind.is_variable_scope() { index } else { scopes[upper].variable_scope };
        scopes[upper].child_scopes.push(index);
        scopes.push(Scope {
            kind,
            block,
            upper: Some(upper),
            child_scopes: Vec::new(),
            variable_scope,
            is_strict,
            variables: Vec::new(),
            references: Vec::new(),
            through: Vec::new(),
            set: FxHashMap::default(),
            body_start: 0,
            left: Vec::new(),
        });
        self.manager.scopes_of_node.entry(block).or_default().push(index);
        self.current = index;
    }

    fn leave(&mut self) {
        let scope = self.current;
        self.close(scope);
        self.current = self.manager.scopes[scope].upper.unwrap();
    }

    /// Resolves the references of a scope, and hands the rest to the scope around it.
    fn close(&mut self, scope: ScopeIndex) {
        for reference in std::mem::take(&mut self.manager.scopes[scope].left) {
            if let Some(variable) = self.manager.resolve(scope, reference, self.is_typescript) {
                self.manager.references[reference].resolved = Some(variable);
                self.manager.variables[variable].references.push(reference);
                continue;
            }
            self.manager.scopes[scope].through.push(reference);
            if let Some(upper) = self.manager.scopes[scope].upper {
                self.manager.scopes[upper].left.push(reference);
            }
        }
    }

    fn define_arguments(&mut self) {
        self.manager.variable(self.current, "arguments");
    }

    fn define(&mut self, identifier: Identifier<'a>, kind: DefinitionKind, node: NodeId) {
        self.manager.define(self.current, identifier, kind, node, None);
    }

    fn refer(
        &mut self,
        identifier: Identifier<'a>,
        is_read: bool,
        write: Option<Write>,
        space: Space,
    ) {
        let reference = self.manager.references.push(Reference {
            identifier,
            from: self.current,
            is_read,
            is_write: write.is_some(),
            is_init: write.is_some_and(|write| write.is_init),
            write_expr: write.and_then(|write| write.value),
            resolved: None,
            space,
        });
        self.manager.scopes[self.current].references.push(reference);
        self.manager.scopes[self.current].left.push(reference);
    }

    /// The pseudo reference that typescript-eslint adds for a JSX factory: a read of the closest
    /// variable of this name, by its own declaration.
    ///
    /// @returns Whether there is such a variable, so the name needs no second reference.
    fn refer_jsx_factory(&mut self, name: &str) -> bool {
        let mut scope = Some(self.current);
        while let Some(current) = scope {
            if let Some(&identifier) = self
                .manager
                .variable_in(current, name)
                .and_then(|variable| self.manager.variables[variable].identifiers.first())
            {
                let below = std::mem::replace(&mut self.current, current);
                self.read(identifier, Space::Value);
                self.current = below;
                return true;
            }
            scope = self.manager.scopes[current].upper;
        }
        false
    }

    fn refer_jsx_pragma(&mut self) {
        if let Some(name) = self.jsx_factory.take()
            && !self.refer_jsx_factory(&name)
        {
            // A later element may stand where the name is visible
            self.jsx_factory = Some(name);
        }
    }

    fn read(&mut self, identifier: Identifier<'a>, space: Space) {
        self.refer(identifier, true, None, space);
    }

    fn write(&mut self, identifier: Identifier<'a>, value: NodeId, is_init: bool) {
        self.refer(identifier, false, Some(Write { value: Some(value), is_init }), Space::Value);
    }

    /// Adds one write per default value that can reach the identifier.
    fn write_defaults(&mut self, identifier: &PatternIdentifier<'a>, is_init: bool) {
        for default in &identifier.defaults {
            self.write(identifier.identifier, *default, is_init);
        }
    }

    fn visit_pattern_expressions(&mut self, expressions: &[PatternExpression<'_, 'a>]) {
        for expression in expressions {
            match expression {
                PatternExpression::Expression(expression) => self.visit_expression(expression),
                PatternExpression::Key(key) => self.visit_property_key(key),
            }
        }
    }

    /// Defines the parameters of a function or a signature. typescript-eslint takes nothing from a
    /// default value or a computed key in a signature, which does not compile there.
    fn define_parameters(
        &mut self,
        this_param: Option<&TSThisParameter<'a>>,
        params: &FormalParameters<'a>,
        function: NodeId,
        is_signature: bool,
    ) {
        if let Some(this) = this_param {
            let identifier = Identifier { name: "this", span: this.span, node: this.node_id() };
            self.define(identifier, DefinitionKind::Parameter, function);
            self.visit_type_annotation(this.type_annotation.as_deref());
        }
        for parameter in &params.items {
            let pattern = Pattern::of_parameter(parameter);
            for identifier in &pattern.identifiers {
                self.define(identifier.identifier, DefinitionKind::Parameter, function);
                if !is_signature {
                    self.write_defaults(identifier, true);
                }
            }
            if !is_signature {
                self.visit_pattern_expressions(&pattern.expressions);
            }
            self.visit_type_annotation(parameter.type_annotation.as_deref());
        }
        if let Some(rest) = &params.rest {
            // typescript-estree drops the default of `...a = 1`, which does not compile
            let argument = match &rest.rest.argument {
                BindingPattern::AssignmentPattern(pattern) => &pattern.left,
                argument => argument,
            };
            let pattern = Pattern::of_binding(argument);
            for identifier in &pattern.identifiers {
                self.define(identifier.identifier, DefinitionKind::Parameter, function);
                if !is_signature {
                    self.write_defaults(identifier, true);
                }
            }
            if !is_signature {
                self.visit_pattern_expressions(&pattern.expressions);
            }
            self.visit_type_annotation(rest.type_annotation.as_deref());
        }
    }

    fn visit_type_annotation(&mut self, annotation: Option<&TSTypeAnnotation<'a>>) {
        if let Some(annotation) = annotation {
            self.visit_ts_type_annotation(annotation);
        }
    }

    /// Function types, method signatures and the like.
    fn visit_signature(
        &mut self,
        node: NodeId,
        type_parameters: Option<&TSTypeParameterDeclaration<'a>>,
        this_param: Option<&TSThisParameter<'a>>,
        params: &FormalParameters<'a>,
        return_type: Option<&TSTypeAnnotation<'a>>,
    ) {
        self.enter(ScopeKind::FunctionType, node, false);
        if let Some(type_parameters) = type_parameters {
            self.visit_ts_type_parameter_declaration(type_parameters);
        }
        self.define_parameters(this_param, params, node, true);
        self.visit_type_annotation(return_type);
        self.leave();
    }

    fn visit_for_in_or_of(
        &mut self,
        node: NodeId,
        left: &ForStatementLeft<'a>,
        right: &Expression<'a>,
        body: &Statement<'a>,
    ) {
        let value = right.without_parentheses().node_id();
        let mut has_scope = false;
        if let ForStatementLeft::VariableDeclaration(declaration) = left {
            if !declaration.kind.is_var() {
                has_scope = true;
                self.enter(ScopeKind::For, node, false);
            }
            self.visit_variable_declaration(declaration);
            let pattern = Pattern::of_binding(&declaration.declarations[0].id);
            for identifier in &pattern.identifiers {
                self.write(identifier.identifier, value, true);
            }
        } else {
            self.assign_target(left.to_assignment_target(), value);
        }
        self.visit_expression(right);
        self.visit_statement(body);
        if has_scope {
            self.leave();
        }
    }

    fn assign_target(&mut self, target: &AssignmentTarget<'a>, value: NodeId) {
        let pattern = Pattern::of_target(target);
        for identifier in &pattern.identifiers {
            self.write_defaults(identifier, false);
            self.write(identifier.identifier, value, false);
        }
        self.visit_pattern_expressions(&pattern.expressions);
    }

    /// First name of `a.b.c` in a type.
    fn visit_type_name(&mut self, name: &TSTypeName<'a>, space: Space) {
        match name {
            TSTypeName::IdentifierReference(id) => self.read(reference(id), space),
            TSTypeName::QualifiedName(name) => {
                let space = if space == Space::Value { Space::Value } else { Space::TypeQualifier };
                self.visit_type_name(&name.left, space);
            }
            TSTypeName::ThisExpression(_) => {}
        }
    }

    fn visit_module(&mut self, node: NodeId, body: impl FnOnce(&mut Self)) {
        self.enter(ScopeKind::TsModule, node, false);
        body(self);
        self.leave();
    }

    fn visit_jsx_name(&mut self, name: &JSXElementName<'a>) {
        let identifier = |id: &JSXIdentifier<'a>| Identifier {
            name: id.name.as_str(),
            span: id.span,
            node: id.node_id(),
        };
        // Oxc takes `<é />` for a component and `<日本 />` for none, and ESLint the other way round
        let is_component =
            |name: &str| name.chars().next().is_some_and(|char| char.to_uppercase().eq([char]));
        match name {
            JSXElementName::Identifier(id) => {
                if is_component(&id.name) {
                    self.read(identifier(id), Space::Value);
                }
            }
            JSXElementName::IdentifierReference(id) if !is_component(&id.name) => {}
            // typescript-eslint takes both parts of `<a:b />` for variables, and `this` in `<this />`
            JSXElementName::NamespacedName(name) if self.is_typescript => {
                self.read(identifier(&name.namespace), Space::Value);
                self.read(identifier(&name.name), Space::Value);
            }
            JSXElementName::ThisExpression(this) if self.is_typescript => {
                let this = Identifier { name: "this", span: this.span, node: this.node_id() };
                self.read(this, Space::Value);
            }
            name => self.visit_jsx_element_name(name),
        }
    }
}

impl<'a> Visit<'a> for Builder<'a> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.read(reference(id), Space::Value);
    }

    // `typescript-eslint` reads the type arguments of a call behind everything else, which decides the
    // order of scopes and references
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        self.visit_expression(&call.callee);
        self.visit_arguments(&call.arguments);
        if let Some(type_arguments) = &call.type_arguments {
            self.visit_ts_type_parameter_instantiation(type_arguments);
        }
    }

    fn visit_new_expression(&mut self, expression: &NewExpression<'a>) {
        self.visit_expression(&expression.callee);
        self.visit_arguments(&expression.arguments);
        if let Some(type_arguments) = &expression.type_arguments {
            self.visit_ts_type_parameter_instantiation(type_arguments);
        }
    }

    // As for calls, the expression of `<T>x` comes before its type
    fn visit_ts_type_assertion(&mut self, assertion: &TSTypeAssertion<'a>) {
        self.visit_expression(&assertion.expression);
        self.visit_ts_type(&assertion.type_annotation);
    }

    fn visit_tagged_template_expression(&mut self, expression: &TaggedTemplateExpression<'a>) {
        self.visit_expression(&expression.tag);
        self.visit_template_literal(&expression.quasi);
        if let Some(type_arguments) = &expression.type_arguments {
            self.visit_ts_type_parameter_instantiation(type_arguments);
        }
    }

    fn visit_function(&mut self, function: &Function<'a>, _flags: ScopeFlags) {
        let node = function.node_id();
        if let Some(id) = &function.id {
            if function.is_expression() {
                self.enter(ScopeKind::FunctionExpressionName, node, false);
            }
            self.define(binding(id), DefinitionKind::FunctionName, node);
        }
        self.enter(ScopeKind::Function, node, function.has_use_strict_directive());
        self.define_arguments();
        if let Some(body) = &function.body {
            self.manager.scopes[self.current].body_start = body.span.start;
        }
        self.define_parameters(function.this_param.as_deref(), &function.params, node, false);
        self.visit_type_annotation(function.return_type.as_deref());
        if let Some(type_parameters) = &function.type_parameters {
            self.visit_ts_type_parameter_declaration(type_parameters);
        }
        if let Some(body) = &function.body {
            self.visit_function_body(body);
        }
        self.leave();
        if function.id.is_some() && function.is_expression() {
            self.leave();
        }
    }

    fn visit_arrow_function_expression(&mut self, arrow: &ArrowFunctionExpression<'a>) {
        let node = arrow.node_id();
        self.enter(ScopeKind::Function, node, arrow.has_use_strict_directive());
        self.manager.scopes[self.current].body_start = match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => body.span.start,
            body => body.to_expression().without_parentheses().span().start,
        };
        self.define_parameters(None, &arrow.params, node, false);
        self.visit_type_annotation(arrow.return_type.as_deref());
        if let Some(type_parameters) = &arrow.type_parameters {
            self.visit_ts_type_parameter_declaration(type_parameters);
        }
        self.visit_arrow_function_body(&arrow.body);
        self.leave();
    }

    fn visit_class(&mut self, class: &Class<'a>) {
        let node = class.node_id();
        if let Some(id) = &class.id
            && class.is_declaration()
        {
            self.define(binding(id), DefinitionKind::ClassName, node);
        }
        self.visit_decorators(&class.decorators);
        self.enter(ScopeKind::Class, node, false);
        if let Some(id) = &class.id {
            self.define(binding(id), DefinitionKind::ClassName, node);
        }
        if let Some(heritage) = &class.heritage {
            self.visit_expression(&heritage.expression);
        }
        if let Some(type_parameters) = &class.type_parameters {
            self.visit_ts_type_parameter_declaration(type_parameters);
        }
        if let Some(type_arguments) =
            class.heritage.as_ref().and_then(|heritage| heritage.type_arguments.as_ref())
        {
            self.visit_ts_type_parameter_instantiation(type_arguments);
        }
        for implements in &class.implements {
            self.visit_type_name(&implements.expression, Space::Type);
            if let Some(type_arguments) = &implements.type_arguments {
                self.visit_ts_type_parameter_instantiation(type_arguments);
            }
        }
        self.visit_class_body(&class.body);
        self.leave();
    }

    fn visit_method_definition(&mut self, method: &MethodDefinition<'a>) {
        // typescript-eslint reads the decorators of parameters outside of the method
        let params = &method.value.params;
        for parameter in &params.items {
            self.visit_decorators(&parameter.decorators);
        }
        if let Some(rest) = &params.rest {
            self.visit_decorators(&rest.decorators);
        }
        self.visit_property_key(&method.key);
        self.visit_function(&method.value, ScopeFlags::empty());
        self.visit_decorators(&method.decorators);
    }

    fn visit_property_definition(&mut self, property: &PropertyDefinition<'a>) {
        self.visit_property_key(&property.key);
        if let Some(value) = &property.value {
            let block = value.without_parentheses().node_id();
            self.enter(ScopeKind::ClassFieldInitializer, block, false);
            self.visit_expression(value);
            self.leave();
        }
        self.visit_decorators(&property.decorators);
        self.visit_type_annotation(property.type_annotation.as_deref());
    }

    fn visit_accessor_property(&mut self, property: &AccessorProperty<'a>) {
        self.visit_property_key(&property.key);
        if let Some(value) = &property.value {
            let block = value.without_parentheses().node_id();
            self.enter(ScopeKind::ClassFieldInitializer, block, false);
            self.visit_expression(value);
            self.leave();
        }
        self.visit_decorators(&property.decorators);
        self.visit_type_annotation(property.type_annotation.as_deref());
    }

    fn visit_static_block(&mut self, block: &StaticBlock<'a>) {
        self.enter(ScopeKind::ClassStaticBlock, block.node_id(), false);
        self.visit_statements(&block.body);
        self.leave();
    }

    fn visit_block_statement(&mut self, block: &BlockStatement<'a>) {
        if self.has_block_scopes {
            self.enter(ScopeKind::Block, block.node_id(), false);
        }
        self.visit_statements(&block.body);
        if self.has_block_scopes {
            self.leave();
        }
    }

    fn visit_catch_clause(&mut self, clause: &CatchClause<'a>) {
        let node = clause.node_id();
        self.enter(ScopeKind::Catch, node, false);
        if let Some(param) = &clause.param {
            let pattern = Pattern::of_binding(&param.pattern);
            for identifier in &pattern.identifiers {
                self.define(identifier.identifier, DefinitionKind::CatchClause, node);
                self.write_defaults(identifier, true);
            }
            self.visit_pattern_expressions(&pattern.expressions);
        }
        self.visit_block_statement(&clause.body);
        self.leave();
    }

    fn visit_with_statement(&mut self, statement: &WithStatement<'a>) {
        self.visit_expression(&statement.object);
        self.enter(ScopeKind::With, statement.node_id(), false);
        self.visit_statement(&statement.body);
        self.leave();
    }

    fn visit_switch_statement(&mut self, statement: &SwitchStatement<'a>) {
        self.visit_expression(&statement.discriminant);
        if self.has_block_scopes {
            self.enter(ScopeKind::Switch, statement.node_id(), false);
        }
        self.visit_switch_cases(&statement.cases);
        if self.has_block_scopes {
            self.leave();
        }
    }

    fn visit_for_statement(&mut self, statement: &ForStatement<'a>) {
        let has_scope = matches!(
            &statement.init,
            Some(ForStatementInit::VariableDeclaration(declaration)) if !declaration.kind.is_var()
        );
        if has_scope {
            self.enter(ScopeKind::For, statement.node_id(), false);
        }
        if let Some(init) = &statement.init {
            self.visit_for_statement_init(init);
        }
        if let Some(test) = &statement.test {
            self.visit_expression(test);
        }
        if let Some(update) = &statement.update {
            self.visit_expression(update);
        }
        self.visit_statement(&statement.body);
        if has_scope {
            self.leave();
        }
    }

    fn visit_for_in_statement(&mut self, statement: &ForInStatement<'a>) {
        self.visit_for_in_or_of(
            statement.node_id(),
            &statement.left,
            &statement.right,
            &statement.body,
        );
    }

    fn visit_for_of_statement(&mut self, statement: &ForOfStatement<'a>) {
        self.visit_for_in_or_of(
            statement.node_id(),
            &statement.left,
            &statement.right,
            &statement.body,
        );
    }

    fn visit_variable_declaration(&mut self, declaration: &VariableDeclaration<'a>) {
        let target = if declaration.kind.is_var() {
            self.manager.scopes[self.current].variable_scope
        } else {
            self.current
        };
        for declarator in &declaration.declarations {
            let pattern = Pattern::of_binding(&declarator.id);
            let init = declarator.init.as_ref();
            for identifier in &pattern.identifiers {
                self.manager.define(
                    target,
                    identifier.identifier,
                    DefinitionKind::Variable,
                    declarator.node_id(),
                    Some(declaration.node_id()),
                );
                self.write_defaults(identifier, true);
                if let Some(init) = init {
                    let value = init.without_parentheses().node_id();
                    self.write(identifier.identifier, value, true);
                }
            }
            self.visit_pattern_expressions(&pattern.expressions);
            if let Some(init) = init {
                self.visit_expression(init);
            }
            self.visit_type_annotation(declarator.type_annotation.as_deref());
        }
    }

    fn visit_assignment_expression(&mut self, assignment: &AssignmentExpression<'a>) {
        let value = assignment.right.without_parentheses().node_id();
        let write = Write { value: Some(value), is_init: false };
        let is_read = assignment.operator != AssignmentOperator::Assign;
        match &assignment.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                self.refer(reference(id), is_read, Some(write), Space::Value);
            }
            // `[a] += 1` does not compile. typescript-eslint takes nothing from its left side
            AssignmentTarget::ArrayAssignmentTarget(_)
            | AssignmentTarget::ObjectAssignmentTarget(_)
                if is_read => {}
            target @ (AssignmentTarget::ArrayAssignmentTarget(_)
            | AssignmentTarget::ObjectAssignmentTarget(_)) => self.assign_target(target, value),
            target => match target.as_simple_assignment_target().and_then(asserted_identifier) {
                Some((id, asserted_type)) => {
                    if let Some(asserted_type) = asserted_type {
                        self.visit_ts_type(asserted_type);
                    }
                    self.refer(reference(id), is_read, Some(write), Space::Value);
                }
                None => match target.as_simple_assignment_target() {
                    Some(target) => self.visit_unnamed_target(target),
                    None => self.visit_assignment_target(target),
                },
            },
        }
        self.visit_expression(&assignment.right);
    }

    fn visit_update_expression(&mut self, update: &UpdateExpression<'a>) {
        let write = Write { value: None, is_init: false };
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &update.argument {
            self.refer(reference(id), true, Some(write), Space::Value);
        } else if let Some((id, asserted_type)) = asserted_identifier(&update.argument) {
            if let Some(asserted_type) = asserted_type {
                self.visit_ts_type(asserted_type);
            }
            self.refer(reference(id), true, Some(write), Space::Value);
        } else {
            // typescript-eslint reads the type of `(a.b as T)++` twice: before the whole argument,
            // and as a part of it
            match &update.argument {
                SimpleAssignmentTarget::TSAsExpression(it) => {
                    self.visit_ts_type(&it.type_annotation);
                }
                SimpleAssignmentTarget::TSTypeAssertion(it) => {
                    self.visit_ts_type(&it.type_annotation);
                }
                _ => {}
            }
            self.visit_simple_assignment_target(&update.argument);
        }
    }

    fn visit_import_declaration(&mut self, declaration: &ImportDeclaration<'a>) {
        for specifier in declaration.specifiers.iter().flatten() {
            let (local, node) = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(it) => (&it.local, it.node_id()),
                ImportDeclarationSpecifier::ImportDefaultSpecifier(it) => (&it.local, it.node_id()),
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(it) => {
                    (&it.local, it.node_id())
                }
            };
            self.manager.define(
                self.current,
                binding(local),
                DefinitionKind::ImportBinding,
                node,
                Some(declaration.node_id()),
            );
        }
    }

    fn visit_export_named_declaration(&mut self, declaration: &ExportNamedDeclaration<'a>) {
        for specifier in &declaration.specifiers {
            let ModuleExportName::IdentifierReference(local) = &specifier.local else { continue };
            let is_type = declaration.export_kind.is_type() || specifier.export_kind.is_type();
            let space = match (self.is_typescript, is_type) {
                (false, _) => Space::Value,
                (true, true) => Space::Type,
                (true, false) => Space::Both,
            };
            self.read(reference(local), space);
        }
    }

    // A re-export names variables of another file
    fn visit_export_from_declaration(&mut self, _declaration: &ExportFromDeclaration<'a>) {}

    fn visit_export_default_declaration(&mut self, declaration: &ExportDefaultDeclaration<'a>) {
        if self.is_typescript
            && let Some(Expression::Identifier(id)) =
                declaration.declaration.as_expression().map(Expression::without_parentheses)
        {
            self.read(reference(id), Space::Both);
            return;
        }
        walk::walk_export_default_declaration(self, declaration);
    }

    fn visit_jsx_fragment(&mut self, fragment: &JSXFragment<'a>) {
        self.refer_jsx_pragma();
        if let Some(name) = self.jsx_fragment.take()
            && !self.refer_jsx_factory(&name)
        {
            self.jsx_fragment = Some(name);
        }
        walk::walk_jsx_fragment(self, fragment);
    }

    fn visit_jsx_element(&mut self, element: &JSXElement<'a>) {
        self.refer_jsx_pragma();
        self.visit_jsx_name(&element.opening_element.name);
        if let Some(type_arguments) = &element.opening_element.type_arguments {
            self.visit_ts_type_parameter_instantiation(type_arguments);
        }
        self.visit_jsx_attribute_items(&element.opening_element.attributes);
        self.visit_jsx_children(&element.children);
        // Only typescript-eslint counts the closing tag
        if let Some(closing) = &element.closing_element
            && self.is_typescript
        {
            self.visit_jsx_name(&closing.name);
        }
    }

    fn visit_ts_type_name(&mut self, name: &TSTypeName<'a>) {
        self.visit_type_name(name, Space::Type);
    }

    fn visit_ts_type_query(&mut self, query: &TSTypeQuery<'a>) {
        match &query.expr_name {
            TSTypeQueryExprName::TSImportType(import) => self.visit_ts_import_type(import),
            name => self.visit_type_name(name.to_ts_type_name(), Space::Value),
        }
        if let Some(type_arguments) = &query.type_arguments {
            self.visit_ts_type_parameter_instantiation(type_arguments);
        }
    }

    fn visit_ts_type_parameter(&mut self, parameter: &TSTypeParameter<'a>) {
        self.define(binding(&parameter.name), DefinitionKind::Type, parameter.node_id());
        if let Some(constraint) = &parameter.constraint {
            self.visit_ts_type(constraint);
        }
        if let Some(default) = &parameter.default {
            self.visit_ts_type(default);
        }
    }

    fn visit_ts_infer_type(&mut self, infer: &TSInferType<'a>) {
        let parameter = &infer.type_parameter;
        let scope = self.infer_scope.unwrap_or(self.current);
        self.manager.define(
            scope,
            binding(&parameter.name),
            DefinitionKind::Type,
            parameter.node_id(),
            None,
        );
        if let Some(constraint) = &parameter.constraint {
            self.visit_ts_type(constraint);
        }
    }

    fn visit_ts_conditional_type(&mut self, conditional: &TSConditionalType<'a>) {
        self.enter(ScopeKind::ConditionalType, conditional.node_id(), false);
        self.visit_ts_type(&conditional.check_type);
        let outer = self.infer_scope.replace(self.current);
        self.visit_ts_type(&conditional.extends_type);
        self.infer_scope = outer;
        self.visit_ts_type(&conditional.true_type);
        self.leave();
        self.visit_ts_type(&conditional.false_type);
    }

    fn visit_ts_mapped_type(&mut self, mapped: &TSMappedType<'a>) {
        self.enter(ScopeKind::MappedType, mapped.node_id(), false);
        self.define(binding(&mapped.key), DefinitionKind::Type, mapped.node_id());
        self.visit_ts_type(&mapped.constraint);
        if let Some(name_type) = &mapped.name_type {
            self.visit_ts_type(name_type);
        }
        if let Some(annotation) = &mapped.type_annotation {
            self.visit_ts_type(annotation);
        }
        self.leave();
    }

    fn visit_ts_function_type(&mut self, it: &TSFunctionType<'a>) {
        self.visit_signature(
            it.node_id(),
            it.type_parameters.as_deref(),
            it.this_param.as_deref(),
            &it.params,
            Some(&it.return_type),
        );
    }

    fn visit_ts_constructor_type(&mut self, it: &TSConstructorType<'a>) {
        self.visit_signature(
            it.node_id(),
            it.type_parameters.as_deref(),
            None,
            &it.params,
            Some(&it.return_type),
        );
    }

    fn visit_ts_call_signature_declaration(&mut self, it: &TSCallSignatureDeclaration<'a>) {
        self.visit_signature(
            it.node_id(),
            it.type_parameters.as_deref(),
            it.this_param.as_deref(),
            &it.params,
            it.return_type.as_deref(),
        );
    }

    fn visit_ts_construct_signature_declaration(
        &mut self,
        it: &TSConstructSignatureDeclaration<'a>,
    ) {
        self.visit_signature(
            it.node_id(),
            it.type_parameters.as_deref(),
            None,
            &it.params,
            it.return_type.as_deref(),
        );
    }

    fn visit_ts_method_signature(&mut self, it: &TSMethodSignature<'a>) {
        self.visit_property_key(&it.key);
        self.visit_signature(
            it.node_id(),
            it.type_parameters.as_deref(),
            it.this_param.as_deref(),
            &it.params,
            it.return_type.as_deref(),
        );
    }

    fn visit_ts_type_alias_declaration(&mut self, alias: &TSTypeAliasDeclaration<'a>) {
        self.define(binding(&alias.id), DefinitionKind::Type, alias.node_id());
        if let Some(type_parameters) = &alias.type_parameters {
            self.enter(ScopeKind::Type, alias.node_id(), false);
            self.visit_ts_type_parameter_declaration(type_parameters);
            self.visit_ts_type(&alias.type_annotation);
            self.leave();
        } else {
            self.visit_ts_type(&alias.type_annotation);
        }
    }

    fn visit_ts_interface_declaration(&mut self, interface: &TSInterfaceDeclaration<'a>) {
        self.define(binding(&interface.id), DefinitionKind::Type, interface.node_id());
        if let Some(type_parameters) = &interface.type_parameters {
            self.enter(ScopeKind::Type, interface.node_id(), false);
            self.visit_ts_type_parameter_declaration(type_parameters);
        }
        self.visit_ts_interface_heritages(&interface.extends);
        self.visit_ts_interface_body(&interface.body);
        if interface.type_parameters.is_some() {
            self.leave();
        }
    }

    fn visit_ts_enum_declaration(&mut self, declaration: &TSEnumDeclaration<'a>) {
        let node = declaration.node_id();
        self.define(binding(&declaration.id), DefinitionKind::TsEnumName, node);
        self.enter(ScopeKind::TsEnum, node, false);
        for member in &declaration.body.members {
            let identifier = match &member.id {
                TSEnumMemberName::Identifier(id) => {
                    Some(Identifier { name: id.name.as_str(), span: id.span, node: id.node_id() })
                }
                TSEnumMemberName::String(id) | TSEnumMemberName::ComputedString(id) => {
                    let name = match js_text(id.value) {
                        Cow::Borrowed(name) => name,
                        // A name with half an emoji
                        Cow::Owned(name) => self.allocator.alloc_str(&name),
                    };
                    Some(Identifier { name, span: id.span, node: id.node_id() })
                }
                TSEnumMemberName::ComputedTemplateString(_) => None,
            };
            if let Some(identifier) = identifier {
                self.define(identifier, DefinitionKind::TsEnumMember, member.node_id());
                // A string is no identifier, so the variable only gets the definition
                if !matches!(member.id, TSEnumMemberName::Identifier(_))
                    && let Some(variable) = self.manager.variable_in(self.current, identifier.name)
                {
                    self.manager.variables[variable].identifiers.pop();
                }
            }
            if let Some(initializer) = &member.initializer {
                self.visit_expression(initializer);
            }
        }
        self.leave();
    }

    fn visit_ts_external_module_declaration(&mut self, module: &TSExternalModuleDeclaration<'a>) {
        self.visit_module(module.node_id(), |this| {
            if let Some(body) = &module.body {
                this.visit_statements(&body.body);
            }
        });
    }

    fn visit_ts_namespace_declaration(&mut self, module: &TSNamespaceDeclaration<'a>) {
        // `namespace A.B {}` is one node in ESTree, with one scope and no variable for a name
        let is_qualified =
            matches!(module.body, TSNamespaceDeclarationBody::TSNamespaceDeclaration(_));
        if !is_qualified {
            self.define(binding(&module.id), DefinitionKind::TsModuleName, module.node_id());
        }
        let mut body = &module.body;
        while let TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) = body {
            body = &inner.body;
        }
        self.visit_module(module.node_id(), |this| {
            if let TSNamespaceDeclarationBody::TSModuleBlock(body) = body {
                this.visit_statements(&body.body);
            }
        });
    }

    fn visit_ts_global_declaration(&mut self, module: &TSGlobalDeclaration<'a>) {
        self.visit_module(module.node_id(), |this| this.visit_statements(&module.body.body));
    }

    fn visit_ts_import_equals_declaration(&mut self, import: &TSImportEqualsDeclaration<'a>) {
        let node = import.node_id();
        self.manager.define(
            self.current,
            binding(&import.id),
            DefinitionKind::ImportBinding,
            node,
            Some(node),
        );
        match &import.module_reference {
            TSModuleReference::ExternalModuleReference(_) => {}
            TSModuleReference::IdentifierReference(id) => self.read(reference(id), Space::Value),
            TSModuleReference::QualifiedName(name) => {
                self.visit_type_name(&name.left, Space::Value);
            }
        }
    }

    fn visit_ts_namespace_export_declaration(
        &mut self,
        declaration: &TSNamespaceExportDeclaration<'a>,
    ) {
        let id = &declaration.id;
        let identifier = Identifier { name: id.name.as_str(), span: id.span, node: id.node_id() };
        self.read(identifier, Space::Value);
    }

    fn visit_ts_export_assignment(&mut self, export: &TSExportAssignment<'a>) {
        match export.expression.without_parentheses() {
            Expression::Identifier(id) => self.read(reference(id), Space::Both),
            _ => self.visit_expression(&export.expression),
        }
    }

    fn visit_ts_type_predicate(&mut self, predicate: &TSTypePredicate<'a>) {
        if let TSTypePredicateName::Identifier(id) = &predicate.parameter_name {
            let identifier =
                Identifier { name: id.name.as_str(), span: id.span, node: id.node_id() };
            self.read(identifier, Space::Value);
        }
        self.visit_type_annotation(predicate.type_annotation.as_deref());
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("scope_manager");
}
