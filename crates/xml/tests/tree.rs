use guion_xml::{Document, EventKind, Kind, Limits, Name, Pull, Reader, Writer, XMLNS_NAMESPACE};
use std::time::{Duration, Instant};

fn parse(text: &str) -> Document {
    Document::parse(text.as_bytes(), Limits::default()).unwrap_or_else(|e| panic!("{e}: {text}"))
}

fn code(text: &[u8]) -> &'static str {
    Document::parse(text, Limits::default()).unwrap_err().code
}

fn name(namespace: &str, local: &str, prefix: &str) -> Name {
    Name {
        namespace: namespace.into(),
        local: local.into(),
        prefix: prefix.into(),
    }
}

const WORD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r='urn:r'  ><w:body><!-- keep -->\n  <w:p w:rsidR=\"00A1\"  r:id='x&amp;y'><w:r><w:t xml:space=\"preserve\"> Hello &lt;world&gt; &#x1F600;</w:t></w:r></w:p><?mso data?><w:p/><![CDATA[a<b]]></w:body></w:document>\n";

#[test]
fn an_untouched_document_renders_byte_for_byte() {
    let document = parse(WORD);
    assert_eq!(document.render(), WORD.as_bytes());
    let bom = format!("\u{FEFF}{WORD}");
    assert_eq!(parse(&bom).render(), bom.as_bytes());
}

#[test]
fn looking_at_the_tree() {
    let document = parse(WORD);
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let root = document.root() as i64;
    assert_eq!(document.name(root), name(w, "document", "w"));
    let body = document.child_elements(root, w, "body")[0] as i64;
    let paragraphs = document.child_elements(body, w, "p");
    assert_eq!(paragraphs.len(), 2);
    let p = paragraphs[0] as i64;
    assert_eq!(document.attribute(p, w, "rsidR").as_deref(), Some("00A1"));
    assert_eq!(document.attribute(p, "urn:r", "id").as_deref(), Some("x&y"));
    assert_eq!(document.text(p), " Hello <world> \u{1F600}");
    assert_eq!(document.text(body), "\n   Hello <world> \u{1F600}a<b");
    let kinds: Vec<_> = document
        .children(body)
        .iter()
        .map(|c| document.kind(*c as i64).unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            Kind::Comment,
            Kind::Text,
            Kind::Element,
            Kind::Instruction,
            Kind::Element,
            Kind::CData
        ]
    );
    let pi = document.children(body)[3] as i64;
    assert_eq!(document.name(pi).local, "mso");
    assert_eq!(document.text(pi), "data");
    assert_eq!(document.parent(p), Some(body as u32));
    assert_eq!(document.parent(root), None);
    let attributes = document.attributes(root);
    assert_eq!(attributes[0].0, name(XMLNS_NAMESPACE, "w", "xmlns"));
    let t = document.children(document.children(p)[0] as i64)[0] as i64;
    assert_eq!(
        document
            .attribute(t, guion_xml::XML_NAMESPACE, "space")
            .as_deref(),
        Some("preserve")
    );
}

#[test]
fn one_changed_attribute_changes_only_that_attribute() {
    let mut document = parse(WORD);
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let body = document.child_elements(document.root() as i64, w, "body")[0] as i64;
    let p = document.child_elements(body, w, "p")[0] as i64;
    document
        .set_attribute(p, &name(w, "rsidR", ""), "00B2")
        .unwrap();
    let rendered = String::from_utf8(document.render()).unwrap();
    assert_eq!(
        rendered,
        WORD.replace("w:rsidR=\"00A1\"", "w:rsidR=\"00B2\"")
    );
    // Single quotes are kept, and a quote in the value is escaped for them.
    document
        .set_attribute(p, &name("urn:r", "id", ""), "it's")
        .unwrap();
    let rendered = String::from_utf8(document.render()).unwrap();
    assert!(rendered.contains("r:id='it&apos;s'"), "{rendered}");
}

