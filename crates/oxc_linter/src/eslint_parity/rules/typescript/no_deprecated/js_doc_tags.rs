//! `getJsDocTags` of TypeScript 6, as far as `@deprecated` needs it.
//!
//! TypeScript 7 only keeps a flag for deprecated declarations. The flag has no text, and it counts
//! every comment in front of a declaration instead of the last one.

use rustc_hash::FxHashMap;

use oxc_type_aware::{
    TypeServices,
    ast::{Kind, ModifierFlags, Node, Symbol, SymbolFlags},
    core::P,
    scanner,
};

use crate::eslint_parity::utils::type_utils::heritage_clauses;

/// What the rule needs to know about the tags of a symbol or signature.
#[derive(Default, Clone)]
struct Tags {
    is_some: bool,
    /// Text behind the first `@deprecated`.
    deprecated: Option<String>,
}

/// Reads tags, and keeps those of symbols since many names point to the same one.
pub struct TagReader<'c> {
    types: &'c TypeServices,
    /// `None` while the search for the tags is still open.
    symbols: FxHashMap<P<Symbol>, Option<Tags>>,
    /// Accessors whose search is still open.
    open_accessors: Vec<(P<Symbol>, Kind)>,
    /// Whether the search came back to where it started, as in `class A implements A`.
    is_endless: bool,
}

impl<'c> TagReader<'c> {
    pub fn new(types: &'c TypeServices) -> Self {
        Self { types, symbols: FxHashMap::default(), open_accessors: vec![], is_endless: false }
    }

    /// Text behind `@deprecated` for a symbol, or `None` without that tag.
    pub fn text_of_symbol(&mut self, symbol: P<Symbol>) -> Option<String> {
        let tags = self.of_symbol(symbol);
        self.finish(tags)
    }

    /// Text behind `@deprecated` for one overload or signature.
    pub fn text_of_declaration(&mut self, declaration: P<Node>) -> Option<String> {
        let tags = self.of_declarations(&[declaration]);
        self.finish(tags)
    }

    /// TypeScript overflows its stack in an endless search, and the original takes that as no tag.
    fn finish(&mut self, tags: Tags) -> Option<String> {
        if self.is_endless {
            self.is_endless = false;
            self.symbols.clear();
            return None;
        }
        tags.deprecated
    }

    /// `symbol.getJsDocTags(checker)`.
    fn of_symbol(&mut self, symbol: P<Symbol>) -> Tags {
        if let Some(tags) = self.symbols.get(&symbol) {
            self.is_endless |= tags.is_none();
            return tags.clone().unwrap_or_default();
        }
        self.symbols.insert(symbol, None);
        let tags = self.of_declarations(symbol.declarations());
        self.symbols.insert(symbol, Some(tags.clone()));
        tags
    }

    /// `symbol.getContextualJsDocTags(declaration, checker)`, for a getter or a setter.
    fn of_accessor(&mut self, symbol: P<Symbol>, kind: Kind) -> Tags {
        if self.open_accessors.contains(&(symbol, kind)) {
            self.is_endless = true;
            return Tags::default();
        }
        self.open_accessors.push((symbol, kind));
        let accessors: Vec<P<Node>> =
            symbol.declarations().iter().copied().filter(|it| it.kind() == kind).collect();
        let tags = self.of_declarations(&accessors);
        self.open_accessors.pop();
        // The tags of the other accessor are better than none
        if tags.is_some { tags } else { self.of_symbol(symbol) }
    }

