//! `std:xml` and the text-encoding functions of `std:encoding` (artifact format 105), run
//! through the CLI: every error code raised, the tree, stream, file reader and writer, the grant
//! the file reader needs, and what `guion inspect` reports.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-xml-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("root")).unwrap();
        Scratch(dir)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn guion(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(dir)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts")
}

const HEAD: &str = "import \"std:xml\"\nimport \"std:encoding\"\nimport \"std:types\"\nimport \"std:text\"\n\nfn code_of(result: Result[XmlDocument, StdError]) -> Text:\n    match result:\n        Ok(document):\n            return \"ok\"\n        Err(problem):\n            return problem.code + \" \" + int_to_text(problem.line) + \":\" + int_to_text(problem.column)\n\nfn utf8(text: Text) -> Bytes:\n    return encoding_utf8_encode(text)\n\n";

/// Runs `body` as the inside of `fn run() -> Result[Int, StdError]` in the scratch folder (the
/// project root) and returns stdout.
fn run(scratch: &Scratch, body: &str) -> String {
    let source = format!("{HEAD}fn run() -> Result[Int, StdError]:\n{body}    return Ok(0)\n\nfn main() -> Int:\n    match run():\n        Ok(n):\n            return n\n        Err(problem):\n            print(\"ERR \" + problem.code + \" \" + problem.message)\n            return 1\n");
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let output = guion(&scratch.0, &["run", "main.gu"]);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn the_tree_reads_edits_and_renders_untouched_markup_byte_for_byte() {
    let scratch = Scratch::new("tree");
    let out = run(
        &scratch,
        r#"    let source = utf8("<?xml version='1.0' standalone=\"yes\"?>\n<!-- head -->\n<w:document xmlns:w=\"urn:w\"  a = '1'\tb=\"2\">\n  <w:p><w:t xml:space=\"preserve\"> one &amp; two </w:t></w:p>\n  <?pi data?><![CDATA[<raw>]]>\n</w:document>\n")
    let document = xml_parse(source)?
    assert(xml_render(document) == source)
    let root = xml_root(document)
    print(xml_kind(document, root) + " " + xml_name(document, root).namespace + " " + xml_name(document, root).local + " " + xml_name(document, root).prefix)
    let paragraphs = xml_child_elements(document, root, "urn:w", "p")
    print(int_to_text(len(paragraphs)))
    let run_node = xml_child_elements(document, paragraphs[0], "urn:w", "t")[0]
    print("[" + xml_text(document, run_node) + "]")
    print(unwrap(xml_attribute(document, run_node, "http://www.w3.org/XML/1998/namespace", "space")))
    print(int_to_text(len(xml_attributes(document, root))))
    let parent = unwrap(xml_parent(document, paragraphs[0]))
    print(int_to_text(parent.id - root.id))
    print(int_to_text(len(xml_children(document, root))))
    let done1 = xml_set_attribute(document, root, XmlName("", "a", ""), "one")?
    print(encoding_utf8_decode_lossy(xml_render(document)))
    let done2 = xml_set_text(document, run_node, "x < y")?
    let added = xml_append_element(document, root, XmlName("urn:other", "extra", "o"))?
    let text = xml_append_text(document, added, "new")?
    let before = xml_insert_element_before(document, paragraphs[0], XmlName("urn:w", "sectPr", "w"))?
    print(int_to_text(text.id - added.id))
    print(text_split(encoding_utf8_decode_lossy(xml_render(document)), "\n")[2])
    print(text_split(encoding_utf8_decode_lossy(xml_render(document)), "\n")[3])
    print(text_split(encoding_utf8_decode_lossy(xml_render(document)), "\n")[5])
    if xml_remove_attribute(document, root, "", "b")?:
        print("removed")
    let done3 = xml_remove(document, before)?
    print(text_split(encoding_utf8_decode_lossy(xml_render(document)), "\n")[2])
"#,
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "element urn:w document w");
    assert_eq!(lines[1], "1");
    assert_eq!(lines[2], "[ one & two ]");
    assert_eq!(lines[3], "preserve");
    assert_eq!(lines[4], "3", "xmlns:w, a and b: {out}");
    assert_eq!(lines[6], "6");
    // Changing one attribute changes only it: quote style, spacing and the rest stay.
    assert!(
        out.contains("<w:document xmlns:w=\"urn:w\"  a = 'one'\tb=\"2\">"),
        "{out}"
    );
    assert!(
        out.contains("<?xml version='1.0' standalone=\"yes\"?>\n<!-- head -->"),
        "{out}"
    );
    assert!(
        out.contains("<w:sectPr/><w:p><w:t xml:space=\"preserve\">x &lt; y</w:t></w:p>"),
        "{out}"
    );
    assert!(
        out.contains("<o:extra xmlns:o=\"urn:other\">new</o:extra>"),
        "{out}"
    );
    assert!(
        out.contains("<w:document xmlns:w=\"urn:w\"  a = 'one'>"),
        "{out}"
    );
}

#[test]
fn every_xml_error_code_is_raised_with_a_position_where_there_is_one() {
    let scratch = Scratch::new("errors");
    let out = run(
        &scratch,
        r#"    print(code_of(xml_parse(utf8("<a>\n  <b></a>"))))
    print(code_of(xml_parse(utf8("<?xml version=\"1.0\" encoding=\"klingon\"?><a/>"))))
    print(code_of(xml_parse(utf8("<!DOCTYPE a [<!ENTITY x \"y\">]><a>&x;</a>"))))
    print(code_of(xml_parse(utf8("<!DOCTYPE a [<!ENTITY lol \"lol\"><!ENTITY lol2 \"&lol;&lol;\">]><a>&lol2;</a>"))))
    print(code_of(xml_parse(utf8("<!DOCTYPE a [<!ENTITY x SYSTEM \"file:///etc/passwd\">]><a>&x;</a>"))))
    print(code_of(xml_parse(utf8("<!DOCTYPE a SYSTEM \"http://example.com/a.dtd\"><a/>"))))
    print(code_of(xml_parse(utf8("<p:a/>"))))
    print(code_of(xml_parse(utf8("<a xmlns:p=\"u\" xmlns:q=\"u\" p:x=\"1\" q:x=\"2\"/>"))))
    var limits = xml_limits_default()
    set limits.max_depth = 3
    print(code_of(xml_parse_limits(utf8("<a><b><c><d/></c></b></a>"), limits)))
    set limits = xml_limits_default()
    set limits.max_bytes = 4
    print(code_of(xml_parse_limits(utf8("<a></a>"), limits)))
    let document = xml_parse(utf8("<a><b/></a>"))?
    let b = xml_child_elements(document, xml_root(document), "", "b")[0]
    let done4 = xml_remove(document, b)?
    match xml_set_text(document, b, "x"):
        Ok(done):
            print("no")
        Err(problem):
            print(problem.code)
    print("[" + xml_kind(document, b) + "]")
    match xml_set_attribute(document, xml_root(document), XmlName("", "1bad", ""), "x"):
        Ok(done):
            print("no")
        Err(problem):
            print(problem.code)
    match xml_append_text(document, xml_root(document), "bell \u{7}"):
        Ok(done):
            print("no")
        Err(problem):
            print(problem.code)
    match xml_remove(document, xml_root(document)):
        Ok(done):
            print("no")
        Err(problem):
            print(problem.code)
    match xml_new(XmlName("", "not a name", "")):
        Ok(done):
            print("no")
        Err(problem):
            print(problem.code)
    let writer = xml_writer()
    let done5 = xml_write_start(writer, XmlName("", "a", ""), [])?
    match xml_writer_finish(writer):
        Ok(bytes):
            print("no")
        Err(problem):
            print(problem.code)
"#,
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "E_XML_PARSE 2:6", "the mismatched end tag: {out}");
    assert!(lines[1].starts_with("E_XML_ENCODING"), "{out}");
    assert!(lines[2].starts_with("E_XML_DOCTYPE"), "{out}");
    assert!(
        lines[3].starts_with("E_XML_DOCTYPE"),
        "billion laughs: {out}"
    );
    assert!(
        lines[4].starts_with("E_XML_DOCTYPE"),
        "external entity: {out}"
    );
    assert_eq!(
        lines[5], "ok",
        "a DOCTYPE with no internal subset is skipped: {out}"
    );
    assert!(lines[6].starts_with("E_XML_NAMESPACE"), "{out}");
    assert!(lines[7].starts_with("E_XML_NAMESPACE"), "{out}");
    assert!(lines[8].starts_with("E_XML_LIMIT"), "{out}");
    assert!(lines[9].starts_with("E_XML_LIMIT"), "{out}");
    assert_eq!(lines[10], "E_XML_NODE");
    assert_eq!(lines[11], "[]");
    assert_eq!(lines[12], "E_XML_EDIT");
    assert_eq!(lines[13], "E_XML_EDIT");
    assert_eq!(lines[14], "E_XML_EDIT");
    assert_eq!(lines[15], "E_XML_EDIT");
    assert_eq!(lines[16], "E_XML_WRITE");
}

#[test]
fn the_stream_reader_reports_events_and_skips() {
    let scratch = Scratch::new("stream");
    let out = run(
        &scratch,
        r#"    let reader = xml_reader(utf8("<?xml version=\"1.0\"?>\n<!-- c --><r xmlns=\"urn:r\"><skip><deep>x</deep></skip><e a=\"1\"/>t<![CDATA[d]]><?go now?></r>\n"), xml_limits_default())?
    var event = xml_next(reader)?
    while event.kind != "eof":
        var line = event.kind + " " + event.name.namespace + " " + event.name.local + " [" + event.text + "]"
        if event.empty:
            set line = line + " empty"
        var at = 0
        while at < len(event.attributes):
            set line = line + " " + event.attributes[at].name.local + "=" + event.attributes[at].value
            set at = at + 1
        print(line)
        if event.kind == "start" and event.name.local == "skip":
            let done6 = xml_skip(reader)?
        set event = xml_next(reader)?
    print(xml_escape_text("a<b>&c") + " " + xml_escape_attribute("\"q\"\t<"))
"#,
    );
    assert_eq!(
        out,
        "comment   [ c ]\nstart urn:r r [] xmlns=urn:r\nstart urn:r skip []\nstart urn:r e [] empty a=1\nend urn:r e []\ntext   [t]\ncdata   [d]\ninstruction  go [now]\nend urn:r r []\na&lt;b&gt;&amp;c &quot;q&quot;&#9;&lt;\n"
    );
}

/// An event counts against `max_collection_items` as six fields and four for each attribute:
/// three attributes fit under a limit of 20 and four do not.
#[test]
fn an_event_with_too_many_attributes_meets_the_collection_limit() {
    let scratch = Scratch::new("event-limit");
    std::fs::write(
        scratch.0.join("guion.toml"),
        "[package]\nname = \"limited\"\nversion = \"0.1.0\"\n\n[runtime]\nmax_collection_items = 20\n",
    )
    .unwrap();
    let read = |element: &str| {
        let source = format!(
            "{HEAD}fn main() -> Unit:\n    let reader = unwrap(xml_reader(utf8(\"{element}\"), xml_limits_default()))\n    let event = unwrap(xml_next(reader))\n    print(len(event.attributes))\n"
        );
        std::fs::write(scratch.0.join("main.gu"), source).unwrap();
        guion(&scratch.0, &["run", "main.gu"])
    };
    let three = read("<e a='' b='' c=''/>");
    assert_eq!(String::from_utf8_lossy(&three.stdout), "3\n");
    let four = read("<e a='' b='' c='' d=''/>");
    assert!(!four.status.success());
    let failed = String::from_utf8_lossy(&four.stderr);
    assert!(failed.contains("R_COLLECTION_LIMIT"), "{failed}");
}

#[test]
fn the_file_reader_reads_as_it_goes_inside_the_grant_only() {
    let scratch = Scratch::new("file");
    // Over three 1 MiB blocks, so the reader is fed more than once.
    let mut sheet = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<sheetData>");
    for row in 1..=100_000 {
        sheet.push_str(&format!("<row r=\"{row}\"><c><v>{row}</v></c></row>"));
    }
    sheet.push_str("</sheetData>");
    assert!(sheet.len() > 3 << 20);
    std::fs::write(scratch.0.join("sheet.xml"), &sheet).unwrap();
    let out = run(
        &scratch,
        r#"    let reader = xml_reader_file("sheet.xml", xml_limits_default())?
    var total = 0
    var in_value = false
    var event = xml_next(reader)?
    while event.kind != "eof":
        if event.kind == "start" and event.name.local == "v":
            set in_value = true
        if event.kind == "text" and in_value:
            set total = total + unwrap(text_parse_int(event.text))
            set in_value = false
        set event = xml_next(reader)?
    print(int_to_text(total))
    match xml_reader_file("../outside.xml", xml_limits_default()):
        Ok(r):
            print("no")
        Err(problem):
            print(problem.code)
    match xml_reader_file("missing.xml", xml_limits_default()):
        Ok(r):
            print("no")
        Err(problem):
            print(problem.code)
    var small = xml_limits_default()
    set small.max_bytes = 2000000
    let limited = xml_reader_file("sheet.xml", small)?
    var seen = xml_next(limited)
    var going = true
    while going:
        match seen:
            Ok(e):
                set seen = xml_next(limited)
            Err(problem):
                print(problem.code)
                set going = false
"#,
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], (100_000u64 * 100_001 / 2).to_string());
    assert!(
        lines[1].starts_with("R_"),
        "a path outside the grant: {out}"
    );
    assert_eq!(lines[2], "R_FILE_NOT_FOUND");
    assert_eq!(lines[3], "E_XML_LIMIT");
}

