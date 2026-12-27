#!/usr/bin/env python3
"""Checks .docx and .odt files, or folders of their parts, against the published schemas.

usage: check-office-files.py SCHEMAS FILE...

SCHEMAS is a folder with `odf.rng` and `manifest.rng` (OpenDocument 1.4, from
docs.oasis-open.org) and `ooxml/` (the XML Schemas of ECMA-376 part 4, Transitional, with
www.w3.org/2001/xml.xsd beside them). They are not part of this
repository. It needs lxml. Attributes and elements of the extension namespaces that
each format allows and its schema leaves out (`w14`, `w15`, `mc`, `loext`) are taken out first.
"""
import copy
import pathlib
import sys
import zipfile

from lxml import etree

EXTENSIONS = (
    "http://schemas.microsoft.com/",
    "http://schemas.openxmlformats.org/markup-compatibility/2006",
    "urn:org:documentfoundation:",
)


def parts(path):
    if path.is_dir():
        for file in sorted(path.rglob("*")):
            if file.is_file():
                yield file.relative_to(path).as_posix(), file.read_bytes()
    else:
        with zipfile.ZipFile(path) as package:
            for name in package.namelist():
                yield name, package.read(name)


def plain(root):
    for node in list(root.iter()):
        if not isinstance(node.tag, str):
            continue
        for name in list(node.attrib):
            if name.startswith("{" + EXTENSIONS[0]) or any(name.startswith("{" + e) for e in EXTENSIONS):
                del node.attrib[name]
        if any(node.tag.startswith("{" + e) for e in EXTENSIONS) and node.getparent() is not None:
            node.getparent().remove(node)
    return root


def one_name_each(tree):
    """An element of several names as a choice of elements, which is all libxml2 reads rightly."""
    rng = "{http://relaxng.org/ns/structure/1.0}"
    for element in list(tree.getroot().iter(rng + "element")):
        names = element[0] if len(element) and element[0].tag == rng + "choice" else None
        if names is None or any(name.tag != rng + "name" for name in names):
            continue
        choice = etree.Element(rng + "choice", nsmap=element.nsmap)
        for name in names:
            each = copy.deepcopy(element)
            each[0].getparent().replace(each[0], copy.deepcopy(name))
            choice.append(each)
        choice.tail = element.tail
        element.getparent().replace(element, choice)
    return tree


def main():
    schemas = pathlib.Path(sys.argv[1])
    odf = etree.RelaxNG(one_name_each(etree.parse(str(schemas / "odf.rng"))))
    manifest = etree.RelaxNG(etree.parse(str(schemas / "manifest.rng")))
    wml = etree.parse(str(schemas / "ooxml" / "wml.xsd"))
    for found in wml.getroot().iter("{http://www.w3.org/2001/XMLSchema}import"):
        if found.get("namespace") == "http://www.w3.org/XML/1998/namespace":
            found.set("schemaLocation", "xml.xsd")
    word = etree.XMLSchema(wml)
    bad = checked = 0
    for given in sys.argv[2:]:
        path = pathlib.Path(given)
        for name, data in parts(path):
            if not name.endswith((".xml", ".rels")):
                continue
            root = plain(etree.fromstring(data))
            space = etree.QName(root).namespace
            if space.endswith("wordprocessingml/2006/main"):
                schema = word
            elif space.endswith(":office:1.0"):
                schema = odf
            elif space.endswith(":manifest:1.0"):
                schema = manifest
            else:
                continue
            checked += 1
            if not schema.validate(root):
                bad += 1
                for error in list(schema.error_log)[:4]:
                    print(f"{path.name} {name}:{error.line}:{error.column}: {error.message[:400]}")
    print(f"{checked} parts checked, {bad} not valid")
    return bad > 0


sys.exit(main())
