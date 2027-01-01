use std::borrow::Cow;

use convert_case::{Case, Casing};
use proc_macro2::{Ident, Span, TokenStream};
use quote::quote;
use rustc_hash::FxHashSet;

use crate::rules::RuleEntry;

/// Generate the RuleEnum and related code that replaces `declare_all_lint_rules!` macro.
pub fn generate_rules_enum(rule_entries: &[RuleEntry<'_>]) -> String {
    let header = quote! {
        #![expect(
            clippy::default_constructed_unit_structs,  // Many rules are unit structs
            clippy::wrong_self_convention,             // from_configuration takes &self
            clippy::missing_errors_doc,                // Generated code
            clippy::match_same_arms,                   // plugin_name() has many same-body arms
        )]
        #![expect(
            clippy::semicolon_if_nothing_returned,
            reason = "rustfmt puts a long match arm into braces, without a semicolon"
        )]
    };

    let use_statements = generate_use_statements(rule_entries);
    let imports = generate_imports();
    let rule_enum = generate_rule_enum(rule_entries);
    let id_constants = generate_id_constants(rule_entries);
    let rule_enum_impl = generate_rule_enum_impl(rule_entries);
    let trait_impls = generate_trait_impls();
    let rules_static = generate_rules_static(rule_entries);

    let tokens = quote! {
        #header

        #use_statements

        #imports

        #rule_enum

        #id_constants

        #rule_enum_impl

        #trait_impls

        #rules_static
    };

    // Prepend header comment as a string since `quote!` strips comments
    let header_comment =
        "// Auto-generated code, DO NOT EDIT DIRECTLY!\n// To regenerate: `cargo lintgen`\n\n";
    let eslint_parity_use_statements = generate_eslint_parity_use_statements(rule_entries);
    format!("{header_comment}{tokens}\n\n{eslint_parity_use_statements}")
}

/// The name that a rule gives its plugin, from the name of its folder.
///
/// A plugin of upstream is called like its folder. One that only the fork has gets the name that a config for
/// ESLint gives it. Once upstream ships such a plugin, our rules take the name of upstream, or `find_rule` would
/// not find them any more.
fn plugin_name<'a>(module: &'a str, upstream_plugins: &FxHashSet<&str>) -> Cow<'a, str> {
    if upstream_plugins.contains(module) {
        return Cow::Borrowed(module);
    }
    match module {
        "eslint_react" => Cow::Borrowed("@eslint-react"),
        "laststance_react_next" => Cow::Borrowed("@laststance/react-next"),
        _ => Cow::Owned(module.from_case(Case::Snake).to_case(Case::Kebab)),
    }
}

/// Create an identifier from a rule entry for the enum variant name.
/// e.g., `eslint::no_debugger` -> `EslintNoDebugger`
fn make_enum_ident(rule: &RuleEntry<'_>) -> Ident {
    let name = format!(
        "{}{}{}",
        if rule.is_eslint_parity { "EslintParity" } else { "" },
        rule.plugin_module_name.to_case(Case::Pascal),
        rule.variant_base_name().to_case(Case::Pascal)
    );
    Ident::new(&name, Span::call_site())
}

/// Create an identifier for the rule's ID constant.
/// e.g., `eslint::no_debugger` -> `ESLINT_NO_DEBUGGER_ID`
fn make_const_ident(rule: &RuleEntry<'_>) -> Ident {
    let name = format!(
        "{}{}_{}_ID",
        if rule.is_eslint_parity { "ESLINT_PARITY_" } else { "" },
        rule.plugin_module_name.to_case(Case::UpperSnake),
        rule.variant_base_name().to_case(Case::UpperSnake)
    );
    Ident::new(&name, Span::call_site())
}

