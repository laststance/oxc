use std::path::{Component, MAIN_SEPARATOR_STR, Path, PathBuf};

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use oxc_ast::{
    AstKind,
    ast::{ArrayExpression, BindingPattern, Declaration, Expression, ObjectExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::storybook::{find_property, is_literal, meta_object},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUninstalledAddons(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Path of the `package.json`, from the folder that the linter runs in.
    package_json_location: String,
    /// Addons to leave alone.
    ignore: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an addon in the Storybook config that `package.json` does not list.
    ///
    /// ### Why is this bad?
    ///
    /// The addon is not installed, or its name has a typo, so Storybook fails to start.
    ///
    /// ### Examples
    ///
    /// With `@storybook/addon-docs` in `package.json`, this is **incorrect**:
    /// ```js
    /// export default { addons: ['@storybook/addon-dosc'] };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export default { addons: ['@storybook/addon-docs'] };
    /// ```
    NoUninstalledAddons,
    storybook,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow addons that are not installed.",
);

impl Rule for NoUninstalledAddons {
    fn from_configuration(value: Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            // `module.exports = { addons: [] }`
            AstKind::AssignmentExpression(assignment) => {
                if let Expression::ObjectExpression(object) = assignment.right.without_parentheses()
                {
                    self.check_object(object, ctx);
                }
            }
            AstKind::ExportDefaultDeclaration(export) => {
                if let Some(object) = meta_object(export, node.scope_id(), ctx) {
                    self.check_object(object, ctx);
                }
            }
            // `export const addons = []`
            AstKind::ExportDeclaration(export) => {
                let Declaration::VariableDeclaration(declaration) = &export.declaration else {
                    return;
                };
                let addons = declaration.declarations.iter().find(|declarator| {
                    matches!(&declarator.id, BindingPattern::BindingIdentifier(id)
                        if id.name == "addons")
                });
                if let Some(Expression::ArrayExpression(addons)) = addons
                    .and_then(|declarator| declarator.init.as_ref())
                    .map(Expression::without_parentheses)
                {
                    self.check_addons(addons, ctx);
                }
            }
            _ => {}
        }
    }
}

/// An addon named in the config: its name, or `None` for a literal that is no string.
struct Addon {
    name: Option<String>,
    span: Span,
}

impl Addon {
    fn from_literal(literal: &Expression<'_>) -> Self {
        let name = match literal {
            Expression::StringLiteral(literal) => Some(literal.value.display().to_string()),
            _ => None,
        };
        Self { name, span: literal.span() }
    }
}

impl NoUninstalledAddons {
    fn check_object<'a>(&self, object: &ObjectExpression<'a>, ctx: &LintContext<'a>) {
        if let Some(Expression::ArrayExpression(addons)) =
            find_property(object, "addons").and_then(|property| property.value)
        {
            self.check_addons(addons, ctx);
        }
    }

    fn check_addons<'a>(&self, array: &ArrayExpression<'a>, ctx: &LintContext<'a>) {
        let project = Project::of(ctx);
        let location = match self.0.package_json_location.as_str() {
            "" => "./package.json",
            location => location,
        };
        let path = normalize(&project.cwd.join(location));
        // The original throws here, which stops ESLint with this text
        let Some(installed) = project.read(&path).and_then(|text| installed_packages(&text)) else {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "The provided path in your eslintrc.json - {} is not a valid path to a package.json file or your package.json file is not in the same folder as ESLint is running from.\n\nRead more at: https://github.com/storybookjs/storybook/blob/next/code/lib/eslint-plugin/docs/rules/no-uninstalled-addons.md",
                    path.display()
                ))
                .with_label(array.span),
            );
            return;
        };

        // Strings first, then the `name` of objects, as the original lists them
        let elements = || {
            array
                .elements
                .iter()
                .filter_map(|element| element.as_expression())
                .map(Expression::without_parentheses)
        };
        let strings = elements().filter(|element| is_literal(element)).map(Addon::from_literal);
        let objects = elements().filter_map(|element| {
            let Expression::ObjectExpression(object) = element else { return None };
            let name = find_property(object, "name")?.value.filter(|value| is_literal(value))?;
            Some(Addon::from_literal(name))
        });
        let addons: Vec<Addon> = strings.chain(objects).collect();
        // The original crashes on a name that is no string
        if addons.iter().any(|addon| addon.name.is_none()) {
            return;
        }

        let relative = relative_path(&project.cwd, &path);
        let folder = project.cwd.file_name().unwrap_or_default().to_string_lossy();
        // With no location, the original names the folder itself
        let relative =
            if self.0.package_json_location.is_empty() { String::new() } else { relative };
        for addon in &addons {
            let Some(name) = &addon.name else { continue };
            if is_local(name) || is_installed(name, &installed) || self.0.ignore.contains(name) {
                continue;
            }
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "The {name} is not installed in {folder}{MAIN_SEPARATOR_STR}{relative}. Did you forget to install it or is your package.json in a different location?"
                ))
                .with_label(addon.span),
            );
        }
    }
}