#[test]
fn the_writer_builds_namespaced_documents() {
    let scratch = Scratch::new("writer");
    let out = run(
        &scratch,
        r#"    let writer = xml_writer()
    let done7 = xml_write_declaration(writer)?
    let done8 = xml_write_start(writer, XmlName("urn:s", "sheet", ""), [XmlAttribute(XmlName("", "name", ""), "A & \"B\"")])?
    let done9 = xml_write_start(writer, XmlName("urn:s", "row", ""), [])?
    let done10 = xml_write_text(writer, "1 < 2")?
    let done11 = xml_write_end(writer)?
    let done12 = xml_write_start(writer, XmlName("urn:r", "id", "r"), [])?
    let done13 = xml_write_end(writer)?
    let done14 = xml_write_end(writer)?
    let bytes = xml_writer_finish(writer)?
    print(encoding_utf8_decode_lossy(bytes))
    let again = xml_parse(bytes)?
    print(xml_text(again, xml_root(again)))
"#,
    );
    assert_eq!(
        out,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><sheet xmlns=\"urn:s\" name=\"A &amp; &quot;B&quot;\"><row>1 &lt; 2</row><r:id xmlns:r=\"urn:r\"/></sheet>\n1 < 2\n"
    );
}

#[test]
fn declared_encodings_decode_and_render_as_utf8() {
    let scratch = Scratch::new("encodings");
    let out = run(
        &scratch,
        r#"    let latin = bytes_join([utf8("<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><a>caf"), hex_decode("e9")?, utf8("</a>")])
    let document = xml_parse(latin)?
    print(xml_text(document, xml_root(document)))
    print(encoding_utf8_decode_lossy(xml_render(document)))
    let sjis = bytes_join([utf8("<?xml version=\"1.0\" encoding=\"Shift_JIS\"?><a>"), hex_decode("82a0")?, utf8("</a>")])
    let japanese = xml_parse(sjis)?
    print(xml_text(japanese, xml_root(japanese)))
    let utf16 = hex_decode("fffe3c0061003e00e9003c002f0061003e00")?
    let wide = xml_parse(utf16)?
    print(encoding_utf8_decode_lossy(xml_render(wide)))
"#,
    );
    assert_eq!(
        out,
        "café\n<?xml version=\"1.0\" encoding=\"UTF-8\"?><a>café</a>\nあ\n<a>é</a>\n"
    );
}