#[test]
fn edits_new_elements_and_namespaces() {
    let mut document = parse(WORD);
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let body = document.child_elements(document.root() as i64, w, "body")[0] as i64;
    // `w` is in scope, so a new w:p uses it with no declaration.
    let p = document.append_element(body, &name(w, "p", "")).unwrap() as i64;
    let r = document.append_element(p, &name(w, "r", "")).unwrap() as i64;
    let t = document.append_element(r, &name(w, "t", "")).unwrap() as i64;
    document.append_text(t, "a & b < c").unwrap();
    // A namespace with no prefix in scope gets a declaration on the element.
    let x = document
        .append_element(body, &name("urn:new", "x", "n"))
        .unwrap() as i64;
    document
        .set_attribute(x, &name("urn:other", "a", ""), "1\t2\n")
        .unwrap();
    document
        .set_attribute(x, &name("", "plain", ""), "q\"")
        .unwrap();
    let empty = document.child_elements(body, w, "p")[1] as i64;
    document.append_text(empty, "now full").unwrap();
    let rendered = String::from_utf8(document.render()).unwrap();
    assert!(
        rendered.contains("<w:p><w:r><w:t>a &amp; b &lt; c</w:t></w:r></w:p>"),
        "{rendered}"
    );
    assert!(rendered.contains("<n:x xmlns:n=\"urn:new\" xmlns:ns0=\"urn:other\" ns0:a=\"1&#9;2&#10;\" plain=\"q&quot;\"/>"), "{rendered}");
    assert!(rendered.contains("<w:p>now full</w:p>"), "{rendered}");
    // The result reads back to the same tree.
    let again = parse(&rendered);
    let x2 = again.child_elements(
        again.child_elements(again.root() as i64, w, "body")[0] as i64,
        "urn:new",
        "x",
    )[0] as i64;
    assert_eq!(
        again.attribute(x2, "urn:other", "a").as_deref(),
        Some("1\t2\n")
    );
    // Removing and set_text.
    document.remove(x).unwrap();
    assert_eq!(document.kind(x), None);
    assert_eq!(document.set_text(x, "z").unwrap_err().code, "E_XML_NODE");
    document.set_text(p, "flat").unwrap();
    let rendered = String::from_utf8(document.render()).unwrap();
    assert!(
        rendered.contains("<w:p>flat</w:p>") && !rendered.contains("urn:new"),
        "{rendered}"
    );
    assert_eq!(
        document.remove(document.root() as i64).unwrap_err().code,
        "E_XML_EDIT"
    );
    assert_eq!(
        document.append_text(p, "\u{1}").unwrap_err().code,
        "E_XML_EDIT"
    );
    assert_eq!(
        document
            .append_element(p, &name("", "1bad", ""))
            .unwrap_err()
            .code,
        "E_XML_EDIT"
    );
    let comment = document.children(body)[0] as i64;
    assert_eq!(
        document.set_text(comment, "a--b").unwrap_err().code,
        "E_XML_EDIT"
    );
    assert_eq!(
        document
            .append_element(comment, &name("", "a", ""))
            .unwrap_err()
            .code,
        "E_XML_EDIT"
    );
    assert!(!document
        .remove_attribute(document.root() as i64, "", "nothing")
        .unwrap());
    let before = document
        .insert_element_before(p, &name("", "plain", ""))
        .unwrap() as i64;
    // The default namespace is not in scope here, so no declaration is needed.
    let rendered = String::from_utf8(document.render()).unwrap();
    assert!(rendered.contains("<plain/><w:p>flat</w:p>"), "{rendered}");
    assert_eq!(document.parent(before), Some(body as u32));
}

#[test]
fn a_default_namespace_is_undeclared_for_a_new_plain_element() {
    let mut document = parse("<a xmlns='urn:d'><b/></a>");
    let root = document.root() as i64;
    document.append_element(root, &name("", "c", "")).unwrap();
    document
        .append_element(root, &name("urn:d", "d", ""))
        .unwrap();
    assert_eq!(
        String::from_utf8(document.render()).unwrap(),
        "<a xmlns='urn:d'><b/><c xmlns=\"\"/><d/></a>"
    );
}

#[test]
fn new_documents() {
    let mut document =
        Document::new(&name("urn:sheet", "worksheet", ""), Limits::default()).unwrap();
    let root = document.root() as i64;
    let data = document
        .append_element(root, &name("urn:sheet", "sheetData", ""))
        .unwrap() as i64;
    document
        .set_attribute(data, &name("", "n", ""), "1")
        .unwrap();
    assert_eq!(
        String::from_utf8(document.render()).unwrap(),
        "<worksheet xmlns=\"urn:sheet\"><sheetData n=\"1\"/></worksheet>"
    );
    assert_eq!(
        Document::new(&name("", "a b", ""), Limits::default())
            .unwrap_err()
            .code,
        "E_XML_EDIT"
    );
}