/// A path or a Windows drive, which no `package.json` lists.
fn is_local(addon: &str) -> bool {
    addon.starts_with(['.', '/', '\\'])
        // `/\w:.*/`
        || addon.as_bytes().windows(2).any(|pair| {
            (pair[0].is_ascii_alphanumeric() || pair[0] == b'_') && pair[1] == b':'
        })
}

fn is_installed(addon: &str, installed: &[String]) -> bool {
    let name = [".js", ".mjs", ".cjs"]
        .iter()
        .find_map(|extension| addon.strip_suffix(extension))
        .unwrap_or(addon);
    let name = name.strip_suffix("/register").unwrap_or(name);
    let name = name.strip_suffix("/preset").unwrap_or(name);
    installed.iter().any(|package| package == name)
}

/// The names in `dependencies` and `devDependencies`. `None` if the text is not valid JSON.
fn installed_packages(package_json: &str) -> Option<Vec<String>> {
    let json: Value = serde_json::from_str(package_json).ok()?;
    if json.is_null() {
        return None;
    }
    Some(
        ["dependencies", "devDependencies"]
            .iter()
            .filter_map(|key| json.get(key)?.as_object())
            .flat_map(|packages| packages.keys().cloned())
            .collect(),
    )
}

/// The folder that the linter runs in, and the files it reads there.
struct Project {
    cwd: PathBuf,
    /// What every file holds, for a recorded case of a test that mocks `fs`.
    mocked_file: Option<String>,
}

impl Project {
    /// Reads `settings.eslintParityCase` in the builds that run recorded cases, and no others,
    /// so that no user config can change where the rule looks.
    #[cfg_attr(
        not(any(test, feature = "eslint_parity_cases")),
        expect(unused_variables, reason = "only recorded cases read the settings")
    )]
    fn of(ctx: &LintContext<'_>) -> Self {
        #[cfg(any(test, feature = "eslint_parity_cases"))]
        if let Some(case) =
            ctx.settings().json.as_ref().and_then(|json| json.get("eslintParityCase"))
            && let (Some(cwd), Some(mocked_file)) = (
                case.get("cwd").and_then(Value::as_str),
                case.get("mockedFile").and_then(Value::as_str),
            )
        {
            return Self { cwd: cwd.into(), mocked_file: Some(mocked_file.to_string()) };
        }
        Self { cwd: std::env::current_dir().unwrap_or_default(), mocked_file: None }
    }

    fn read(&self, path: &Path) -> Option<String> {
        self.mocked_file.clone().or_else(|| std::fs::read_to_string(path).ok())
    }
}

/// Resolves `.` and `..` in the text of a path, as `path.resolve` of Node.js does.
fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            component => result.push(component),
        }
    }
    result
}

/// `path.relative` of Node.js, for two normalized absolute paths.
fn relative_path(from: &Path, to: &Path) -> String {
    let (from, to): (Vec<_>, Vec<_>) = (from.components().collect(), to.components().collect());
    let shared = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    std::iter::repeat_n("..".into(), from.len() - shared)
        .chain(to[shared..].iter().map(|component| component.as_os_str().to_string_lossy()))
        .collect::<Vec<_>>()
        .join(MAIN_SEPARATOR_STR)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUninstalledAddons>();
}

#[test]
fn reports_an_addon_that_the_package_json_on_disk_lacks() {
    use crate::eslint_parity::case::{Outcome, lint};

    // Arrange
    let folder = std::env::temp_dir().join(format!("no-uninstalled-addons-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("package.json"),
        r#"{ "devDependencies": { "storybook-addon-listed": "1.0.0" } }"#,
    )
    .unwrap();
    let case = serde_json::from_value(serde_json::json!({
        "plugin": "storybook",
        "rule": "no-uninstalled-addons",
        "code": "export default { addons: ['storybook-addon-listed', 'storybook-addon-absent'] };",
        "options": [{ "packageJsonLocation": folder.join("package.json") }],
        "cwd": folder,
        "path": "main.js",
        "eslint_parity": true,
    }))
    .unwrap();

    // Act
    let outcome = lint(&case);

    // Assert
    std::fs::remove_dir_all(&folder).unwrap();
    let Outcome::Reports { reports } = outcome else { panic!("{outcome:?}") };
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert!(
        reports[0].message.starts_with("The storybook-addon-absent is not installed in "),
        "{}",
        reports[0].message
    );
}