    /// `getJsDocTagsOfDeclarations`. A member without tags gets those of the member it overrides.
    fn of_declarations(&mut self, declarations: &[P<Node>]) -> Tags {
        let mut tags = Tags::default();
        let mut inherits = false;
        for declaration in declarations {
            let own = tags_of(*declaration);
            inherits |=
                own.iter().any(|tag| matches!(tag.tag_name().text(), "inheritDoc" | "inheritdoc"));
            let has = |kinds: [Kind; 2]| own.iter().any(|tag| kinds.contains(&tag.kind()));
            // Such a comment declares a type of its own
            if has([Kind::JSDocTypedefTag, Kind::JSDocCallbackTag])
                && !has([Kind::JSDocParameterTag, Kind::JSDocReturnTag])
            {
                continue;
            }
            tags.is_some |= !own.is_empty();
            if tags.deprecated.is_none() {
                tags.deprecated = own
                    .iter()
                    .find(|tag| tag.kind() == Kind::JSDocDeprecatedTag)
                    .map(|tag| self.comment_text(*tag));
            }
        }
        if tags.is_some && !inherits {
            return tags;
        }
        let mut seen = vec![];
        for declaration in declarations {
            if let Some(inherited) = self.of_base(*declaration, &mut seen) {
                tags.is_some |= inherited.is_some;
                tags.deprecated = inherited.deprecated.or(tags.deprecated);
            }
        }
        tags
    }

    /// Tags of the member with the same name in a type that the class or interface extends.
    fn of_base(&mut self, declaration: P<Node>, seen: &mut Vec<P<Symbol>>) -> Option<Tags> {
        let mut owner = declaration.parent()?;
        if owner.kind() == Kind::Constructor {
            owner = owner.parent()?;
        }
        if !matches!(
            owner.kind(),
            Kind::InterfaceDeclaration | Kind::ClassDeclaration | Kind::ClassExpression
        ) {
            return None;
        }
        let is_static = declaration.modifier_flags().intersects(ModifierFlags::Static);
        let name = declaration.symbol()?.name();
        let bases = heritage_clauses(owner)
            .iter()
            .flat_map(|clause| clause.as_heritage_clause().types.get().nodes());
        for base in bases {
            let member = {
                let mut checker = self.types.checker();
                let mut ty = checker.get_type_at_location(*base);
                if is_static && let Some(symbol) = ty.symbol() {
                    ty = checker.get_type_of_symbol(symbol);
                }
                checker.get_property_of_type(ty, name)
            };
            let Some(member) = member.filter(|member| !seen.contains(member)) else { continue };
            seen.push(member);
            if matches!(declaration.kind(), Kind::GetAccessor | Kind::SetAccessor) {
                return Some(self.of_accessor(member, declaration.kind()));
            }
            // Nobody can tell which overload the member overrides
            if member.declarations().len() == 1 {
                return Some(self.of_symbol(member));
            }
        }
        None
    }

    /// Text behind `@deprecated`, with links as they are written.
    fn comment_text(&self, tag: P<Node>) -> String {
        let Some(comment) = tag.as_jsdoc_deprecated_tag().comment() else {
            return String::new();
        };
        comment
            .nodes()
            .iter()
            .map(|part| {
                if part.kind() == Kind::JSDocText {
                    part.text().to_string()
                } else {
                    self.link_text(*part)
                }
            })
            .collect()
    }

    /// `buildLinkParts`.
    fn link_text(&self, link: P<Node>) -> String {
        let (word, name, text) = match link.kind() {
            Kind::JSDocLink => ("link", link.as_jsdoc_link().name(), link.text()),
            Kind::JSDocLinkCode => ("linkcode", link.as_jsdoc_link_code().name(), link.text()),
            _ => ("linkplain", link.as_jsdoc_link_plain().name(), link.text()),
        };
        let Some(name) = name else { return format!("{{@{word} {text}}}") };
        let is_declared = {
            let mut checker = self.types.checker();
            let mut symbol = checker.get_symbol_at_location_exported(name);
            if let Some(alias) = symbol.filter(|it| it.flags().intersects(SymbolFlags::Alias)) {
                symbol = Some(checker.get_aliased_symbol(alias));
            }
            symbol.is_some_and(|symbol| !symbol.declarations().is_empty())
        };
        let (rest_of_name, text) = text.split_at(link_name_end(text));
        let name = format!("{}{rest_of_name}", scanner::get_text_of_node(name));
        let is_separated = text.starts_with('|');
        let separator =
            if !is_declared && (rest_of_name.is_empty() || is_separated && !name.ends_with(' ')) {
                " "
            } else {
                ""
            };
        let text = text.strip_prefix('|').map_or(text, |text| text.trim_start_matches(' '));
        format!("{{@{word} {name}{separator}{text}}}")
    }
}

