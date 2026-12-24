//! The tables of tree construction: foreign-content name adjustments, DOCTYPE quirks, and the copy a
//! `selectedcontent` element shows.

use crate::dom::{Document, Kind, Namespace};
use crate::tokenizer::Tag;

pub fn breaks_out(name: &str) -> bool {
    matches!(
        name,
        "b" | "big"
            | "blockquote"
            | "body"
            | "br"
            | "center"
            | "code"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "em"
            | "embed"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "head"
            | "hr"
            | "i"
            | "img"
            | "li"
            | "listing"
            | "menu"
            | "meta"
            | "nobr"
            | "ol"
            | "p"
            | "pre"
            | "ruby"
            | "s"
            | "small"
            | "span"
            | "strong"
            | "strike"
            | "sub"
            | "sup"
            | "table"
            | "tt"
            | "u"
            | "ul"
            | "var"
    )
}

const SVG_TAGS: &[&str] = &[
    "altGlyph",
    "altGlyphDef",
    "altGlyphItem",
    "animateColor",
    "animateMotion",
    "animateTransform",
    "clipPath",
    "feBlend",
    "feColorMatrix",
    "feComponentTransfer",
    "feComposite",
    "feConvolveMatrix",
    "feDiffuseLighting",
    "feDisplacementMap",
    "feDistantLight",
    "feDropShadow",
    "feFlood",
    "feFuncA",
    "feFuncB",
    "feFuncG",
    "feFuncR",
    "feGaussianBlur",
    "feImage",
    "feMerge",
    "feMergeNode",
    "feMorphology",
    "feOffset",
    "fePointLight",
    "feSpecularLighting",
    "feSpotLight",
    "feTile",
    "feTurbulence",
    "foreignObject",
    "glyphRef",
    "linearGradient",
    "radialGradient",
    "textPath",
];

const SVG_ATTRIBUTES: &[&str] = &[
    "attributeName",
    "attributeType",
    "baseFrequency",
    "baseProfile",
    "calcMode",
    "clipPathUnits",
    "diffuseConstant",
    "edgeMode",
    "filterUnits",
    "glyphRef",
    "gradientTransform",
    "gradientUnits",
    "kernelMatrix",
    "kernelUnitLength",
    "keyPoints",
    "keySplines",
    "keyTimes",
    "lengthAdjust",
    "limitingConeAngle",
    "markerHeight",
    "markerUnits",
    "markerWidth",
    "maskContentUnits",
    "maskUnits",
    "numOctaves",
    "pathLength",
    "patternContentUnits",
    "patternTransform",
    "patternUnits",
    "pointsAtX",
    "pointsAtY",
    "pointsAtZ",
    "preserveAlpha",
    "preserveAspectRatio",
    "primitiveUnits",
    "refX",
    "refY",
    "repeatCount",
    "repeatDur",
    "requiredExtensions",
    "requiredFeatures",
    "specularConstant",
    "specularExponent",
    "spreadMethod",
    "startOffset",
    "stdDeviation",
    "stitchTiles",
    "surfaceScale",
    "systemLanguage",
    "tableValues",
    "targetX",
    "targetY",
    "textLength",
    "viewBox",
    "viewTarget",
    "xChannelSelector",
    "yChannelSelector",
    "zoomAndPan",
];

const FOREIGN_ATTRIBUTES: &[&str] = &[
    "xlink:actuate",
    "xlink:arcrole",
    "xlink:href",
    "xlink:role",
    "xlink:show",
    "xlink:title",
    "xlink:type",
    "xml:lang",
    "xml:space",
    "xmlns",
    "xmlns:xlink",
];

/// Whether a foreign element's attribute name is one of the namespaced ones (written `xlink href` in the
/// conformance dumps).
pub fn is_namespaced_attribute(name: &str) -> bool {
    name != "xmlns" && FOREIGN_ATTRIBUTES.contains(&name)
}