#[test]
fn utf16_renders_as_utf8_with_its_declaration_rewritten() {
    let text = "<?xml version=\"1.0\" encoding=\"UTF-16\"?><a>\u{E9}</a>";
    let mut bytes = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let document = Document::parse(&bytes, Limits::default()).unwrap();
    assert_eq!(document.text(document.root() as i64), "\u{E9}");
    assert_eq!(
        String::from_utf8(document.render()).unwrap(),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><a>\u{E9}</a>"
    );
    // Declared legacy encodings decode.
    let latin = b"<?xml version='1.0' encoding='ISO-8859-1'?><a>\xE9</a>";
    let document = Document::parse(latin, Limits::default()).unwrap();
    assert_eq!(document.text(document.root() as i64), "\u{E9}");
    let sjis = b"<?xml version='1.0' encoding='Shift_JIS'?><a>\x82\xA0</a>";
    let document = Document::parse(sjis, Limits::default()).unwrap();
    assert_eq!(document.text(document.root() as i64), "\u{3042}");
    assert_eq!(
        code(b"<?xml version='1.0' encoding='x-unknown'?><a/>"),
        "E_XML_ENCODING"
    );
    assert_eq!(code(b"<a>\xFF</a>"), "E_XML_ENCODING");
    assert_eq!(
        code(b"<?xml version='1.0' encoding='UTF-16'?><a/>"),
        "E_XML_ENCODING"
    );
}

#[test]
fn well_formedness_errors_are_typed_with_positions() {
    let error = Document::parse(b"<a>\n  <b></c></a>", Limits::default()).unwrap_err();
    assert_eq!(
        (error.code, error.line, error.column),
        ("E_XML_PARSE", 2, 6)
    );
    for bad in [
        "<a>",
        "<a></b>",
        "<a/><b/>",
        "text",
        "<a>&unknown;</a>",
        "<a>&#0;</a>",
        "<a x='1' x='2'/>",
        "<a>]]></a>",
        "<a><!-- a -- b --></a>",
        "<?xml version='2.0'?><a/>",
        " <?xml version='1.0'?><a/>",
        "<a b='<'/>",
        "<a\u{1}/>",
        "<!DOCTYPE a><!DOCTYPE a><a/>",
        "<a/>x",
        "<a><?xml x?></a>",
        "<1a/>",
    ] {
        assert_eq!(code(bad.as_bytes()), "E_XML_PARSE", "{bad}");
    }
    for bad in [
        "<p:a/>",
        "<a xmlns:p=''/>",
        "<a xmlns:xml='urn:x'/>",
        "<a:b:c/>",
        "<a xmlns:p='u' xmlns:q='u' p:x='1' q:x='2'/>",
        "<a><?p:i?></a>",
    ] {
        assert_eq!(code(bad.as_bytes()), "E_XML_NAMESPACE", "{bad}");
    }
    assert_eq!(
        code(b"<!DOCTYPE a [<!ENTITY x 'y'>]><a>&x;</a>"),
        "E_XML_DOCTYPE"
    );
    // A DOCTYPE without an internal subset is skipped, and comes back untouched.
    let skipped = "<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.0//EN\" \"x.dtd\">\n<html/>";
    assert_eq!(parse(skipped).render(), skipped.as_bytes());
}

