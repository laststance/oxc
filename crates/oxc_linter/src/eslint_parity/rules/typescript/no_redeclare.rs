use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        scope_manager::Identifier,
        typescript_extends_b::{RedeclareOptions, check_redeclarations},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoRedeclare(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    /// Whether a declaration of a built-in global is an error.
    builtin_globals: bool,
    /// Whether declarations that TypeScript merges are allowed.
    ignore_declaration_merge: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { builtin_globals: true, ignore_declaration_merge: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows declaring a name twice in one scope.
    ///
    /// ### Why is this bad?
    ///
    /// The reader cannot tell which declaration counts.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// var a = 1;
    /// var a = 2;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// interface A {}
    /// interface A {}
    /// ```
    NoRedeclare,
    typescript,
    pedantic,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow variable redeclaration.",
);

/// What ESTree calls the node around a declared name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    Class,
    Interface,
    Namespace,
    Function,
    /// A function without a body, which never counts.
    Signature,
    Enum,
    Other,
}

impl Rule for NoRedeclare {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let options =
            RedeclareOptions { builtin_globals: self.0.builtin_globals, is_core_rule: false };
        check_redeclarations(options, ctx, |identifiers| self.declarations(identifiers, ctx));
    }
}

fn owner(identifier: &Identifier, ctx: &LintContext) -> Owner {
    match ctx.nodes().parent_kind(identifier.node) {
        AstKind::Class(class) if class.is_declaration() => Owner::Class,
        AstKind::TSInterfaceDeclaration(_) => Owner::Interface,
        AstKind::TSNamespaceDeclaration(_) => Owner::Namespace,
        AstKind::Function(function) if function.body.is_none() => Owner::Signature,
        AstKind::Function(function) if function.is_declaration() => Owner::Function,
        AstKind::TSEnumDeclaration(_) => Owner::Enum,
        _ => Owner::Other,
    }
}

impl NoRedeclare {
    /// The declarations that count, so without the ones that merge with each other.
    fn declarations<'a>(
        &self,
        identifiers: &[Identifier<'a>],
        ctx: &LintContext<'a>,
    ) -> Vec<Identifier<'a>> {
        let owned: Vec<(Owner, Identifier<'a>)> = identifiers
            .iter()
            .map(|identifier| (owner(identifier, ctx), *identifier))
            .filter(|(owner, _)| *owner != Owner::Signature)
            .collect();
        let all = || owned.iter().map(|(_, identifier)| *identifier).collect();
        if !self.0.ignore_declaration_merge || owned.len() < 2 {
            return all();
        }
        let every = |kinds: &[Owner]| owned.iter().all(|(owner, _)| kinds.contains(owner));
        if every(&[Owner::Interface]) || every(&[Owner::Namespace]) {
            return vec![];
        }
        // A class, a function or an enum may merge with namespaces, but only one of it
        let merged = [
            (Owner::Class, &[Owner::Class, Owner::Interface, Owner::Namespace][..]),
            (Owner::Function, &[Owner::Function, Owner::Namespace]),
            (Owner::Enum, &[Owner::Enum, Owner::Namespace]),
        ];
        for (main, kinds) in merged {
            if every(kinds) {
                let mains: Vec<_> = owned
                    .iter()
                    .filter(|(owner, _)| *owner == main)
                    .map(|(_, identifier)| *identifier)
                    .collect();
                return if mains.len() == 1 { vec![] } else { mains };
            }
        }
        all()
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRedeclare>();
}