#[test]
fn the_text_encoding_functions() {
    let scratch = Scratch::new("charset");
    let out = run(
        &scratch,
        r#"    print(encoding_decode(hex_decode("82a082a2")?, "shift_jis")?)
    print(encoding_decode(hex_decode("a4a2")?, "  EUC-JP ")?)
    print(encoding_decode(hex_decode("c4e3bac3")?, "gb2312")?)
    print(encoding_decode(hex_decode("a4a4")?, "big5")?)
    print(encoding_decode(hex_decode("b0a1")?, "euc-kr")?)
    print(encoding_decode(hex_decode("1b244224221b2842")?, "iso-2022-jp")?)
    print(encoding_decode(hex_decode("80")?, "latin1")?)
    print(encoding_decode(hex_decode("41ff")?, "utf-8")?)
    print(encoding_name("latin1")?)
    print(encoding_name("x-sjis")?)
    match encoding_decode_strict(hex_decode("4142ff")?, "utf-8"):
        Ok(text):
            print("no")
        Err(problem):
            print(problem.code + " " + problem.message)
    match encoding_name("klingon"):
        Ok(text):
            print("no")
        Err(problem):
            print(problem.code)
    match encoding_decode(hex_decode("41")?, "hz-gb-2312"):
        Ok(text):
            print("no")
        Err(problem):
            print(problem.code)
    print(encoding_utf8_decode_lossy(quoted_printable_decode(utf8("caf=c3=A9 =  \r\nnext=\nline  \r\n=ZZ"))))
    let encoded = quoted_printable_encode(utf8("caf\u{e9} = tab\t\r\nend "))
    print(encoding_utf8_decode_lossy(encoded))
    assert(quoted_printable_decode(encoded) == utf8("caf\u{e9} = tab\t\r\nend "))
"#,
    );
    assert_eq!(
        out,
        "あい\nあ\n你好\n中\n가\nあ\n€\nA\u{fffd}\nwindows-1252\nShift_JIS\nE_ENCODING_INVALID the bytes are not valid UTF-8 at offset 2\nE_ENCODING_LABEL\nE_ENCODING_UNAVAILABLE\ncafé nextline\r\n=ZZ\ncaf=C3=A9 =3D tab=09\r\nend=20\n"
    );
}

