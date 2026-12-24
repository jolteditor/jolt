#!/usr/bin/env python3
"""Collects what IntelliJ's settings show of each postfix template, its description and an example before and after, in
crates/jolt-editor/postfix-templates.

Usage: scripts/postfix-templates.py [upstream/intellij-community]
"""

import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
UPSTREAM = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "upstream/intellij-community"
TARGET = ROOT / "crates/jolt-editor/postfix-templates"

# The folder of each template (its class), by its key; by its example where several have the same.
JAVA = {
    "NotExpression": ["!", "not"],
    "Argument": ["arg"],
    "AssertStatement": ["assert"],
    "CastExpression": ["cast"],
    "CastVar": ["castvar"],
    "ElseStatement": ["else"],
    "Foreach": ["for", "iter"],
    "ForAscending": ["fori"],
    "ForDescending": ["forr"],
    "Format": ["format"],
    "IfStatement": ["if"],
    "InstanceofExpression": ["inst", "instanceof"],
    "Iop": ["iop"],
    "Lambda": ["lambda"],
    "NewExpression": ["new"],
    "NotNullCheck": ["nn", "notnull"],
    "IsNullCheck": ["null"],
    "Optional": ["opt"],
    "ParenthesizedExpression": ["par"],
    "ObjectsRequireNonNull": ["reqnonnull"],
    "ReturnStatement": ["return"],
    "Serr": ["serr"],
    "Souf": ["souf"],
    "Sout": ["sout"],
    "Soutv": ["soutv"],
    "Stream": ["stream"],
    "SwitchStatement": ["switch"],
    "SynchronizedStatement": ["synchronized"],
    "ThrowException": ["throw"],
    "AsListToList": ["Arrays.asList(exp)"],
    "ListOfToList": ["List.of(exp)"],
    "NewArrayListToList": ["new ArrayList<>(exp)"],
    "NewHashSetToSet": ["toSet"],
    "JavaUtilDateToLocalDate": ["toLocalDate"],
    "LocalDateToJavaSqlDate": ["toSqlDate"],
    "TryStatement": ["try"],
    "TryWithResources": ["twr"],
    "IntroduceVariable": ["var"],
    "WhileStatement": ["while"],
}
PYTHON = {
    "PyAwait": ["await"],
    "PyCallWrap": ["dict", "list", "set", "str", "tuple"],
    "PyCast": ["cast"],
    "PyComprehension": ["compg", "compl", "comps"],
    "PyDictComprehension": ["compd"],
    "PyForEnumerate": ["enum", "fore", "itere"],
    "PyFor": ["for", "iter"],
    "PyIf": ["if"],
    "PyIsInstance": ["isinstance"],
    "PyIsNone": ["ifn"],
    "PyIsNotNone": ["ifnn"],
    "PyLen": ["len"],
    "PyMain": ["main"],
    "PyNot": ["not"],
    "PyParenthesizedExpression": ["par"],
    "PyPrint": ["print"],
    "PyReturn": ["return"],
    "PyStatementKeyword": ["raise", "yield"],
    "PyWhile": ["while"],
    "PyWith": ["with"],
}
LANGUAGES = {
    "Java": ("java/java-impl/resources/postfixTemplates", "java", JAVA),
    "Python": ("python/python-code-insight/resources/postfixTemplates", "py", PYTHON),
}


def text(path):
    return path.read_text(encoding="utf-8").replace("\r", "")


def description(path):
    html = re.sub(r"<!--.*?-->", "", text(path), flags=re.S)
    body = re.search(r"<body>(.*)</body>", html, re.S)
    return re.sub(r"\s+", " ", body[1] if body else html).strip()


def main():
    TARGET.mkdir(exist_ok=True)
    for language, (folder, extension, templates) in LANGUAGES.items():
        root = ET.Element("templates")
        for name, ids in templates.items():
            source = UPSTREAM / folder / f"{name}PostfixTemplate"
            element = ET.SubElement(root, "template", ids="|".join(ids))
            ET.SubElement(element, "description").text = description(source / "description.html")
            ET.SubElement(element, "before").text = text(source / f"before.{extension}.template")
            ET.SubElement(element, "after").text = text(source / f"after.{extension}.template")
        ET.indent(root)
        notice = f"<!-- Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.\nModified by the Jolt authors: collected by scripts/postfix-templates.py from {folder} in intellij-community. -->\n"
        (TARGET / f"{language}.xml").write_text(notice + ET.tostring(root, encoding="unicode") + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
