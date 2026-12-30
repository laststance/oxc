//! What the `nextjs` rules share: the reads of a file and of a JSX element that the originals of
//! `@next/eslint-plugin-next` make on the ESTree shape, and their parts of Node.js and of the web.

use std::borrow::Cow;

use oxc_ast::ast::{
    Declaration, Expression, ImportDeclaration, ImportDeclarationSpecifier, JSXAttribute,
    JSXAttributeItem, JSXAttributeName, JSXAttributeValue, JSXElementName, JSXOpeningElement,
    ObjectExpression, Program, Statement, TSNamespaceDeclaration, TSNamespaceDeclarationBody,
};

use super::jsx_a11y::decode_jsx;

/// `node.name.name`, which is a string for `<a>` and not for `<a.b>` or `<a:b>`.
///
/// Every rule that looks for an element calls it.
pub fn element_name<'a>(name: &JSXElementName<'a>) -> Option<&'a str> {
    match name {
        JSXElementName::Identifier(identifier) => Some(identifier.name.as_str()),
        JSXElementName::IdentifierReference(identifier) => Some(identifier.name.as_str()),
        JSXElementName::ThisExpression(_) => Some("this"),
        JSXElementName::NamespacedName(_) | JSXElementName::MemberExpression(_) => None,
    }
}

/// `attribute.name.name`, which is a string for `a` and not for `a:b`.
pub fn attribute_name<'a>(attribute: &JSXAttribute<'a>) -> Option<&'a str> {
    match &attribute.name {
        JSXAttributeName::Identifier(identifier) => Some(identifier.name.as_str()),
        JSXAttributeName::NamespacedName(_) => None,
    }
}

/// The attributes without the spreads, as most originals filter them.
pub fn attributes<'a, 'b>(
    element: &'b JSXOpeningElement<'a>,
) -> impl Iterator<Item = &'b JSXAttribute<'a>> {
    element.attributes.iter().filter_map(|item| match item {
        JSXAttributeItem::Attribute(attribute) => Some(&**attribute),
        JSXAttributeItem::SpreadAttribute(_) => None,
    })
}

/// The first attribute of a name, for the rules that `find` one.
pub fn find_attribute<'a, 'b>(
    element: &'b JSXOpeningElement<'a>,
    name: &str,
) -> Option<&'b JSXAttribute<'a>> {
    attributes(element).find(|attribute| attribute_name(attribute) == Some(name))
}

/// `attribute.value.value` of a value written as a string, with its entities replaced. `None` for
/// `{'a'}`, which holds no `value` of its own.
pub fn string_value<'a>(attribute: &JSXAttribute<'a>) -> Option<Cow<'a, str>> {
    let Some(JSXAttributeValue::StringLiteral(literal)) = &attribute.value else { return None };
    let raw = literal.value.as_str()?;
    Some(if raw.contains('&') { Cow::Owned(decode_jsx(raw)) } else { Cow::Borrowed(raw) })
}

