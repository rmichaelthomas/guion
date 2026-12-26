"""Writes marks.docx and marks.odt: footnotes, comments, hyperlinks, tracked changes and merged
cells, hand-written so that each construct is known. Run with any Python 3."""
import zipfile

W = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
     'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"')
REL = 'http://schemas.openxmlformats.org/officeDocument/2006/relationships/'


def zipped(name, parts):
    with zipfile.ZipFile(name, 'w', zipfile.ZIP_DEFLATED) as z:
        for part, text in parts:
            info = zipfile.ZipInfo(part, (2020, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_STORED if part == 'mimetype' else zipfile.ZIP_DEFLATED
            z.writestr(info, text)


def run(text, props=''):
    return f'<w:r><w:rPr>{props}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>'


def rels(*entries):
    body = ''.join(
        f'<Relationship Id="{i}" Type="{REL}{kind}" Target="{target}"'
        + (' TargetMode="External"' if external else '') + '/>'
        for i, kind, target, external in entries)
    return f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{body}</Relationships>'


cell = lambda text, props='': f'<w:tc><w:tcPr>{props}</w:tcPr><w:p>{run(text)}</w:p></w:tc>'
body = (
    f'<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr>{run("Marks")}</w:p>'
    f'<w:p>{run("kept ")}<w:ins w:author="Ada" w:date="2026-01-02T00:00:00Z">{run("added ")}</w:ins>'
    '<w:del w:author="Bob" w:date="2026-01-03T00:00:00Z"><w:r><w:delText>removed </w:delText></w:r></w:del>'
    f'<w:hyperlink r:id="h1">{run("site")}</w:hyperlink>{run(" and note")}'
    '<w:r><w:footnoteReference w:id="1"/></w:r></w:p>'
    f'<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> HYPERLINK "https://example.org/field" </w:instrText></w:r>'
    f'<w:r><w:fldChar w:fldCharType="separate"/></w:r>{run("field link")}<w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>'
    f'<w:p><w:pPr><w:rPr><w:del w:author="Bob"/></w:rPr></w:pPr>{run("joined ")}</w:p><w:p>{run("paragraph")}</w:p>'
    '<w:tbl><w:tr>' + cell('wide', '<w:gridSpan w:val="2"/>') + cell('tall', '<w:vMerge w:val="restart"/>') + '</w:tr>'
    '<w:tr>' + cell('a') + cell('b') + cell('', '<w:vMerge/>') + '</w:tr></w:tbl>'
    '<w:p><w:r><w:sym w:font="Symbol" w:char="F06D"/></w:r>' + run('g &amp; &lt;tags&gt;') + '</w:p>'
)
zipped('marks.docx', [
    ('[Content_Types].xml', '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>'),
    ('_rels/.rels', rels(('r1', 'officeDocument', 'word/document.xml', False))),
    ('word/document.xml', f'<w:document {W}><w:body>{body}</w:body></w:document>'),
    ('word/_rels/document.xml.rels', rels(
        ('h1', 'hyperlink', 'https://example.org/', True), ('f', 'footnotes', 'footnotes.xml', False),
        ('c', 'comments', 'comments.xml', False), ('s', 'styles', 'styles.xml', False))),
    ('word/styles.xml', f'<w:styles {W}><w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/></w:style></w:styles>'),
    ('word/footnotes.xml', f'<w:footnotes {W}><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote>'
        f'<w:footnote w:id="1"><w:p>{run("The footnote.")}</w:p></w:footnote></w:footnotes>'),
    ('word/comments.xml', f'<w:comments {W}><w:comment w:id="0" w:author="Ada" w:date="2026-01-02T00:00:00Z"><w:p>{run("A comment.")}</w:p></w:comment></w:comments>'),
])

N = ' '.join(f'xmlns:{p}="urn:oasis:names:tc:opendocument:xmlns:{u}:1.0"' for p, u in [
    ('office', 'office'), ('text', 'text'), ('table', 'table'), ('style', 'style'),
    ('draw', 'drawing')]) + ' xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:xlink="http://www.w3.org/1999/xlink"'
info = lambda who: f'<office:change-info><dc:creator>{who}</dc:creator><dc:date>2026-01-02T00:00:00</dc:date></office:change-info>'
content = (
    f'<office:document-content {N}><office:body><office:text>'
    '<text:tracked-changes>'
    f'<text:changed-region text:id="c1"><text:insertion>{info("Ada")}</text:insertion></text:changed-region>'
    f'<text:changed-region text:id="c2"><text:deletion>{info("Bob")}<text:p>removed</text:p></text:deletion></text:changed-region>'
    '</text:tracked-changes>'
    '<text:h text:outline-level="2">Marks</text:h>'
    '<text:p>kept <text:change-start text:change-id="c1"/>added <text:change-end text:change-id="c1"/><text:change text:change-id="c2"/>'
    '<text:a xlink:href="https://example.org/">site</text:a> and note<text:note text:id="f1" text:note-class="footnote">'
    '<text:note-citation>1</text:note-citation><text:note-body><text:p>The footnote.</text:p></text:note-body></text:note>'
    '<office:annotation><dc:creator>Ada</dc:creator><dc:date>2026-01-02T00:00:00</dc:date><text:p>A comment.</text:p></office:annotation></text:p>'
    '<table:table><table:table-column table:number-columns-repeated="3"/>'
    '<table:table-row><table:table-cell table:number-columns-spanned="2"><text:p>wide</text:p></table:table-cell><table:covered-table-cell/>'
    '<table:table-cell table:number-rows-spanned="2"><text:p>tall</text:p></table:table-cell></table:table-row>'
    '<table:table-row><table:table-cell><text:p>a</text:p></table:table-cell><table:table-cell><text:p>b</text:p></table:table-cell><table:covered-table-cell/></table:table-row>'
    '</table:table></office:text></office:body></office:document-content>'
)
zipped('marks.odt', [('mimetype', 'application/vnd.oasis.opendocument.text'), ('content.xml', content)])
