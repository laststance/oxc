use cow_utils::CowUtils;
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::nextjs::element_name, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoImgElement;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the `<img>` element, except in a `<picture>` and in metadata image files.
    ///
    /// ### Why is this bad?
    ///
    /// `<Image />` of `next/image` sends smaller images, which load sooner.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <img src="/test.png" alt="Test" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Image src="/test.png" alt="Test" width={100} height={100} />
    /// ```
    NoImgElement,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow the `<img>` element.",
);

impl Rule for NoImgElement {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if element_name(&element.name) != Some("img") || element.attributes.is_empty() {
            return;
        }
        // `node.parent.parent.openingElement`
        let element_node = ctx.nodes().parent_node(node.id());
        if matches!(ctx.nodes().parent_kind(element_node.id()), AstKind::JSXElement(parent)
            if element_name(&parent.opening_element.name) == Some("picture"))
        {
            return;
        }
        if is_metadata_image(ctx) {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "Using `<img>` could result in slower LCP and higher bandwidth. Consider using `<Image />` from `next/image` or a custom image loader to automatically optimize images. This may incur additional usage or cost from your provider. See: https://nextjs.org/docs/messages/no-img-element",
            )
            .with_label(element.span),
        );
    }
}

/// Whether the file is an image route of the `app` folder, such as `app/icon.tsx`.
fn is_metadata_image(ctx: &LintContext<'_>) -> bool {
    let filename = ctx.file_path().to_string_lossy();
    let relative = filename.cow_replacen(ctx.cwd().to_string_lossy().as_ref(), "", 1);
    let relative = relative.strip_prefix('/').unwrap_or(&relative);
    // `/^(src\/)?app\//`
    if !relative.strip_prefix("src/").unwrap_or(relative).starts_with("app/") {
        return false;
    }
    // `/\/opengraph-image|twitter-image|icon\.\w+$/`, whose three parts stand on their own
    relative.contains("/opengraph-image")
        || relative.contains("twitter-image")
        || relative.rsplit_once("icon.").is_some_and(|(_, extension)| {
            !extension.is_empty()
                && extension.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoImgElement>();
}