#[test]
fn inspect_reports_no_effect_for_xml_and_a_file_read_for_the_file_reader() {
    let scratch = Scratch::new("inspect");
    let effects = |source: &str| -> Vec<String> {
        std::fs::write(scratch.0.join("p.gu"), source).unwrap();
        let output = guion(&scratch.0, &["inspect", "--json", "p.gu"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap();
        report["required_effects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|effect| effect.as_str().unwrap().to_owned())
            .collect()
    };
    let pure = effects("import \"std:xml\"\nimport \"std:encoding\"\nfn main() -> Int:\n    let d = xml_parse(encoding_utf8_encode(\"<a/>\"))\n    let t = encoding_decode(encoding_utf8_encode(\"a\"), \"latin1\")\n    let w = xml_writer()\n    return 0\n");
    assert!(pure.is_empty(), "{pure:?}");
    let file = effects("import \"std:xml\"\nfn main() -> Int:\n    let r = xml_reader_file(\"a.xml\", xml_limits_default())\n    return 0\n");
    assert_eq!(file, vec!["filesystem.read".to_owned()]);
}

#[test]
fn programs_using_xml_are_artifact_format_105() {
    let scratch = Scratch::new("format");
    std::fs::write(
        scratch.0.join("p.gu"),
        "import \"std:xml\"\nfn main() -> Int:\n    print(xml_escape_text(\"<\"))\n    return 0\n",
    )
    .unwrap();
    let output = guion(
        &scratch.0,
        &["build", "--json", "p.gu", "--output", "p.gub"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["artifact_format"].as_u64(),
        Some(guion_model::Artifact::CURRENT_VERSION as u64),
        "{report:?}"
    );
}