#[test]
fn hostile_inputs_end_in_typed_errors_quickly() {
    let started = Instant::now();
    let laughs = "<?xml version=\"1.0\"?><!DOCTYPE lolz [<!ENTITY lol \"lol\"><!ENTITY lol2 \"&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;\"><!ENTITY lol3 \"&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;\">]><lolz>&lol3;</lolz>";
    assert_eq!(code(laughs.as_bytes()), "E_XML_DOCTYPE");
    let external = "<?xml version=\"1.0\"?><!DOCTYPE foo [<!ENTITY xxe SYSTEM \"file:///etc/passwd\">]><foo>&xxe;</foo>";
    assert_eq!(code(external.as_bytes()), "E_XML_DOCTYPE");
    let deep = "<a>".repeat(1_000_000);
    let error = Document::parse(deep.as_bytes(), Limits::default()).unwrap_err();
    assert_eq!(error.code, "E_XML_LIMIT");
    assert!(error.message.contains("max_depth"));
    let mut reader = Reader::from_bytes(deep.as_bytes(), Limits::default()).unwrap();
    let error = loop {
        match reader.pull() {
            Ok(_) => continue,
            Err(error) => break error,
        }
    };
    assert_eq!(error.code, "E_XML_LIMIT");
    // One 1 GB attribute value, arriving in pieces: refused at max_text_bytes, without holding it.
    let mut reader = Reader::new(Limits::default());
    reader.feed(b"<a v=\"", false).unwrap();
    let piece = vec![b'x'; 1 << 20];
    let mut fed = 0u64;
    let error = loop {
        match reader.pull() {
            Ok(Pull::NeedInput) => {
                fed += piece.len() as u64;
                assert!(fed <= 1_000_000_000);
                if let Err(error) = reader.feed(&piece, false) {
                    break error;
                }
            }
            Ok(Pull::Event(event)) => panic!("{event:?}"),
            Err(error) => break error,
        }
    };
    assert_eq!(error.code, "E_XML_LIMIT");
    assert!(fed < 64 << 20, "{fed}");
    // A 1 GB document is refused by max_bytes before it is read, when the limit says so.
    let tight = Limits {
        max_bytes: 1 << 20,
        ..Limits::default()
    };
    assert_eq!(
        Document::parse(&vec![b' '; (1 << 20) + 1], tight)
            .unwrap_err()
            .code,
        "E_XML_LIMIT"
    );
    let nodes = Limits {
        max_nodes: 10,
        ..Limits::default()
    };
    assert_eq!(
        Document::parse("<a>".repeat(20).as_bytes(), nodes)
            .unwrap_err()
            .code,
        "E_XML_LIMIT"
    );
    let attrs = Limits {
        max_attributes: 2,
        ..Limits::default()
    };
    assert_eq!(
        Document::parse(b"<a x='1' y='2' z='3'/>", attrs)
            .unwrap_err()
            .code,
        "E_XML_LIMIT"
    );
    let names = Limits {
        max_name_bytes: 4,
        ..Limits::default()
    };
    assert_eq!(
        Document::parse(b"<abcdef/>", names).unwrap_err().code,
        "E_XML_LIMIT"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn every_truncation_of_a_small_document_is_a_typed_error() {
    let bytes = WORD.as_bytes();
    let trimmed_end = WORD.trim_end().len();
    for cut in 0..trimmed_end {
        let result = Document::parse(&bytes[..cut], Limits::default());
        let error = result.unwrap_err();
        assert!(
            matches!(error.code, "E_XML_PARSE" | "E_XML_ENCODING"),
            "{cut}: {error}"
        );
        // The stream reader agrees.
        let mut reader = Reader::from_bytes(&bytes[..cut], Limits::default()).unwrap();
        let streamed = loop {
            match reader.pull() {
                Ok(Pull::Event(event)) if event.kind == EventKind::Eof => break None,
                Ok(Pull::Event(_)) => continue,
                Ok(Pull::NeedInput) => panic!("a whole source never needs input"),
                Err(error) => break Some(error.code),
            }
        };
        assert_eq!(streamed, Some(error.code), "{cut}");
    }
}

fn events(reader: &mut Reader) -> Vec<String> {
    let mut out = Vec::new();
    loop {
        match reader.pull().unwrap() {
            Pull::NeedInput => panic!("needs input"),
            Pull::Event(event) => {
                let line = format!(
                    "{} {} {:?} {:?} {}",
                    event.kind.name(),
                    event.name.local,
                    event
                        .attributes
                        .iter()
                        .map(|(n, v)| format!("{}={v}", n.local))
                        .collect::<Vec<_>>(),
                    event.text,
                    event.empty
                );
                out.push(line);
                if event.kind == EventKind::Eof {
                    return out;
                }
            }
        }
    }
}

#[test]
fn the_stream_reader_and_its_pieces_agree() {
    let mut reader = Reader::from_bytes(WORD.as_bytes(), Limits::default()).unwrap();
    let whole = events(&mut reader);
    assert_eq!(whole[0], "start document [\"w=http://schemas.openxmlformats.org/wordprocessingml/2006/main\", \"r=urn:r\"] \"\" false");
    assert!(whole.contains(&"text  [] \" Hello <world> \u{1F600}\" false".to_string()));
    assert!(whole.contains(&"start p [] \"\" true".to_string()));
    assert!(whole.contains(&"cdata  [] \"a<b\" false".to_string()));
    // Fed a byte at a time, the events are the same.
    for piece in [1usize, 2, 3, 7, 64] {
        let mut reader = Reader::new(Limits::default());
        let mut out = Vec::new();
        let bytes = WORD.as_bytes();
        let mut at = 0;
        loop {
            match reader.pull().unwrap() {
                Pull::NeedInput => {
                    let end = (at + piece).min(bytes.len());
                    reader.feed(&bytes[at..end], end == bytes.len()).unwrap();
                    at = end;
                }
                Pull::Event(event) => {
                    let line = format!(
                        "{} {} {:?} {:?} {}",
                        event.kind.name(),
                        event.name.local,
                        event
                            .attributes
                            .iter()
                            .map(|(n, v)| format!("{}={v}", n.local))
                            .collect::<Vec<_>>(),
                        event.text,
                        event.empty
                    );
                    out.push(line);
                    if event.kind == EventKind::Eof {
                        break;
                    }
                }
            }
        }
        assert_eq!(out, whole, "piece {piece}");
    }
}

#[test]
fn skip_passes_an_element() {
    let mut reader =
        Reader::from_bytes(b"<a><b><c/>x<d>y</d></b><e/></a>", Limits::default()).unwrap();
    let Pull::Event(a) = reader.pull().unwrap() else {
        panic!()
    };
    assert_eq!(a.name.local, "a");
    let Pull::Event(b) = reader.pull().unwrap() else {
        panic!()
    };
    assert_eq!(b.name.local, "b");
    assert!(reader.skip().unwrap());
    let Pull::Event(e) = reader.pull().unwrap() else {
        panic!()
    };
    assert_eq!((e.kind, e.name.local.as_str()), (EventKind::Start, "e"));
    assert!(reader.skip().unwrap());
    let Pull::Event(end) = reader.pull().unwrap() else {
        panic!()
    };
    assert_eq!((end.kind, end.name.local.as_str()), (EventKind::End, "a"));
}

#[test]
fn the_writer() {
    let mut writer = Writer::new();
    writer.declaration().unwrap();
    writer.start(&name("urn:s", "sheet", ""), &[]).unwrap();
    writer
        .start(
            &name("urn:s", "row", ""),
            &[
                (name("", "r", ""), "1".into()),
                (name("urn:x", "t", "x"), "a\"<".into()),
            ],
        )
        .unwrap();
    writer.text("1 < 2 & 3").unwrap();
    writer.end().unwrap();
    writer.start(&name("urn:s", "empty", ""), &[]).unwrap();
    writer.end().unwrap();
    assert_eq!(writer.finish().unwrap_err().code, "E_XML_WRITE");
    writer.end().unwrap();
    let bytes = writer.finish().unwrap();
    assert_eq!(
        String::from_utf8(bytes.clone()).unwrap(),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><sheet xmlns=\"urn:s\"><row xmlns:x=\"urn:x\" r=\"1\" x:t=\"a&quot;&lt;\">1 &lt; 2 &amp; 3</row><empty/></sheet>"
    );
    Document::parse(&bytes, Limits::default()).unwrap();
    let mut writer = Writer::new();
    assert_eq!(writer.end().unwrap_err().code, "E_XML_WRITE");
    assert_eq!(writer.text("x").unwrap_err().code, "E_XML_WRITE");
    writer.start(&name("", "a", ""), &[]).unwrap();
    writer.end().unwrap();
    assert_eq!(
        writer.start(&name("", "b", ""), &[]).unwrap_err().code,
        "E_XML_WRITE"
    );
    assert_eq!(writer.declaration().unwrap_err().code, "E_XML_WRITE");
    assert_eq!(guion_xml::escape_text("<&>"), "&lt;&amp;&gt;");
    assert_eq!(guion_xml::escape_attribute("\"\t"), "&quot;&#9;");
}