fn cased<'a>(table: &[&'a str], name: &str) -> Option<&'a str> {
    table
        .iter()
        .find(|known| known.eq_ignore_ascii_case(name))
        .copied()
}

pub fn adjust(ns: Namespace, tag: &mut Tag) {
    match ns {
        Namespace::Svg => {
            if let Some(name) = cased(SVG_TAGS, &tag.name) {
                tag.name = name.to_owned();
            }
            for (name, _) in &mut tag.attrs {
                if let Some(known) = cased(SVG_ATTRIBUTES, name) {
                    *name = known.to_owned();
                }
            }
        }
        Namespace::MathMl => {
            for (name, _) in &mut tag.attrs {
                if name == "definitionurl" {
                    *name = "definitionURL".to_owned();
                }
            }
        }
        Namespace::Html => {}
    }
}

const QUIRKY_PREFIXES: &[&str] = &[
    "+//silmaril//dtd html pro v0r11 19970101//",
    "-//as//dtd html 3.0 aswedit + extensions//",
    "-//advasoft ltd//dtd html 3.0 aswedit + extensions//",
    "-//ietf//dtd html 2.0 level 1//",
    "-//ietf//dtd html 2.0 level 2//",
    "-//ietf//dtd html 2.0 strict level 1//",
    "-//ietf//dtd html 2.0 strict level 2//",
    "-//ietf//dtd html 2.0 strict//",
    "-//ietf//dtd html 2.0//",
    "-//ietf//dtd html 2.1e//",
    "-//ietf//dtd html 3.0//",
    "-//ietf//dtd html 3.2 final//",
    "-//ietf//dtd html 3.2//",
    "-//ietf//dtd html 3//",
    "-//ietf//dtd html level 0//",
    "-//ietf//dtd html level 1//",
    "-//ietf//dtd html level 2//",
    "-//ietf//dtd html level 3//",
    "-//ietf//dtd html strict level 0//",
    "-//ietf//dtd html strict level 1//",
    "-//ietf//dtd html strict level 2//",
    "-//ietf//dtd html strict level 3//",
    "-//ietf//dtd html strict//",
    "-//ietf//dtd html//",
    "-//metrius//dtd metrius presentational//",
    "-//microsoft//dtd internet explorer 2.0 html strict//",
    "-//microsoft//dtd internet explorer 2.0 html//",
    "-//microsoft//dtd internet explorer 2.0 tables//",
    "-//microsoft//dtd internet explorer 3.0 html strict//",
    "-//microsoft//dtd internet explorer 3.0 html//",
    "-//microsoft//dtd internet explorer 3.0 tables//",
    "-//netscape comm. corp.//dtd html//",
    "-//netscape comm. corp.//dtd strict html//",
    "-//o'reilly and associates//dtd html 2.0//",
    "-//o'reilly and associates//dtd html extended 1.0//",
    "-//o'reilly and associates//dtd html extended relaxed 1.0//",
    "-//sq//dtd html 2.0 hotmetal + extensions//",
    "-//softquad software//dtd hotmetal pro 6.0::19990601::extensions to html 4.0//",
    "-//softquad//dtd hotmetal pro 4.0::19971010::extensions to html 4.0//",
    "-//spyglass//dtd html 2.0 extended//",
    "-//sun microsystems corp.//dtd hotjava html//",
    "-//sun microsystems corp.//dtd hotjava strict html//",
    "-//w3c//dtd html 3 1995-03-24//",
    "-//w3c//dtd html 3.2 draft//",
    "-//w3c//dtd html 3.2 final//",
    "-//w3c//dtd html 3.2//",
    "-//w3c//dtd html 3.2s draft//",
    "-//w3c//dtd html 4.0 frameset//",
    "-//w3c//dtd html 4.0 transitional//",
    "-//w3c//dtd html experimental 19960712//",
    "-//w3c//dtd html experimental 970421//",
    "-//w3c//dtd w3 html//",
    "-//w3o//dtd w3 html 3.0//",
    "-//webtechs//dtd mozilla html 2.0//",
    "-//webtechs//dtd mozilla html//",
];

