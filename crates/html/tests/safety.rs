//! The sanitiser against the usual ways scripts are smuggled in, the text of a mail body, and hostile
//! input: every case ends, with a tree or with an `Err`.

use std::collections::HashSet;

use guion_html::sanitize::{sanitize, scheme_of, Policy};
use guion_html::{builder, Kind, Limits, Namespace};

fn set(items: &[&str]) -> HashSet<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn policy() -> Policy {
    Policy {
        elements: set(&[
            "a",
            "b",
            "i",
            "p",
            "div",
            "span",
            "br",
            "img",
            "table",
            "tbody",
            "tr",
            "td",
            "th",
            "ul",
            "ol",
            "li",
            "blockquote",
            "pre",
            "font",
            "em",
            "strong",
            "h1",
            "details",
            "summary",
            "caption",
            "colgroup",
            "col",
        ]),
        attributes: set(&[
            "title",
            "alt",
            "a.href",
            "img.src",
            "blockquote.cite",
            "font.color",
        ]),
        schemes: set(&["http", "https", "mailto", "cid"]),
        data_images: false,
        remote_images: false,
        styles: false,
    }
}

/// Reads `html` again, as a browser with and without scripting would, and checks that nothing in it is
/// outside the policy.
fn check(html: &str, policy: &Policy, from: &str) {
    for scripting in [false, true] {
        let context = builder::parse(html, Some("body"), scripting, Limits::default()).unwrap();
        let page = builder::parse(html, None, scripting, Limits::default()).unwrap();
        for document in [context, page] {
            let mut work = vec![0];
            while let Some(id) = work.pop() {
                let node = &document.nodes[id];
                work.extend(&node.children);
                assert_ne!(node.kind, Kind::Comment, "comment from {from:?}: {html:?}");
                if node.kind != Kind::Element {
                    continue;
                }
                if matches!(node.name.as_str(), "html" | "head" | "body") {
                    assert!(node.attrs.is_empty(), "from {from:?}: {html:?}");
                    continue;
                }
                assert_eq!(node.namespace, Namespace::Html, "from {from:?}: {html:?}");
                assert!(
                    policy.elements.contains(&node.name),
                    "<{}> from {from:?}: {html:?}",
                    node.name
                );
                for attribute in &node.attrs {
                    let name = attribute.name.as_str();
                    assert!(
                        !name.starts_with("on")
                            && (policy.attributes.contains(name)
                                || policy.attributes.contains(&format!("{}.{name}", node.name))
                                || name == "rel"
                                || name == "style" && policy.styles),
                        "{name} on <{}> from {from:?}: {html:?}",
                        node.name
                    );
                    if matches!(name, "href" | "src" | "cite") {
                        if let Some(scheme) = scheme_of(&attribute.value) {
                            assert!(
                                policy.schemes.contains(&scheme)
                                    || policy.data_images && scheme == "data" && node.name == "img",
                                "{scheme}: from {from:?}: {html:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

const ATTACKS: &[&str] = &[
    "<script>alert(1)</script>",
    "<ScRiPt SrC=//evil/x.js></sCrIpT>",
    "<scr<script>ipt>alert(1)</script>",
    "<<script>script>alert(1)//<</script>",
    "<img src=x onerror=alert(1)>",
    "<IMG SRC=javascript:alert('XSS')>",
    "<IMG SRC=JaVaScRiPt:alert('XSS')>",
    "<a href=\"&#106;&#97;&#118;&#97;&#115;&#99;&#114;&#105;&#112;&#116;&#58;alert(1)\">x</a>",
    "<a href=\"&#0000106&#0000097&#0000118&#0000097&#0000115&#0000099&#0000114&#0000105&#0000112&#0000116&#0000058alert(1)\">x</a>",
    "<a href=\"&#x6A&#x61&#x76&#x61&#x73&#x63&#x72&#x69&#x70&#x74&#x3A;alert(1)\">x</a>",
    "<a href=\"jav&#x09;ascript:alert(1)\">x</a>",
    "<a href=\"jav&#x0A;ascript:alert(1)\">x</a>",
    "<a href=\"jav\rascript:alert(1)\">x</a>",
    "<a href=\" &#14;  javascript:alert(1)\">x</a>",
    "<a href=\"javascript&colon;alert(1)\">x</a>",
    "<a href=\"vbscript:msgbox(1)\">x</a>",
    "<a href=\"data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==\">x</a>",
    "<img src=\"data:image/svg+xml,<svg onload=alert(1)>\">",
    "<IMG \"\"\"><SCRIPT>alert(\"XSS\")</SCRIPT>\"\\>",
    "<IMG SRC=# onmouseover=\"alert('xxs')\">",
    "<IMG SRC= onmouseover=\"alert('xxs')\">",
    "<img/src=x/onerror=alert(1)>",
    "<img src=x\u{0}onerror=alert(1)>",
    "<a/href=javascript:alert(1)>x",
    "<svg/onload=alert(1)>",
    "<svg><script>alert(1)</script></svg>",
    "<svg><a xlink:href=javascript:alert(1)><text>x</text></a></svg>",
    "<svg><animate attributeName=href values=javascript:alert(1) />",
    "<svg><foreignObject><iframe srcdoc='<script>alert(1)</script>'>",
    "<math><maction actiontype=statusline xlink:href=javascript:alert(1)>x",
    "<math><mtext><table><mglyph><style><img src=x onerror=alert(1)>",
    "<math><mi><table><mglyph><style><![CDATA[</style><img src onerror=alert(1)>]]>",
    "<math><mtext></form><form><mglyph><style></math><img src onerror=alert(1)>",
    "<svg></p><style><a id=\"</style><img src=1 onerror=alert(1)>\">",
    "<form><math><mtext></form><form><mglyph><svg><mtext><style><path id=\"</style><img onerror=alert(1) src>\">",
    "<noscript><p title=\"</noscript><img src=x onerror=alert(1)>\">",
    "<template><script>alert(1)</script></template><template><img src=x onerror=alert(1)></template>",
    "<textarea></textarea><img src=x onerror=alert(1)>",
    "<title><a title=\"</title><img src=x onerror=alert(1)>\">",
    "<style><a title=\"</style><img src=x onerror=alert(1)>\">",
    "<iframe><a title=\"</iframe><img src=x onerror=alert(1)>\">",
    "<xmp><p title=\"</xmp><img src=x onerror=alert(1)>\">",
    "<noembed><img title=\"</noembed><img src onerror=alert(1)>\">",
    "<plaintext><img src=x onerror=alert(1)>",
    "<listing>&lt;img src=x onerror=alert(1)&gt;</listing>",
    "<!--<img src=\"--><img src=x onerror=alert(1)//\">",
    "<!--[if gte IE 4]><script>alert(1)</script><![endif]-->",
    "<![CDATA[<img src=x onerror=alert(1)>]]>",
    "<?xml version=\"1.0\"?><x onload=alert(1)>",
    "<div style=\"background-image: url(javascript:alert(1))\">x</div>",
    "<div style=\"width: expression(alert(1))\">x</div>",
    "<style>@import'javascript:alert(1)';</style>",
    "<meta http-equiv=refresh content=\"0;url=javascript:alert(1)\">",
    "<base href=\"javascript:alert(1)//\">",
    "<link rel=stylesheet href=//evil>",
    "<object data=javascript:alert(1)></object><embed src=javascript:alert(1)>",
    "<form action=javascript:alert(1)><input type=submit formaction=javascript:alert(1)>",
    "<isindex type=image src=1 onerror=alert(1)>",
    "<body onload=alert(1)><frameset onload=alert(1)>",
    "<input autofocus onfocus=alert(1)><video><source onerror=alert(1)></video><details open ontoggle=alert(1)>",
    "<marquee onstart=alert(1)>",
    "<table background=\"javascript:alert(1)\"><td background=\"javascript:alert(1)\">",
    "<a href=\"http://ok\" href=\"javascript:alert(1)\">x</a>",
    "<p></p></br><a><table><a></table><p><a><div><a>",
    "<form><form><p><table></form><tr><td></form></table>",
    "<b><i><p></b></i><table><b><tr><td></b>x",
    "<a title='x\" onmouseover=alert(1) y=\"'>x</a>",
    "<a title=\"`onmouseover=alert(1)\">x</a>",
    "<p title=\"&quot;><img src=x onerror=alert(1)>\">x</p>",
    "<img src=\"http://t.example/a.gif\"><img srcset=\"//t.example/b.gif 2x\">",
];

#[test]
fn nothing_outside_the_policy_survives() {
    let mut all = policy();
    all.styles = true;
    all.data_images = true;
    all.remote_images = true;
    // A policy that asks for what is never kept does not get it.
    let mut greedy = all.clone();
    greedy.elements.extend(set(&[
        "script", "style", "iframe", "svg", "math", "template", "noscript",
    ]));
    greedy
        .attributes
        .extend(set(&["onerror", "onload", "srcdoc"]));
    greedy
        .schemes
        .extend(set(&["javascript", "vbscript", "data"]));
    let mut inputs: Vec<String> = ATTACKS.iter().map(|s| (*s).to_owned()).collect();
    // Each attack also inside the places that change how it is read.
    for attack in ATTACKS {
        for outer in [
            "<table>",
            "<select>",
            "<svg>",
            "<math><mi>",
            "<p><a>",
            "<template>",
        ] {
            inputs.push(format!("{outer}{attack}"));
        }
    }
    for input in &inputs {
        for chosen in [&policy(), &all] {
            let cleaned = sanitize(input, chosen, Limits::default()).unwrap();
            check(&cleaned.html, chosen, input);
        }
        let cleaned = sanitize(input, &greedy, Limits::default()).unwrap();
        check(&cleaned.html, &all, input);
    }
}

#[test]
fn what_is_taken_out_is_listed() {
    let cleaned = sanitize(
        "<p onclick=a()>k<script>s</script><a href='javascript:x'>j</a><img src=//t.example/1.gif alt=one>",
        &policy(),
        Limits::default(),
    )
    .unwrap();
    assert_eq!(cleaned.html, "<p>k<a>j</a><img alt=\"one\"></p>");
    assert_eq!(cleaned.remote_images, ["//t.example/1.gif"]);
    for wanted in [
        "attribute onclick on p",
        "element script",
        "URL javascript: in href of a",
    ] {
        assert!(cleaned.removed.iter().any(|r| r == wanted), "{wanted}");
    }
}

/// Random pieces of markup, the same every run.
#[test]
fn shuffled_markup_ends_and_stays_clean() {
    const PIECES: &[&str] = &[
        "<",
        ">",
        "</",
        "/",
        "=",
        "\"",
        "'",
        " ",
        "a",
        "b",
        "p",
        "table",
        "tr",
        "td",
        "select",
        "option",
        "template",
        "svg",
        "math",
        "mi",
        "style",
        "script",
        "noscript",
        "form",
        "frameset",
        "plaintext",
        "textarea",
        "title",
        "!--",
        "-->",
        "![CDATA[",
        "]]>",
        "!DOCTYPE ",
        "&",
        "amp;",
        "#x",
        "0",
        "onerror",
        "href",
        "src",
        "javascript:",
        "\u{0}",
        "\n",
        "\r",
        "é",
        "li",
        "h1",
        "button",
        "nobr",
        "caption",
        "col",
        "tbody",
        "foreignObject",
        "annotation-xml",
        "marquee",
        "selectedcontent",
        "image",
        "br",
        "ruby",
        "rt",
        "optgroup",
        "hr",
        "input",
        "desc",
    ];
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as usize
    };
    let chosen = policy();
    for _ in 0..20_000 {
        let mut page = String::new();
        for _ in 0..next() % 60 {
            if next() % 3 == 0 {
                page.push('<');
            }
            page.push_str(PIECES[next() % PIECES.len()]);
            if next() % 4 == 0 {
                page.push('>');
            }
        }
        for context in [None, Some("table"), Some("select"), Some("svg path")] {
            let normal = guion_html::tokenizer::normalize_newlines(&page);
            let document = builder::parse(&normal, context, false, Limits::default()).unwrap();
            let written = guion_html::serialize::serialize(&document, 0);
            guion_html::text::to_text(&document, 0, &guion_html::text::Options::default());
            drop(written);
        }
        guion_html::lxml::parse(page.as_bytes(), 100_000, &mut |_| true).ok();
        match sanitize(&page, &chosen, Limits::default()) {
            Ok(cleaned) => check(&cleaned.html, &chosen, &page),
            Err(error) => panic!("{error}: {page:?}"),
        }
    }
}

/// Inputs made to cost time or memory: each ends quickly, with a tree or an `Err`.
#[test]
fn hostile_input_ends() {
    let start = std::time::Instant::now();
    let long = "x".repeat(1 << 20);
    let pages = [
        "<div>".repeat(200_000),
        "<b><p>".repeat(100_000),
        "</p>".repeat(200_000),
        "<a>".repeat(100_000),
        "<table>".repeat(100_000),
        format!("<p><b x='{long}'></p>{}", "<p>t</p>".repeat(50_000)),
        format!(
            "<a {}>",
            (0..100_000).map(|i| format!("a{i}=1 ")).collect::<String>()
        ),
        format!(
            "<body>{}",
            (0..100_000)
                .map(|i| format!("<body a{i}=1>"))
                .collect::<String>()
        ),
        "<!--".repeat(200_000),
        "<svg>".repeat(100_000),
        "&".repeat(1 << 20),
        "<template>".repeat(100_000),
        "</".repeat(200_000),
        "<table><b>x<tr>".repeat(50_000),
        "<b><i><u><s></b></i></u></s>".repeat(20_000),
    ];
    for page in &pages {
        let result = builder::parse(page, None, false, Limits::default());
        if let Ok(document) = result {
            assert!(document.nodes.len() <= Limits::default().max_nodes + 16);
        }
    }
    assert!(
        start.elapsed() < std::time::Duration::from_secs(60),
        "{:?}",
        start.elapsed()
    );
    let small = Limits {
        max_nodes: 10,
        ..Limits::default()
    };
    assert!(builder::parse(&"<p>".repeat(100), None, false, small).is_err());
}
