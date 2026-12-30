//! Helpers that mirror ESLint's `astUtils`, shared by the rules about spacing and blocks.

use std::borrow::Cow;

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Expression, FunctionType, SwitchCase},
};
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{AstNode, context::LintContext, eslint_parity::SourceCode};

/// Whether `right` starts on the line where `left` ends, `astUtils.isTokenOnSameLine`.
///
/// Spacing rules call it to leave line breaks to other rules.
///
/// @param left - Span of the earlier token, comment or node.
/// @param right - Span of the later token, comment or node.
pub fn is_token_on_same_line(source_code: &SourceCode<'_>, left: Span, right: Span) -> bool {
    source_code.is_same_line(left.end, right.start)
}

/// The `:` that ends the label of a `case` or `default`, `astUtils.getSwitchCaseColonToken`.
///
/// Rules that treat case blocks call it to tell this colon from any other.
pub fn switch_case_colon<'c>(
    source_code: &SourceCode<'c>,
    case: &SwitchCase<'_>,
) -> Option<&'c Token> {
    match &case.test {
        // The test can hold colons of its own, for example in `a ? b : c`
        Some(test) => source_code.token_after_of(test.span().end, Kind::Colon),
        None => source_code.tokens_in(case.span).get(1),
    }
}

/// Whether the espree tokenizer calls this a `Keyword`, `astUtils.isKeywordToken`.
///
/// `true`, `false`, `null` and names such as `async` or `await` are not keywords there.
pub fn is_keyword_token(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Break
            | Kind::Case
            | Kind::Catch
            | Kind::Class
            | Kind::Const
            | Kind::Continue
            | Kind::Debugger
            | Kind::Default
            | Kind::Delete
            | Kind::Do
            | Kind::Else
            | Kind::Export
            | Kind::Extends
            | Kind::Finally
            | Kind::For
            | Kind::Function
            | Kind::If
            | Kind::Import
            | Kind::In
            | Kind::Instanceof
            | Kind::Let
            | Kind::New
            | Kind::Return
            | Kind::Static
            | Kind::Super
            | Kind::Switch
            | Kind::This
            | Kind::Throw
            | Kind::Try
            | Kind::Typeof
            | Kind::Var
            | Kind::Void
            | Kind::While
            | Kind::With
            | Kind::Yield
    )
}

/// Whether espree calls the token a `Punctuator`.
pub fn is_punctuator(kind: Kind) -> bool {
    kind as u8 >= Kind::Colon as u8 && kind as u8 <= Kind::QuestionDot as u8
}

/// Whether the token is a part of a template literal, `Template` in espree.
pub fn is_template(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::NoSubstitutionTemplate
            | Kind::TemplateHead
            | Kind::TemplateMiddle
            | Kind::TemplateTail
    )
}

/// Whether two tokens can touch without changing their meaning, `astUtils.canTokensBeAdjacent`.
///
/// Fixes call it before they join a token to the next one.
///
/// @param right_kind - Kind of the token on the right, or `None` for a comment.
pub fn can_tokens_be_adjacent(
    left_kind: Kind,
    left: &str,
    right_kind: Option<Kind>,
    right: &str,
) -> bool {
    let right_is_punctuator = right_kind.is_some_and(is_punctuator);
    if is_punctuator(left_kind) || right_is_punctuator {
        if is_punctuator(left_kind) && right_is_punctuator {
            let both = |signs: [&str; 2]| signs.contains(&left) && signs.contains(&right);
            return !(both(["+", "++"]) || both(["-", "--"]));
        }
        if left == "/" && is_punctuator(left_kind) {
            return !matches!(right_kind, None | Some(Kind::RegExp));
        }
        return true;
    }
    let is_quoted = |kind: Kind| kind == Kind::Str || is_template(kind);
    is_quoted(left_kind)
        || right_kind.is_some_and(is_quoted)
        || (!left_kind.is_number()
            && right_kind.is_some_and(Kind::is_number)
            && right.starts_with('.'))
        || right_kind.is_none()
        || right_kind == Some(Kind::PrivateIdentifier)
}