pub fn quirks_mode(
    name: Option<&str>,
    public: Option<&str>,
    system: Option<&str>,
    force: bool,
) -> &'static str {
    let public = public.map(str::to_ascii_lowercase);
    let system_lower = system.map(str::to_ascii_lowercase);
    let public = public.as_deref();
    let starts = |prefix: &str| public.is_some_and(|p| p.starts_with(prefix));
    let loose = starts("-//w3c//dtd html 4.01 frameset//")
        || starts("-//w3c//dtd html 4.01 transitional//");
    if force
        || name != Some("html")
        || matches!(
            public,
            Some(
                "-//w3o//dtd w3 html strict 3.0//en//"
                    | "-/w3c/dtd html 4.0 transitional/en"
                    | "html"
            )
        )
        || system_lower.as_deref()
            == Some("http://www.ibm.com/data/dtd/v11/ibmxhtml1-transitional.dtd")
        || QUIRKY_PREFIXES.iter().any(|prefix| starts(prefix))
        || (system.is_none() && loose)
    {
        "quirks"
    } else if starts("-//w3c//dtd xhtml 1.0 frameset//")
        || starts("-//w3c//dtd xhtml 1.0 transitional//")
        || (system.is_some() && loose)
    {
        "limited-quirks"
    } else {
        "no-quirks"
    }
}

/// Fills each `selectedcontent` of a `select`'s button with a copy of the selected option's children.
pub fn fill_selected_content(doc: &mut Document, max_nodes: usize) -> Result<(), String> {
    if !doc.nodes.iter().any(|n| n.is_html("selectedcontent")) {
        return Ok(());
    }
    let targets: Vec<usize> = (0..doc.nodes.len())
        .filter(|&n| doc.nodes[n].is_html("selectedcontent"))
        .collect();
    let mut done: Vec<usize> = Vec::new();
    for target in targets {
        // The nearest `select` above, through a `button` of it.
        let mut at = doc.nodes[target].parent;
        let mut in_button = false;
        let mut select = None;
        while let Some(node) = at {
            if doc.nodes[node].is_html("button") {
                in_button = true;
            }
            if doc.nodes[node].is_html("select") {
                select = Some(node);
                break;
            }
            at = doc.nodes[node].parent;
        }
        let Some(select) = select else { continue };
        if !in_button || done.contains(&select) || doc.nodes[select].attr("multiple").is_some() {
            continue;
        }
        done.push(select);
        let mut first = None;
        let mut chosen = None;
        let mut stack: Vec<usize> = doc.nodes[select].children.iter().rev().copied().collect();
        while let Some(node) = stack.pop() {
            if doc.nodes[node].is_html("option") {
                first.get_or_insert(node);
                if doc.nodes[node].attr("selected").is_some() {
                    chosen = Some(node);
                }
                continue;
            }
            stack.extend(doc.nodes[node].children.iter().rev().copied());
        }
        let Some(option) = chosen.or(first) else {
            continue;
        };
        for child in doc.nodes[target].children.clone() {
            doc.detach(child);
        }
        let mut work: Vec<(usize, usize)> = doc.nodes[option]
            .children
            .iter()
            .rev()
            .map(|&c| (c, target))
            .collect();
        while let Some((source, parent)) = work.pop() {
            // An option holding the very `selectedcontent` it fills would copy without end.
            if source == target || doc.nodes.len() >= max_nodes {
                return Err("a selectedcontent copy is larger than max_nodes".to_owned());
            }
            let node = doc.nodes[source].clone();
            let copy = doc.create(node.kind, node.namespace, node.name, node.data, node.attrs);
            doc.append(parent, copy);
            if node.kind == Kind::Element {
                work.extend(node.children.iter().rev().map(|&c| (c, copy)));
            }
        }
    }
    Ok(())
}
