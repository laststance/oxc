use std::{borrow::Cow, sync::LazyLock};

use cow_utils::CowUtils;
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{JSXAttribute, JSXAttributeItem, JSXAttributeName, JSXElementName, JSXOpeningElement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::react::react_version,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUnknownProperty(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Names of props to leave alone.
    ignore: Vec<String>,
    /// Report `data-*` props with capital letters.
    require_data_lowercase: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows props that the DOM does not know, such as `class` on a `<div>`.
    ///
    /// ### Why is this bad?
    ///
    /// React ignores such a prop or warns about it, so the element lacks what it should have.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div class="hello">Hello World</div>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div className="hello">Hello World</div>;
    /// ```
    NoUnknownProperty,
    react,
    restriction,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow unknown DOM properties.",
);

// The tables below are those of the original, copied by a script.
/// HTML attributes and what React calls them.
const DOM_ATTRIBUTE_NAMES: &[(&str, &str)] = &[
    ("accept-charset", "acceptCharset"),
    ("class", "className"),
    ("http-equiv", "httpEquiv"),
    ("crossorigin", "crossOrigin"),
    ("for", "htmlFor"),
    ("nomodule", "noModule"),
];

/// Props that only some elements have.
const ATTRIBUTE_TAGS_MAP: &[(&str, &[&str])] = &[
    ("abbr", &["th", "td"]),
    ("charset", &["meta"]),
    ("checked", &["input"]),
    ("crossOrigin", &["script", "img", "video", "audio", "link", "image"]),
    ("displaystyle", &["math"]),
    ("download", &["a", "area"]),
    (
        "fill",
        &[
            "altGlyph",
            "circle",
            "ellipse",
            "g",
            "line",
            "marker",
            "mask",
            "path",
            "polygon",
            "polyline",
            "rect",
            "svg",
            "symbol",
            "text",
            "textPath",
            "tref",
            "tspan",
            "use",
            "animate",
            "animateColor",
            "animateMotion",
            "animateTransform",
            "set",
        ],
    ),
    ("focusable", &["svg"]),
    ("imageSizes", &["link"]),
    ("imageSrcSet", &["link"]),
    ("property", &["meta"]),
    ("viewBox", &["marker", "pattern", "svg", "symbol", "view"]),
    ("as", &["link"]),
    (
        "align",
        &[
            "applet", "caption", "col", "colgroup", "hr", "iframe", "img", "table", "tbody", "td",
            "tfoot", "th", "thead", "tr",
        ],
    ),
    ("valign", &["tr", "td", "th", "thead", "tbody", "tfoot", "colgroup", "col"]),
    ("noModule", &["script"]),
    ("onAbort", &["audio", "video"]),
    ("onCancel", &["dialog"]),
    ("onCanPlay", &["audio", "video"]),
    ("onCanPlayThrough", &["audio", "video"]),
    ("onClose", &["dialog"]),
    ("onDurationChange", &["audio", "video"]),
    ("onEmptied", &["audio", "video"]),
    ("onEncrypted", &["audio", "video"]),
    ("onEnded", &["audio", "video"]),
    ("onError", &["audio", "video", "img", "link", "source", "script", "picture", "iframe"]),
    ("onLoad", &["script", "img", "link", "picture", "iframe", "object", "source"]),
    ("onLoadedData", &["audio", "video"]),
    ("onLoadedMetadata", &["audio", "video"]),
    ("onLoadStart", &["audio", "video"]),
    ("onPause", &["audio", "video"]),
    ("onPlay", &["audio", "video"]),
    ("onPlaying", &["audio", "video"]),
    ("onProgress", &["audio", "video"]),
    ("onRateChange", &["audio", "video"]),
    ("onResize", &["audio", "video"]),
    ("onSeeked", &["audio", "video"]),
    ("onSeeking", &["audio", "video"]),
    ("onStalled", &["audio", "video"]),
    ("onSuspend", &["audio", "video"]),
    ("onTimeUpdate", &["audio", "video"]),
    ("onVolumeChange", &["audio", "video"]),
    ("onWaiting", &["audio", "video"]),
    ("autoPictureInPicture", &["video"]),
    ("controls", &["audio", "video"]),
    ("controlsList", &["audio", "video"]),
    ("disablePictureInPicture", &["video"]),
    ("disableRemotePlayback", &["audio", "video"]),
    ("loop", &["audio", "video"]),
    ("muted", &["audio", "video"]),
    ("playsInline", &["video"]),
    ("allowFullScreen", &["iframe", "video"]),
    ("webkitAllowFullScreen", &["iframe", "video"]),
    ("mozAllowFullScreen", &["iframe", "video"]),
    ("poster", &["video"]),
    ("preload", &["audio", "video"]),
    ("scrolling", &["iframe"]),
    ("returnValue", &["dialog"]),
    ("webkitDirectory", &["input"]),
    ("shadowrootmode", &["template"]),
    ("shadowrootclonable", &["template"]),
    ("shadowrootdelegatesfocus", &["template"]),
    ("shadowrootserializable", &["template"]),
    ("transform-origin", &["rect"]),
];

/// SVG attributes and what React calls them.
const SVGDOM_ATTRIBUTE_NAMES: &[(&str, &str)] = &[
    ("accent-height", "accentHeight"),
    ("alignment-baseline", "alignmentBaseline"),
    ("arabic-form", "arabicForm"),
    ("baseline-shift", "baselineShift"),
    ("cap-height", "capHeight"),
    ("clip-path", "clipPath"),
    ("clip-rule", "clipRule"),
    ("color-interpolation", "colorInterpolation"),
    ("color-interpolation-filters", "colorInterpolationFilters"),
    ("color-profile", "colorProfile"),
    ("color-rendering", "colorRendering"),
    ("dominant-baseline", "dominantBaseline"),
    ("enable-background", "enableBackground"),
    ("fill-opacity", "fillOpacity"),
    ("fill-rule", "fillRule"),
    ("flood-color", "floodColor"),
    ("flood-opacity", "floodOpacity"),
    ("font-family", "fontFamily"),
    ("font-size", "fontSize"),
    ("font-size-adjust", "fontSizeAdjust"),
    ("font-stretch", "fontStretch"),
    ("font-style", "fontStyle"),
    ("font-variant", "fontVariant"),
    ("font-weight", "fontWeight"),
    ("glyph-name", "glyphName"),
    ("glyph-orientation-horizontal", "glyphOrientationHorizontal"),
    ("glyph-orientation-vertical", "glyphOrientationVertical"),
    ("horiz-adv-x", "horizAdvX"),
    ("horiz-origin-x", "horizOriginX"),
    ("image-rendering", "imageRendering"),
    ("letter-spacing", "letterSpacing"),
    ("lighting-color", "lightingColor"),
    ("marker-end", "markerEnd"),
    ("marker-mid", "markerMid"),
    ("marker-start", "markerStart"),
    ("overline-position", "overlinePosition"),
    ("overline-thickness", "overlineThickness"),
    ("paint-order", "paintOrder"),
    ("panose-1", "panose1"),
    ("pointer-events", "pointerEvents"),
    ("rendering-intent", "renderingIntent"),
    ("shape-rendering", "shapeRendering"),
    ("stop-color", "stopColor"),
    ("stop-opacity", "stopOpacity"),
    ("strikethrough-position", "strikethroughPosition"),
    ("strikethrough-thickness", "strikethroughThickness"),
    ("stroke-dasharray", "strokeDasharray"),
    ("stroke-dashoffset", "strokeDashoffset"),
    ("stroke-linecap", "strokeLinecap"),
    ("stroke-linejoin", "strokeLinejoin"),
    ("stroke-miterlimit", "strokeMiterlimit"),
    ("stroke-opacity", "strokeOpacity"),
    ("stroke-width", "strokeWidth"),
    ("text-anchor", "textAnchor"),
    ("text-decoration", "textDecoration"),
    ("text-rendering", "textRendering"),
    ("underline-position", "underlinePosition"),
    ("underline-thickness", "underlineThickness"),
    ("unicode-bidi", "unicodeBidi"),
    ("unicode-range", "unicodeRange"),
    ("units-per-em", "unitsPerEm"),
    ("v-alphabetic", "vAlphabetic"),
    ("v-hanging", "vHanging"),
    ("v-ideographic", "vIdeographic"),
    ("v-mathematical", "vMathematical"),
    ("vector-effect", "vectorEffect"),
    ("vert-adv-y", "vertAdvY"),
    ("vert-origin-x", "vertOriginX"),
    ("vert-origin-y", "vertOriginY"),
    ("word-spacing", "wordSpacing"),
    ("writing-mode", "writingMode"),
    ("x-height", "xHeight"),
    ("xlink:actuate", "xlinkActuate"),
    ("xlink:arcrole", "xlinkArcrole"),
    ("xlink:href", "xlinkHref"),
    ("xlink:role", "xlinkRole"),
    ("xlink:show", "xlinkShow"),
    ("xlink:title", "xlinkTitle"),
    ("xlink:type", "xlinkType"),
    ("xml:base", "xmlBase"),
    ("xml:lang", "xmlLang"),
    ("xml:space", "xmlSpace"),
];

/// Props of one word.
const DOM_PROPERTY_NAMES_ONE_WORD: &[&str] = &[
    "dir",
    "draggable",
    "hidden",
    "id",
    "lang",
    "nonce",
    "part",
    "slot",
    "style",
    "title",
    "translate",
    "inert",
    "accept",
    "action",
    "allow",
    "alt",
    "as",
    "async",
    "buffered",
    "capture",
    "challenge",
    "cite",
    "code",
    "cols",
    "content",
    "coords",
    "csp",
    "data",
    "decoding",
    "default",
    "defer",
    "disabled",
    "form",
    "headers",
    "height",
    "high",
    "href",
    "icon",
    "importance",
    "integrity",
    "kind",
    "label",
    "language",
    "loading",
    "list",
    "loop",
    "low",
    "manifest",
    "max",
    "media",
    "method",
    "min",
    "multiple",
    "muted",
    "name",
    "open",
    "optimum",
    "pattern",
    "ping",
    "placeholder",
    "poster",
    "preload",
    "profile",
    "rel",
    "required",
    "reversed",
    "role",
    "rows",
    "sandbox",
    "scope",
    "seamless",
    "selected",
    "shape",
    "size",
    "sizes",
    "span",
    "src",
    "start",
    "step",
    "summary",
    "target",
    "type",
    "value",
    "width",
    "wmode",
    "wrap",
    "accumulate",
    "additive",
    "alphabetic",
    "amplitude",
    "ascent",
    "azimuth",
    "bbox",
    "begin",
    "bias",
    "by",
    "clip",
    "color",
    "cursor",
    "cx",
    "cy",
    "d",
    "decelerate",
    "descent",
    "direction",
    "display",
    "divisor",
    "dur",
    "dx",
    "dy",
    "elevation",
    "end",
    "exponent",
    "fill",
    "filter",
    "format",
    "from",
    "fr",
    "fx",
    "fy",
    "g1",
    "g2",
    "hanging",
    "height",
    "hreflang",
    "ideographic",
    "in",
    "in2",
    "intercept",
    "k",
    "k1",
    "k2",
    "k3",
    "k4",
    "kerning",
    "local",
    "mask",
    "mode",
    "offset",
    "opacity",
    "operator",
    "order",
    "orient",
    "orientation",
    "origin",
    "overflow",
    "path",
    "ping",
    "points",
    "r",
    "radius",
    "rel",
    "restart",
    "result",
    "rotate",
    "rx",
    "ry",
    "scale",
    "seed",
    "slope",
    "spacing",
    "speed",
    "stemh",
    "stemv",
    "string",
    "stroke",
    "to",
    "transform",
    "u1",
    "u2",
    "unicode",
    "values",
    "version",
    "visibility",
    "widths",
    "x",
    "x1",
    "x2",
    "xmlns",
    "y",
    "y1",
    "y2",
    "z",
    "property",
    "ref",
    "key",
    "children",
    "results",
    "security",
    "controls",
    "popover",
    "popovertarget",
    "popovertargetaction",
];

/// Props of several words.
const DOM_PROPERTY_NAMES_TWO_WORDS: &[&str] = &[
    "accessKey",
    "autoCapitalize",
    "autoFocus",
    "contentEditable",
    "enterKeyHint",
    "exportParts",
    "inputMode",
    "itemID",
    "itemRef",
    "itemProp",
    "itemScope",
    "itemType",
    "spellCheck",
    "tabIndex",
    "acceptCharset",
    "autoComplete",
    "autoPlay",
    "border",
    "cellPadding",
    "cellSpacing",
    "classID",
    "codeBase",
    "colSpan",
    "contextMenu",
    "dateTime",
    "encType",
    "formAction",
    "formEncType",
    "formMethod",
    "formNoValidate",
    "formTarget",
    "frameBorder",
    "hrefLang",
    "httpEquiv",
    "imageSizes",
    "imageSrcSet",
    "isMap",
    "keyParams",
    "keyType",
    "marginHeight",
    "marginWidth",
    "maxLength",
    "mediaGroup",
    "minLength",
    "noValidate",
    "onAnimationEnd",
    "onAnimationIteration",
    "onAnimationStart",
    "onBlur",
    "onChange",
    "onClick",
    "onContextMenu",
    "onCopy",
    "onCompositionEnd",
    "onCompositionStart",
    "onCompositionUpdate",
    "onCut",
    "onDoubleClick",
    "onDrag",
    "onDragEnd",
    "onDragEnter",
    "onDragExit",
    "onDragLeave",
    "onError",
    "onFocus",
    "onInput",
    "onKeyDown",
    "onKeyPress",
    "onKeyUp",
    "onLoad",
    "onWheel",
    "onDragOver",
    "onDragStart",
    "onDrop",
    "onMouseDown",
    "onMouseEnter",
    "onMouseLeave",
    "onMouseMove",
    "onMouseOut",
    "onMouseOver",
    "onMouseUp",
    "onPaste",
    "onScroll",
    "onSelect",
    "onSubmit",
    "onBeforeToggle",
    "onToggle",
    "onTransitionEnd",
    "radioGroup",
    "readOnly",
    "referrerPolicy",
    "rowSpan",
    "srcDoc",
    "srcLang",
    "srcSet",
    "useMap",
    "fetchPriority",
    "crossOrigin",
    "accentHeight",
    "alignmentBaseline",
    "arabicForm",
    "attributeName",
    "attributeType",
    "baseFrequency",
    "baselineShift",
    "baseProfile",
    "calcMode",
    "capHeight",
    "clipPathUnits",
    "clipPath",
    "clipRule",
    "colorInterpolation",
    "colorInterpolationFilters",
    "colorProfile",
    "colorRendering",
    "contentScriptType",
    "contentStyleType",
    "diffuseConstant",
    "dominantBaseline",
    "edgeMode",
    "enableBackground",
    "fillOpacity",
    "fillRule",
    "filterRes",
    "filterUnits",
    "floodColor",
    "floodOpacity",
    "fontFamily",
    "fontSize",
    "fontSizeAdjust",
    "fontStretch",
    "fontStyle",
    "fontVariant",
    "fontWeight",
    "glyphName",
    "glyphOrientationHorizontal",
    "glyphOrientationVertical",
    "glyphRef",
    "gradientTransform",
    "gradientUnits",
    "horizAdvX",
    "horizOriginX",
    "imageRendering",
    "kernelMatrix",
    "kernelUnitLength",
    "keyPoints",
    "keySplines",
    "keyTimes",
    "lengthAdjust",
    "letterSpacing",
    "lightingColor",
    "limitingConeAngle",
    "markerEnd",
    "markerMid",
    "markerStart",
    "markerHeight",
    "markerUnits",
    "markerWidth",
    "maskContentUnits",
    "maskUnits",
    "mathematical",
    "numOctaves",
    "overlinePosition",
    "overlineThickness",
    "panose1",
    "paintOrder",
    "pathLength",
    "patternContentUnits",
    "patternTransform",
    "patternUnits",
    "pointerEvents",
    "pointsAtX",
    "pointsAtY",
    "pointsAtZ",
    "preserveAlpha",
    "preserveAspectRatio",
    "primitiveUnits",
    "referrerPolicy",
    "refX",
    "refY",
    "rendering-intent",
    "repeatCount",
    "repeatDur",
    "requiredExtensions",
    "requiredFeatures",
    "shapeRendering",
    "specularConstant",
    "specularExponent",
    "spreadMethod",
    "startOffset",
    "stdDeviation",
    "stitchTiles",
    "stopColor",
    "stopOpacity",
    "strikethroughPosition",
    "strikethroughThickness",
    "strokeDasharray",
    "strokeDashoffset",
    "strokeLinecap",
    "strokeLinejoin",
    "strokeMiterlimit",
    "strokeOpacity",
    "strokeWidth",
    "surfaceScale",
    "systemLanguage",
    "tableValues",
    "targetX",
    "targetY",
    "textAnchor",
    "textDecoration",
    "textRendering",
    "textLength",
    "transformOrigin",
    "underlinePosition",
    "underlineThickness",
    "unicodeBidi",
    "unicodeRange",
    "unitsPerEm",
    "vAlphabetic",
    "vHanging",
    "vIdeographic",
    "vMathematical",
    "vectorEffect",
    "vertAdvY",
    "vertOriginX",
    "vertOriginY",
    "viewBox",
    "viewTarget",
    "wordSpacing",
    "writingMode",
    "xHeight",
    "xChannelSelector",
    "xlinkActuate",
    "xlinkArcrole",
    "xlinkHref",
    "xlinkRole",
    "xlinkShow",
    "xlinkTitle",
    "xlinkType",
    "xmlBase",
    "xmlLang",
    "xmlnsXlink",
    "xmlSpace",
    "yChannelSelector",
    "zoomAndPan",
    "autoCorrect",
    "autoSave",
    "className",
    "dangerouslySetInnerHTML",
    "defaultValue",
    "defaultChecked",
    "htmlFor",
    "onBeforeInput",
    "onChange",
    "onInvalid",
    "onReset",
    "onTouchCancel",
    "onTouchEnd",
    "onTouchMove",
    "onTouchStart",
    "suppressContentEditableWarning",
    "suppressHydrationWarning",
    "onAbort",
    "onCanPlay",
    "onCanPlayThrough",
    "onDurationChange",
    "onEmptied",
    "onEncrypted",
    "onEnded",
    "onLoadedData",
    "onLoadedMetadata",
    "onLoadStart",
    "onPause",
    "onPlay",
    "onPlaying",
    "onProgress",
    "onRateChange",
    "onResize",
    "onSeeked",
    "onSeeking",
    "onStalled",
    "onSuspend",
    "onTimeUpdate",
    "onVolumeChange",
    "onWaiting",
    "onCopyCapture",
    "onCutCapture",
    "onPasteCapture",
    "onCompositionEndCapture",
    "onCompositionStartCapture",
    "onCompositionUpdateCapture",
    "onFocusCapture",
    "onBlurCapture",
    "onChangeCapture",
    "onBeforeInputCapture",
    "onInputCapture",
    "onResetCapture",
    "onSubmitCapture",
    "onInvalidCapture",
    "onLoadCapture",
    "onErrorCapture",
    "onKeyDownCapture",
    "onKeyPressCapture",
    "onKeyUpCapture",
    "onAbortCapture",
    "onCanPlayCapture",
    "onCanPlayThroughCapture",
    "onDurationChangeCapture",
    "onEmptiedCapture",
    "onEncryptedCapture",
    "onEndedCapture",
    "onLoadedDataCapture",
    "onLoadedMetadataCapture",
    "onLoadStartCapture",
    "onPauseCapture",
    "onPlayCapture",
    "onPlayingCapture",
    "onProgressCapture",
    "onRateChangeCapture",
    "onSeekedCapture",
    "onSeekingCapture",
    "onStalledCapture",
    "onSuspendCapture",
    "onTimeUpdateCapture",
    "onVolumeChangeCapture",
    "onWaitingCapture",
    "onSelectCapture",
    "onTouchCancelCapture",
    "onTouchEndCapture",
    "onTouchMoveCapture",
    "onTouchStartCapture",
    "onScrollCapture",
    "onWheelCapture",
    "onAnimationEndCapture",
    "onAnimationIteration",
    "onAnimationStartCapture",
    "onTransitionEndCapture",
    "onAuxClick",
    "onAuxClickCapture",
    "onClickCapture",
    "onContextMenuCapture",
    "onDoubleClickCapture",
    "onDragCapture",
    "onDragEndCapture",
    "onDragEnterCapture",
    "onDragExitCapture",
    "onDragLeaveCapture",
    "onDragOverCapture",
    "onDragStartCapture",
    "onDropCapture",
    "onMouseDown",
    "onMouseDownCapture",
    "onMouseMoveCapture",
    "onMouseOutCapture",
    "onMouseOverCapture",
    "onMouseUpCapture",
    "autoPictureInPicture",
    "controlsList",
    "disablePictureInPicture",
    "disableRemotePlayback",
    "popoverTarget",
    "popoverTargetAction",
];

/// Props that are accepted with any case.
const DOM_PROPERTIES_IGNORE_CASE: &[&str] = &[
    "charset",
    "allowFullScreen",
    "webkitAllowFullScreen",
    "mozAllowFullScreen",
    "webkitDirectory",
    "popoverTarget",
    "popoverTargetAction",
];

/// The `aria-*` attributes.
const ARIA_PROPERTIES: &[&str] = &[
    "aria-atomic",
    "aria-braillelabel",
    "aria-brailleroledescription",
    "aria-busy",
    "aria-controls",
    "aria-current",
    "aria-describedby",
    "aria-description",
    "aria-details",
    "aria-disabled",
    "aria-dropeffect",
    "aria-errormessage",
    "aria-flowto",
    "aria-grabbed",
    "aria-haspopup",
    "aria-hidden",
    "aria-invalid",
    "aria-keyshortcuts",
    "aria-label",
    "aria-labelledby",
    "aria-live",
    "aria-owns",
    "aria-relevant",
    "aria-roledescription",
    "aria-autocomplete",
    "aria-checked",
    "aria-expanded",
    "aria-level",
    "aria-modal",
    "aria-multiline",
    "aria-multiselectable",
    "aria-orientation",
    "aria-placeholder",
    "aria-pressed",
    "aria-readonly",
    "aria-required",
    "aria-selected",
    "aria-sort",
    "aria-valuemax",
    "aria-valuemin",
    "aria-valuenow",
    "aria-valuetext",
    "aria-activedescendant",
    "aria-colcount",
    "aria-colindex",
    "aria-colindextext",
    "aria-colspan",
    "aria-posinset",
    "aria-rowcount",
    "aria-rowindex",
    "aria-rowindextext",
    "aria-rowspan",
    "aria-setsize",
];

/// Event props since React 16.4.
const REACT_ON_PROPS: &[&str] = &[
    "onGotPointerCapture",
    "onGotPointerCaptureCapture",
    "onLostPointerCapture",
    "onLostPointerCapture",
    "onLostPointerCaptureCapture",
    "onPointerCancel",
    "onPointerCancelCapture",
    "onPointerDown",
    "onPointerDownCapture",
    "onPointerEnter",
    "onPointerEnterCapture",
    "onPointerLeave",
    "onPointerLeaveCapture",
    "onPointerMove",
    "onPointerMoveCapture",
    "onPointerOut",
    "onPointerOutCapture",
    "onPointerOver",
    "onPointerOverCapture",
    "onPointerUp",
    "onPointerUpCapture",
];

/// Each known name by its lowercase form. The first one in the list of the original wins.
static BY_LOWERCASE: LazyLock<FxHashMap<String, &'static str>> = LazyLock::new(|| {
    let mut names = FxHashMap::default();
    for name in DOM_PROPERTY_NAMES_TWO_WORDS.iter().chain(DOM_PROPERTY_NAMES_ONE_WORD) {
        names.entry(name.cow_to_ascii_lowercase().into_owned()).or_insert(*name);
    }
    names
});