/// The sides of a `*` that want a space, for the two star spacing rules.
#[derive(Debug, Clone, Copy)]
pub struct Sides {
    pub before: bool,
    pub after: bool,
}

impl Sides {
    /// Replaces the sides that a config sets.
    pub fn with(self, before: Option<bool>, after: Option<bool>) -> Self {
        Self { before: before.unwrap_or(self.before), after: after.unwrap_or(self.after) }
    }
}

/// The named styles that both star spacing rules accept.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum StarPreset {
    Before,
    After,
    Both,
    Neither,
}

impl StarPreset {
    /// The sides that the name stands for. Both star spacing rules call it for a string option.
    pub fn sides(self) -> Sides {
        let (before, after) = match self {
            Self::Before => (true, false),
            Self::After => (false, true),
            Self::Both => (true, true),
            Self::Neither => (false, false),
        };
        Sides { before, after }
    }
}

/// A node of the ESTree that ESLint walks: its `type` and `range`.
pub type EstreeNode = (Cow<'static, str>, Span);

/// Adds the ESTree nodes that an Oxc node stands for, under ESLint's type names and ranges.
///
/// Rules that call `sourceCode.getNodeByRangeIndex` need it. Oxc names and nests some nodes
/// differently, and ESTree has no node for parentheses or parameter lists.
pub fn push_estree_nodes<'a>(
    node: &AstNode<'a>,
    ctx: &LintContext<'a>,
    nodes: &mut Vec<EstreeNode>,
) {
    let span = node.kind().span();
    let name: &'static str = match node.kind() {
        AstKind::TSQualifiedName(_) if is_heritage_member(node, ctx) => "MemberExpression",
        AstKind::ParenthesizedExpression(_)
        | AstKind::Elision(_)
        | AstKind::Hashbang(_)
        | AstKind::CatchParameter(_)
        | AstKind::FormalParameters(_)
        | AstKind::WithClause(_) => {
            // A typed name ends after its type annotation in ESTree
            if let AstKind::CatchParameter(parameter) = node.kind()
                && parameter.type_annotation.is_some()
            {
                push_pattern(&parameter.pattern, span, nodes);
            }
            return;
        }
        AstKind::IdentifierName(_)
        | AstKind::IdentifierReference(_)
        | AstKind::BindingIdentifier(_)
        | AstKind::LabelIdentifier(_)
        | AstKind::TSIndexSignatureName(_)
        | AstKind::TSThisParameter(_) => "Identifier",
        AstKind::BooleanLiteral(_)
        | AstKind::NullLiteral(_)
        | AstKind::NumericLiteral(_)
        | AstKind::StringLiteral(_)
        | AstKind::BigIntLiteral(_)
        | AstKind::RegExpLiteral(_) => "Literal",
        AstKind::ObjectProperty(_)
        | AstKind::ObjectMethodProperty(_)
        | AstKind::BindingProperty(_)
        | AstKind::AssignmentTargetPropertyIdentifier(_)
        | AstKind::AssignmentTargetPropertyProperty(_) => "Property",
        AstKind::ComputedMemberExpression(_)
        | AstKind::StaticMemberExpression(_)
        | AstKind::PrivateFieldExpression(_) => "MemberExpression",
        AstKind::ImportMeta(_) | AstKind::NewTarget(_) => "MetaProperty",
        AstKind::PrivateInExpression(_) => "BinaryExpression",
        AstKind::ArrayAssignmentTarget(_) => "ArrayPattern",
        AstKind::ObjectAssignmentTarget(_) => "ObjectPattern",
        AstKind::AssignmentTargetRest(_)
        | AstKind::BindingRestElement(_)
        | AstKind::FormalParameterRest(_) => "RestElement",
        AstKind::AssignmentTargetWithDefault(_) => "AssignmentPattern",
        AstKind::Directive(_) => "ExpressionStatement",
        AstKind::FunctionBody(_) => "BlockStatement",
        AstKind::ExportDeclaration(_) | AstKind::ExportFromDeclaration(_) => {
            "ExportNamedDeclaration"
        }
        AstKind::TSExternalModuleDeclaration(_)
        | AstKind::TSNamespaceDeclaration(_)
        | AstKind::TSGlobalDeclaration(_) => "TSModuleDeclaration",
        AstKind::TSImportTypeQualifiedName(_) => "TSQualifiedName",
        AstKind::Function(function) => match function.r#type {
            FunctionType::FunctionDeclaration => "FunctionDeclaration",
            FunctionType::FunctionExpression => "FunctionExpression",
            FunctionType::TSDeclareFunction => "TSDeclareFunction",
            FunctionType::TSEmptyBodyFunctionExpression => "TSEmptyBodyFunctionExpression",
        },
        AstKind::Class(class) if class.is_expression() => "ClassExpression",
        AstKind::Class(_) => "ClassDeclaration",
        AstKind::MethodDefinition(method) if method.r#type.is_abstract() => {
            "TSAbstractMethodDefinition"
        }
        AstKind::PropertyDefinition(property) if property.r#type.is_abstract() => {
            "TSAbstractPropertyDefinition"
        }
        AstKind::AccessorProperty(property) if property.r#type.is_abstract() => {
            "TSAbstractAccessorProperty"
        }
        // ESTree includes the backtick, `}` or `${` around the text
        AstKind::TemplateElement(element) => {
            let end = span.end + if element.tail { 1 } else { 2 };
            nodes.push(("TemplateElement".into(), Span::new(span.start - 1, end)));
            return;
        }
        AstKind::VariableDeclarator(declarator) => {
            nodes.push(("VariableDeclarator".into(), span));
            if let Some(annotation) = &declarator.type_annotation {
                let typed = Span::new(declarator.id.span().start, annotation.span.end);
                push_pattern(&declarator.id, typed, nodes);
            }
            return;
        }
        // Only a default value or a modifier makes a parameter a node of its own
        AstKind::FormalParameter(parameter) => {
            if parameter.accessibility.is_some() || parameter.readonly || parameter.r#override {
                nodes.push(("TSParameterProperty".into(), span));
            }
            if parameter.initializer.is_some() {
                let pattern = Span::new(parameter.pattern.span().start, span.end);
                nodes.push(("AssignmentPattern".into(), pattern));
            } else if parameter.type_annotation.is_some() {
                push_pattern(&parameter.pattern, span, nodes);
            }
            return;
        }
        // The rest have the same name in both trees
        kind => {
            nodes.push((format!("{:?}", kind.ty()).into(), span));
            return;
        }
    };
    nodes.push((name.into(), span));
}