/// `findLinkNameEnd`, where the name in a link such as `{@link https://a.b|text}` ends.
fn link_name_end(text: &str) -> usize {
    if text.starts_with("://") {
        return text.find('|').unwrap_or(text.len());
    }
    if text.starts_with("()") {
        return 2;
    }
    if text.starts_with('<') {
        let mut depth = 0;
        for (index, byte) in text.bytes().enumerate() {
            match byte {
                b'<' => depth += 1,
                b'>' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return index + 1;
            }
        }
    }
    0
}

/// `ts.getJSDocTags(node)`. A comment can stand in front of a statement around the declaration.
fn tags_of(host: P<Node>) -> Vec<P<Node>> {
    let mut tags = vec![];
    let has_initializer = matches!(
        host.kind(),
        Kind::VariableDeclaration
            | Kind::Parameter
            | Kind::BindingElement
            | Kind::PropertyDeclaration
            | Kind::PropertyAssignment
            | Kind::PropertySignature
            | Kind::EnumMember
    );
    if has_initializer && let Some(initializer) = host.initializer() {
        add_comment_tags(initializer, &mut tags);
    }
    let mut current = Some(host);
    while let Some(node) = current.filter(|node| node.parent().is_some()) {
        add_comment_tags(node, &mut tags);
        if node.kind() == Kind::Parameter {
            add_parameter_tags(node, &mut tags);
            break;
        }
        if node.kind() == Kind::TypeParameter {
            break;
        }
        current = next_comment_location(node);
    }
    tags
}

/// Adds the tags of the last comment in front of the node, the only one that counts.
fn add_comment_tags(node: P<Node>, tags: &mut Vec<P<Node>>) {
    let comment = node.jsdoc(None).last();
    if let Some(own) = comment.and_then(|comment| comment.as_jsdoc().tags) {
        tags.extend(own.nodes());
    }
}

/// Adds the `@param` tags of the function that belong to the parameter.
fn add_parameter_tags(parameter: P<Node>, tags: &mut Vec<P<Node>>) {
    let (Some(name), Some(function)) = (parameter.name(), parameter.parent()) else { return };
    let mut all = tags_of(function);
    all.retain(|tag| tag.kind() == Kind::JSDocParameterTag);
    if name.kind() == Kind::Identifier {
        all.retain(|tag| {
            let tag = tag.as_jsdoc_parameter_or_property_tag().name();
            tag.kind() == Kind::Identifier && tag.text() == name.text()
        });
        tags.extend(all);
    } else if let Some(index) = function.parameters().iter().position(|it| *it == parameter) {
        tags.extend(all.get(index));
    }
}

/// `getNextJSDocCommentLocation`.
fn next_comment_location(node: P<Node>) -> Option<P<Node>> {
    let parent = node.parent()?;
    let is_part_of_parent = match parent.kind() {
        Kind::PropertyAssignment
        | Kind::ExportAssignment
        | Kind::PropertyDeclaration
        | Kind::ReturnStatement => true,
        Kind::ExpressionStatement => node.kind() == Kind::PropertyAccessExpression,
        Kind::ModuleDeclaration => {
            parent.body().is_some_and(|body| body.kind() == Kind::ModuleDeclaration)
        }
        _ => false,
    };
    if is_part_of_parent || is_assignment(node) {
        return Some(parent);
    }
    let grandparent = parent.parent()?;
    if first_variable(grandparent) == Some(node) || is_assignment(parent) {
        return Some(grandparent);
    }
    grandparent.parent().filter(|statement| first_variable(*statement).is_some())
}

fn first_variable(statement: P<Node>) -> Option<P<Node>> {
    if statement.kind() != Kind::VariableStatement {
        return None;
    }
    let list = statement.as_variable_statement().declaration_list;
    list.as_variable_declaration_list().declarations.nodes().first().copied()
}

fn is_assignment(node: P<Node>) -> bool {
    node.kind() == Kind::BinaryExpression
        && node.as_binary_expression().operator_token.kind() == Kind::EqualsToken
}