/// `getStandardName`: how the name should be written, if the DOM has it.
fn standard_name(name: &str, ctx: &LintContext) -> Option<&'static str> {
    let listed = DOM_ATTRIBUTE_NAMES.iter().chain(SVGDOM_ATTRIBUTE_NAMES);
    if let Some((_, standard)) = listed.clone().find(|(written, _)| *written == name) {
        return Some(standard);
    }
    let lowercase = name.cow_to_lowercase();
    if let Some(standard) = BY_LOWERCASE.get(lowercase.as_ref()) {
        return Some(standard);
    }
    // The rest depends on the version of React. Reading that can read files, so only do it for a
    // name that the answer changes.
    let gated = REACT_ON_PROPS
        .iter()
        .chain(&["precedence", "allowTransparency"])
        .find(|known| known.cow_to_ascii_lowercase() == lowercase)?;
    let version = react_version(ctx);
    let is_known = match *gated {
        "precedence" => version >= (19, 0, 0),
        "allowTransparency" => version < (16, 1, 0),
        _ => version >= (16, 4, 0),
    };
    is_known.then_some(gated)
}

/// `isValidDataAttribute`: `data-*` without a colon, but not `data-xml*`.
fn is_data_attribute(name: &str) -> bool {
    let is_xml = name.get(..8).is_some_and(|start| start.eq_ignore_ascii_case("data-xml"));
    !is_xml && name.strip_prefix("data-").is_some_and(|rest| !rest.contains(':'))
}