/// Adds a destructuring pattern or a name under a range that includes its type annotation.
fn push_pattern(pattern: &BindingPattern<'_>, span: Span, nodes: &mut Vec<EstreeNode>) {
    let name = match pattern {
        BindingPattern::BindingIdentifier(_) => "Identifier",
        BindingPattern::ObjectPattern(_) => "ObjectPattern",
        BindingPattern::ArrayPattern(_) => "ArrayPattern",
        BindingPattern::AssignmentPattern(_) => "AssignmentPattern",
    };
    nodes.push((name.into(), span));
}

/// Whether the source text of a number is a plain integer, `astUtils.isDecimalInteger`.
///
/// Fixes call it, because a `.` right after such a number reads as a decimal point.
pub fn is_decimal_integer(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    match bytes {
        [b'0'] => true,
        // `08` and `019` are decimal, `07` is octal
        [b'0', rest @ ..] => {
            rest.iter().all(u8::is_ascii_digit) && rest.iter().any(|digit| *digit >= b'8')
        }
        [b'1'..=b'9', rest @ ..] => {
            // Digits, with single `_` between them
            let mut after_separator = false;
            rest.iter().all(|byte| {
                let is_fine = byte.is_ascii_digit() || (*byte == b'_' && !after_separator);
                after_separator = *byte == b'_';
                is_fine
            }) && !after_separator
        }
        _ => false,
    }
}