/// Generate constants for rule IDs as consecutive integer literals.
fn generate_id_constants(rule_entries: &[RuleEntry<'_>]) -> TokenStream {
    let constants: Vec<TokenStream> = rule_entries
        .iter()
        .enumerate()
        .map(|(idx, rule)| {
            let const_name = make_const_ident(rule);
            quote! { const #const_name: usize = #idx; }
        })
        .collect();

    let upstream_rule_count = rule_entries.iter().filter(|rule| !rule.is_eslint_parity).count();

    quote! {
        #(#constants)*
        const UPSTREAM_RULE_COUNT: usize = #upstream_rule_count;
    }
}

fn generate_use_statements(rule_entries: &[RuleEntry<'_>]) -> TokenStream {
    let statements: Vec<TokenStream> = rule_entries
        .iter()
        // `generate_eslint_parity_use_statements` writes these
        .filter(|rule| !rule.is_eslint_parity)
        .map(|rule| {
            let plugin_module = Ident::new(rule.plugin_module_name, Span::call_site());
            let rule_module = Ident::new(rule.rule_module_name, Span::call_site());
            let rule_struct = Ident::new(&rule.rule_struct_name(), Span::call_site());
            let enum_name = make_enum_ident(rule);

            quote! {
                pub use crate::rules::#plugin_module::#rule_module::#rule_struct as #enum_name;
            }
        })
        .collect();

    quote! { #(#statements)* }
}

/// Lists the parity rules as text, one per line.
///
/// Some of these lines are longer than rustfmt allows and cannot be split. It would then leave the
/// whole list on one line, the upstream rules included.
fn generate_eslint_parity_use_statements(rule_entries: &[RuleEntry<'_>]) -> String {
    rule_entries
        .iter()
        .filter(|rule| rule.is_eslint_parity)
        .map(|rule| {
            format!(
                "#[rustfmt::skip]\npub use crate::eslint_parity::rules::{}::{}::{} as {};\n",
                rule.plugin_module_name,
                rule.rule_module_name,
                rule.rule_struct_name(),
                make_enum_ident(rule),
            )
        })
        .collect()
}

fn generate_imports() -> TokenStream {
    quote! {
        use crate::{
            context::{ContextHost, LintContext},
            rule::{Rule, RuleCategory, RuleFixMeta, RuleFlags, RuleMeta, RuleRunner, RuleRunFunctionsImplemented},
            timing::RuleTimingStat,
            AstNode
        };
        #[cfg(feature = "ruledocs")]
        use crate::rule::RuleInfo;
        use oxc_semantic::AstTypesBitset;
    }
}

fn generate_rule_enum(rule_entries: &[RuleEntry<'_>]) -> TokenStream {
    let variants: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { #enum_name(#enum_name) }
        })
        .collect();

    quote! {
        #[derive(Debug, Clone)]
        pub enum RuleEnum {
            #(#variants),*
        }
    }
}

fn generate_rule_enum_impl(rule_entries: &[RuleEntry<'_>]) -> TokenStream {
    let id_arms: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            let const_name = make_const_ident(rule);
            quote! { Self::#enum_name(_) => #const_name }
        })
        .collect();

    let rule_names: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            match &rule.alias {
                Some(alias) => quote! { #alias },
                None => quote! { #enum_name::NAME },
            }
        })
        .collect();
    let rule_count = rule_entries.len();

    let category_arms: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { Self::#enum_name(_) => #enum_name::CATEGORY }
        })
        .collect();

    let fix_arms: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { Self::#enum_name(_) => #enum_name::FIX }
        })
        .collect();

    let documentation_arms: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { Self::#enum_name(_) => #enum_name::documentation() }
        })
        .collect();

    let schema_arms: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { Self::#enum_name(_) => #enum_name::config_schema(generator).or_else(|| #enum_name::schema(generator)) }
        })
        .collect();

    let upstream_plugins: FxHashSet<&str> = rule_entries
        .iter()
        .filter(|rule| !rule.is_eslint_parity)
        .map(|rule| rule.plugin_module_name)
        .collect();
    let plugin_name_arms: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            let plugin_name = plugin_name(rule.plugin_module_name, &upstream_plugins);
            quote! { Self::#enum_name(_) => #plugin_name }
        })
        .collect();

    let from_configuration_arms: Vec<TokenStream> = rule_entries
        .iter()
        .filter(|rule| rule.has_custom_from_configuration)
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { Self::#enum_name(_) => Ok(Self::#enum_name(#enum_name::from_configuration(value)?)) }
        })
        .collect();

    let to_configuration_arms: Vec<TokenStream> = rule_entries
        .iter()
        .filter(|rule| rule.has_custom_to_configuration)
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { Self::#enum_name(rule) => rule.to_configuration() }
        })
        .collect();

    let run_arms: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { Self::#enum_name(rule) => rule.run(node, ctx) }
        })
        .collect();

    let run_once_arms: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { Self::#enum_name(rule) => rule.run_once(ctx) }
        })
        .collect();

    let should_run_arms: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { Self::#enum_name(rule) => rule.should_run(ctx) }
        })
        .collect();

    let flags_arms: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { Self::#enum_name(_) => #enum_name::FLAGS }
        })
        .collect();

    let version_arms: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { Self::#enum_name(_) => #enum_name::VERSION }
        })
        .collect();

    let info_arms: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { Self::#enum_name(_) => #enum_name::INFO }
        })
        .collect();

    let types_info_arms: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { Self::#enum_name(rule) => rule.types_info() }
        })
        .collect();

    let run_info_arms: Vec<TokenStream> = rule_entries
        .iter()
        .map(|rule| {
            let enum_name = make_enum_ident(rule);
            quote! { Self::#enum_name(rule) => rule.run_info() }
        })
        .collect();

    quote! {
        static RULE_NAMES: [&str; #rule_count] = [#(#rule_names),*];

        impl RuleEnum {
            pub fn id(&self) -> usize {
                match self {
                    #(#id_arms),*
                }
            }

            pub fn name(&self) -> &'static str {
                RULE_NAMES[self.id()]
            }

            pub fn category(&self) -> RuleCategory {
                match self {
                    #(#category_arms),*
                }
            }

            /// This [`Rule`]'s auto-fix capabilities.
            pub fn fix(&self) -> RuleFixMeta {
                match self {
                    #(#fix_arms),*
                }
            }

            #[cfg(feature = "ruledocs")]
            pub fn documentation(&self) -> Option<&'static str> {
                match self {
                    #(#documentation_arms),*
                }
            }

            #[cfg(feature = "ruledocs")]
            pub fn schema(&self, generator: &mut schemars::SchemaGenerator) -> Option<schemars::schema::Schema> {
                match self {
                    #(#schema_arms),*
                }
            }

            pub fn plugin_name(&self) -> &'static str {
                match self {
                    #(#plugin_name_arms),*
                }
            }

            pub fn from_configuration(&self, value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
                match self {
                    #(#from_configuration_arms,)*
                    _ => Ok(default_rule(self.id()).clone()),
                }
            }

            pub fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
                match self {
                    #(#to_configuration_arms,)*
                    _ => None,
                }
            }

            // The dispatch `match` has one arm per rule, so it is large. Keep it in a
            // single non-generic `#[inline(never)]` helper so the giant `match` is
            // emitted *once*, rather than being duplicated across both arms of the
            // `if TIMINGS` below *and* across both monomorphizations of the
            // `const TIMINGS: bool` parameter (i.e. up to 4 copies per dispatcher).
            // `--timing` is a cold diagnostic path, so paying one direct call on the
            // hot path to share the table is a good size trade.
            #[inline(never)]
            fn run_dispatch<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
                match self {
                    #(#run_arms),*
                }
            }

            pub(crate) fn run<'a, const TIMINGS: bool>(
                &self,
                node: &AstNode<'a>,
                ctx: &LintContext<'a>,
                timing_stat: Option<&mut RuleTimingStat>,
            ) {
                if TIMINGS {
                    timing_stat.expect("missing rule timing stat").time(|| self.run_dispatch(node, ctx));
                } else {
                    self.run_dispatch(node, ctx);
                }
            }

            #[inline(never)]
            fn run_once_dispatch(&self, ctx: &LintContext<'_>) {
                match self {
                    #(#run_once_arms),*
                }
            }

            pub(crate) fn run_once<const TIMINGS: bool>(
                &self,
                ctx: &LintContext<'_>,
                timing_stat: Option<&mut RuleTimingStat>,
            ) {
                if TIMINGS {
                    timing_stat.expect("missing rule timing stat").time(|| self.run_once_dispatch(ctx));
                } else {
                    self.run_once_dispatch(ctx);
                }
            }

            pub(crate) fn should_run(&self, ctx: &ContextHost) -> bool {
                match self {
                    #(#should_run_arms),*
                }
            }

            /// Whether this rule comes from `ESLINT_PARITY_RULES`. Their IDs follow the upstream ones.
            pub fn is_eslint_parity(&self) -> bool {
                self.id() >= UPSTREAM_RULE_COUNT
            }

            /// Flags describing this rule's capabilities.
            pub fn flags(&self) -> RuleFlags {
                match self {
                    #(#flags_arms),*
                }
            }

            pub fn is_tsgolint_rule(&self) -> bool {
                self.flags().contains(RuleFlags::IS_TSGOLINT_RULE)
            }

            /// Whether this rule is recommended.
            pub fn is_recommended(&self) -> bool {
                self.flags().contains(RuleFlags::IS_RECOMMENDED)
            }

            /// The version of oxlint in which this rule was first available.
            #[cfg(feature = "ruledocs")]
            pub fn version(&self) -> &'static str {
                match self {
                    #(#version_arms),*
                }
            }

            /// Whether this rule declares a configuration type.
            pub fn has_config(&self) -> bool {
                self.flags().contains(RuleFlags::HAS_CONFIG)
            }

            /// Additional information about this rule.
            #[cfg(feature = "ruledocs")]
            pub fn info(&self) -> RuleInfo {
                match self {
                    #(#info_arms),*
                }
            }

            /// A short, one-line summary of what this rule does.
            #[cfg(feature = "ruledocs")]
            pub fn short_description(&self) -> &'static str {
                self.info().short_description
            }

            pub fn types_info(&self) -> Option<&'static AstTypesBitset> {
                match self {
                    #(#types_info_arms),*
                }
            }

            pub fn run_info(&self) -> RuleRunFunctionsImplemented {
                match self {
                    #(#run_info_arms),*
                }
            }
        }
    }
}