/// What `NodeAttributes` of the plugin holds for one attribute name.
pub enum NodeValue<'a, 'b> {
    /// The element has no such attribute, for which `value` of the original returns `true`.
    Absent,
    /// `<a b>`
    NoValue,
    /// `b="c"` or `b={'c'}`
    Text(Cow<'a, str>),
    Object(&'b ObjectExpression<'a>),
    /// Any other value, which is no string and has neither a `length` nor properties.
    Other,
}

/// `new NodeAttributes(node).value(name)`, where the last attribute of a name wins.
///
/// The rules about fonts and about Google Analytics call it.
pub fn node_value<'a, 'b>(element: &'b JSXOpeningElement<'a>, name: &str) -> NodeValue<'a, 'b> {
    let Some(attribute) =
        attributes(element).filter(|attribute| attribute_name(attribute) == Some(name)).last()
    else {
        return NodeValue::Absent;
    };
    match &attribute.value {
        None => NodeValue::NoValue,
        Some(JSXAttributeValue::StringLiteral(_)) => {
            string_value(attribute).map_or(NodeValue::Other, NodeValue::Text)
        }
        Some(JSXAttributeValue::ExpressionContainer(container)) => {
            match container.expression.as_expression().map(Expression::without_parentheses) {
                Some(Expression::StringLiteral(literal)) => literal
                    .value
                    .as_str()
                    .map_or(NodeValue::Other, |value| NodeValue::Text(Cow::Borrowed(value))),
                Some(Expression::ObjectExpression(object)) => NodeValue::Object(object),
                _ => NodeValue::Other,
            }
        }
        // The original throws on these
        Some(JSXAttributeValue::Element(_) | JSXAttributeValue::Fragment(_)) => NodeValue::Other,
    }
}

/// Every `import` that starts before `offset`, in source order, also those in a `declare module`.
/// The originals remember an import from the moment they pass it.
pub fn imports_before<'a, 'b>(
    program: &'b Program<'a>,
    offset: u32,
) -> Vec<&'b ImportDeclaration<'a>> {
    let mut imports = vec![];
    for_each_module_statement(&program.body, &mut |statement| {
        if let Statement::ImportDeclaration(import) = statement
            && import.span.start < offset
        {
            imports.push(&**import);
        }
    });
    imports
}

/// Calls `visit` with every statement that can be an `import` or an `export`, in source order.
pub fn for_each_module_statement<'a, 'b>(
    statements: &'b [Statement<'a>],
    visit: &mut impl FnMut(&'b Statement<'a>),
) {
    for statement in statements {
        visit(statement);
        match statement {
            Statement::TSExternalModuleDeclaration(module) => {
                if let Some(block) = &module.body {
                    for_each_module_statement(&block.body, visit);
                }
            }
            Statement::TSNamespaceDeclaration(namespace) => for_each_in_namespace(namespace, visit),
            Statement::TSGlobalDeclaration(global) => {
                for_each_module_statement(&global.body.body, visit);
            }
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::TSNamespaceDeclaration(namespace) => {
                    for_each_in_namespace(namespace, visit);
                }
                Declaration::TSExternalModuleDeclaration(module) => {
                    if let Some(block) = &module.body {
                        for_each_module_statement(&block.body, visit);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}

fn for_each_in_namespace<'a, 'b>(
    namespace: &'b TSNamespaceDeclaration<'a>,
    visit: &mut impl FnMut(&'b Statement<'a>),
) {
    match &namespace.body {
        TSNamespaceDeclarationBody::TSModuleBlock(block) => {
            for_each_module_statement(&block.body, visit);
        }
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
            for_each_in_namespace(inner, visit);
        }
    }
}

/// `node.specifiers` of an import.
pub fn specifiers<'a, 'b>(
    import: &'b ImportDeclaration<'a>,
) -> &'b [ImportDeclarationSpecifier<'a>] {
    import.specifiers.as_ref().map_or(&[], |specifiers| specifiers.as_slice())
}

/// The local name of the default import that the file last took from `source` before `offset`.
pub fn default_import_before<'a>(
    program: &Program<'a>,
    source: &str,
    offset: u32,
) -> Option<&'a str> {
    imports_before(program, offset)
        .into_iter()
        .filter(|import| import.source.value == source)
        .filter_map(|import| {
            specifiers(import).iter().find_map(|specifier| match specifier {
                ImportDeclarationSpecifier::ImportDefaultSpecifier(default) => {
                    Some(default.local.name.as_str())
                }
                _ => None,
            })
        })
        .last()
}

/// The local name of the first specifier of the last import of `source` before `offset`. The
/// originals throw on an import without specifiers.
pub fn first_import_before<'a>(
    program: &Program<'a>,
    source: &str,
    offset: u32,
) -> Option<&'a str> {
    imports_before(program, offset)
        .into_iter()
        .filter(|import| import.source.value == source)
        .filter_map(|import| Some(specifiers(import).first()?.local().name.as_str()))
        .last()
}

/// `dir` and `name` of `path.parse` of Node.js, for a path with `/` separators.
pub fn parse_path(path: &str) -> (&str, &str) {
    let (dir, base) = match path.rsplit_once('/') {
        Some(("", base)) => ("/", base),
        Some((dir, base)) => (dir, base),
        None => ("", path),
    };
    let name = match base.rfind('.') {
        Some(dot) if dot > 0 && base != ".." => &base[..dot],
        _ => base,
    };
    (dir, name)
}

/// What follows the first `pages` of the file name, up to the next one. `None` if that is empty.
/// Several originals call it `document` or `page`.
pub fn after_pages(filename: &str) -> Option<&str> {
    filename.split("pages").nth(1).filter(|part| !part.is_empty())
}

/// Whether that part of the file name is `_document` or `_document/index`.
pub fn is_document(part: &str) -> bool {
    let (dir, name) = parse_path(part);
    name.starts_with("_document") || (dir == "/_document" && name == "index")
}