/// Whether ESTree has a `MemberExpression` where Oxc has a qualified name: `implements A.B`.
///
/// `typescript-estree` reads the names after `implements` and an interface's `extends` as
/// expressions.
pub fn is_heritage_member<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    matches!(node.kind(), AstKind::TSQualifiedName(_))
        && ctx
            .nodes()
            .ancestor_kinds(node.id())
            .find(|kind| !matches!(kind, AstKind::TSQualifiedName(_)))
            .is_some_and(|kind| {
                matches!(kind, AstKind::TSClassImplements(_) | AstKind::TSInterfaceHeritage(_))
            })
}

/// The parts of an ESTree `MemberExpression`.
pub struct Member<'n, 'a> {
    /// The whole expression.
    pub span: Span,
    /// The object, without the parentheses that ESTree does not count.
    pub object: Span,
    /// The object as an expression. A qualified name has none.
    pub object_expression: Option<&'n Expression<'a>>,
    /// The property, inside the brackets if computed.
    pub property: Span,
    pub computed: bool,
    pub optional: bool,
}

/// Reads a node as an ESTree `MemberExpression`, whichever of Oxc's four node kinds holds it.
///
/// Rules with a `MemberExpression` listener call it for every node.
pub fn member_expression<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> Option<Member<'a, 'a>> {
    let member = |span, object: &'a Expression<'a>, property, computed, optional| {
        let inner = object.without_parentheses();
        Member {
            span,
            object: inner.span(),
            object_expression: Some(inner),
            property,
            computed,
            optional,
        }
    };
    Some(match node.kind() {
        AstKind::StaticMemberExpression(expression) => member(
            expression.span,
            &expression.object,
            expression.property.span,
            false,
            expression.optional,
        ),
        AstKind::PrivateFieldExpression(expression) => member(
            expression.span,
            &expression.object,
            expression.field.span,
            false,
            expression.optional,
        ),
        AstKind::ComputedMemberExpression(expression) => member(
            expression.span,
            &expression.object,
            expression.expression.without_parentheses().span(),
            true,
            expression.optional,
        ),
        AstKind::TSQualifiedName(name) if is_heritage_member(node, ctx) => Member {
            span: name.span,
            object: name.left.span(),
            object_expression: None,
            property: name.right.span,
            computed: false,
            optional: false,
        },
        _ => return None,
    })
}

/// Whether `(` comes right before the node and `)` right after it, `astUtils.isParenthesised`.
///
/// Any parentheses count, also the ones of a call or an `if`.
///
/// @param span - Span of the node without its own parentheses.
pub fn is_parenthesised(source_code: &SourceCode<'_>, span: Span) -> bool {
    source_code.token_before(span.start).is_some_and(|token| token.kind() == Kind::LParen)
        && source_code.token_after(span.end).is_some_and(|token| token.kind() == Kind::RParen)
}

/// Rewrites a pattern of a JavaScript `u` regular expression for the `regex` crate.
///
/// Rules with a pattern option call it, because `\d`, `\w` and `\b` cover only ASCII in
/// JavaScript. Lookarounds and backreferences stay unsupported.
pub fn javascript_regex(pattern: &str) -> String {
    let mut rewritten = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    let mut in_class = false;
    while let Some(char) = chars.next() {
        match char {
            '\\' => {
                let Some(escaped) = chars.next() else {
                    rewritten.push(char);
                    break;
                };
                let replacement = match escaped {
                    'd' => "[0-9]",
                    'D' => "[^0-9]",
                    'w' => "[0-9A-Za-z_]",
                    'W' => "[^0-9A-Za-z_]",
                    's' => "[\\s\\x{feff}]",
                    'S' => "[^\\s\\x{feff}]",
                    'b' if !in_class => "(?-u:\\b)",
                    'B' if !in_class => "(?-u:\\B)",
                    _ => {
                        rewritten.push(char);
                        rewritten.push(escaped);
                        continue;
                    }
                };
                rewritten.push_str(replacement);
            }
            // A `[` inside a class is a plain character in JavaScript
            '[' if in_class => rewritten.push_str("\\["),
            '[' => {
                in_class = true;
                rewritten.push(char);
            }
            ']' => {
                in_class = false;
                rewritten.push(char);
            }
            _ => rewritten.push(char),
        }
    }
    rewritten
}