fn generate_trait_impls() -> TokenStream {
    quote! {
        impl std::hash::Hash for RuleEnum {
            fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
                self.id().hash(state);
            }
        }

        impl PartialEq for RuleEnum {
            fn eq(&self, other: &Self) -> bool {
                self.id() == other.id()
            }
        }

        impl Eq for RuleEnum {}

        impl Ord for RuleEnum {
            fn cmp(&self, other: &Self) -> std::cmp::Ordering {
                self.id().cmp(&other.id())
            }
        }

        impl PartialOrd for RuleEnum {
            fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(other))
            }
        }
    }
}

fn generate_rules_static(rule_entries: &[RuleEntry<'_>]) -> TokenStream {
    let entries = |is_eslint_parity: bool| {
        rule_entries
            .iter()
            .filter(|rule| rule.is_eslint_parity == is_eslint_parity)
            .map(|rule| {
                let enum_name = make_enum_ident(rule);
                quote! { RuleEnum::#enum_name(#enum_name::default()) }
            })
            .collect::<Vec<TokenStream>>()
    };
    let upstream = entries(false);
    let eslint_parity = entries(true);

    quote! {
        pub static RULES: std::sync::LazyLock<Vec<RuleEnum>> = std::sync::LazyLock::new(|| vec![
            #(#upstream),*
        ]);

        /// Rules that report exactly what their ESLint original reports.
        pub static ESLINT_PARITY_RULES: std::sync::LazyLock<Vec<RuleEnum>> = std::sync::LazyLock::new(|| vec![
            #(#eslint_parity),*
        ]);

        /// IDs run through `RULES` first, then through `ESLINT_PARITY_RULES`.
        fn default_rule(id: usize) -> &'static RuleEnum {
            RULES.get(id).unwrap_or_else(|| &ESLINT_PARITY_RULES[id - RULES.len()])
        }
    }
}