/// The name of the element, if the rule checks its props: an HTML element without `is`.
fn html_tag<'a>(element: &JSXOpeningElement<'a>) -> Option<&'a str> {
    let name = match &element.name {
        JSXElementName::Identifier(name) => name.name.as_str(),
        JSXElementName::IdentifierReference(name) => name.name.as_str(),
        JSXElementName::ThisExpression(_) => "this",
        _ => return None,
    };
    // `/^[a-z][^-]*$/`
    if !name.starts_with(|char: char| char.is_ascii_lowercase()) || name.contains('-') {
        return None;
    }
    let has_is = element.attributes.iter().any(|item| {
        matches!(
            item,
            JSXAttributeItem::Attribute(attribute) if matches!(
                &attribute.name,
                JSXAttributeName::Identifier(attribute) if attribute.name == "is"
            )
        )
    });
    (!has_is).then_some(name)
}

impl NoUnknownProperty {
    fn check(&self, attribute: &JSXAttribute, element: &JSXOpeningElement, ctx: &LintContext) {
        // The name as written, such as `xlink:href`
        let written = ctx.source_range(attribute.name.span());
        if self.0.ignore.iter().any(|ignored| ignored == written) {
            return;
        }
        let lowercase = written.cow_to_lowercase();
        let name: Cow<str> = DOM_PROPERTIES_IGNORE_CASE
            .iter()
            .find(|known| known.cow_to_ascii_lowercase() == lowercase)
            .map_or(Cow::Borrowed(written), |known| Cow::Borrowed(*known));
        if matches!(element.name, JSXElementName::MemberExpression(_)) {
            return;
        }
        let report = |message: String| {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(attribute.span));
        };
        if is_data_attribute(&name) {
            if self.0.require_data_lowercase && name.cow_to_lowercase() != name {
                report(format!(
                    "React does not recognize data-* props with uppercase characters on a DOM element. Found '{written}', use '{lowercase}' instead"
                ));
            }
            return;
        }
        if ARIA_PROPERTIES.contains(&name.as_ref()) {
            return;
        }
        let Some(tag) = html_tag(element) else { return };
        // `fbt` and `fbs` nodes of Facebook's translations are left alone
        if matches!(tag, "fbt" | "fbs") {
            return;
        }
        if let Some((_, tags)) = ATTRIBUTE_TAGS_MAP.iter().find(|(prop, _)| *prop == name) {
            if !tags.contains(&tag) {
                report(format!(
                    "Invalid property '{written}' found on tag '{tag}', but it is only allowed on: {}",
                    tags.join(", ")
                ));
            }
            return;
        }
        match standard_name(&name, ctx) {
            Some(standard) if standard == name => {}
            Some(standard) => {
                let message =
                    format!("Unknown property '{written}' found, use '{standard}' instead");
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(message).with_label(attribute.span),
                    |fixer| fixer.replace(attribute.name.span(), standard),
                );
            }
            None => report(format!("Unknown property '{written}' found")),
        }
    }
}

impl Rule for NoUnknownProperty {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        for item in &element.attributes {
            if let JSXAttributeItem::Attribute(attribute) = item {
                self.check(attribute, element, ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnknownProperty>();
}
