#!/usr/bin/env python3
"""Copies IntelliJ's live templates to crates/jolt-editor/live-templates, with their descriptions from the message bundles.

Java's are written as IntelliJ's formatter leaves them, since Jolt has none, and without those that need the language level
or a value's expected type.

Usage: scripts/live-templates.py [upstream/intellij-community]
"""

import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
UPSTREAM = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "upstream/intellij-community"
TARGET = ROOT / "crates/jolt-editor/live-templates"

BUNDLES = {
    "messages.JavaBundle": "java/openapi/resources/messages/JavaBundle.properties",
    "messages.PyCodeInsightBundle": "python/python-code-insight/resources/messages/PyCodeInsightBundle.properties",
    "messages.CodeInsightBundle": "platform/lang-api/resources/messages/CodeInsightBundle.properties",
    "messages.ShBundle": "plugins/sh/core/resources/messages/ShBundle.properties",
}
FILES = {
    "Java": "java/java-impl/resources/liveTemplates/Java.xml",
    "Python": "python/python-code-insight/resources/liveTemplates/Python.xml",
    "html_xml": "xml/emmet/resources/liveTemplates/html_xml.xml",
    "zen_html": "xml/emmet/resources/liveTemplates/zen_html.xml",
    "ShellScript": "plugins/sh/backend/resources/liveTemplates/ShellScript.xml",
    "ShellScriptArray": "plugins/sh/backend/resources/liveTemplates/ShellScriptArray.xml",
}
# Contexts that need more than a syntax tree, or that no language here has.
NO_CONTEXTS = {
    "JAVA_CONSUMER",
    "XML_TEXT",
    "JSP",
    "JAVA_STATEMENT_WITH_STRUCTURED_CONCURRENCY_STATIC_FACTORY_METHODS_WITH_EXECUTION_EXCEPTION",
}


def properties(path):
    texts = {}
    lines = iter((UPSTREAM / path).read_text(encoding="utf-8").splitlines())
    for line in lines:
        if line.startswith("#") or "=" not in line:
            continue
        while line.endswith("\\"):
            line = line[:-1] + next(lines).lstrip()
        key, value = line.split("=", 1)
        value = re.sub(r"\\u([0-9a-fA-F]{4})", lambda code: chr(int(code[1], 16)), value)
        texts[key.strip()] = value.strip().replace("\\n", "\n").replace("\\", "").replace("''", "'")
    return texts


def formatted_java(text):
    """What the default code style makes of it, as far as these templates need."""
    text = text.replace("\r", "")
    text = re.sub(r"\b(for|if|while)\(", r"\1 (", text)
    text = re.sub(r"\)\{", ") {", text)
    text = re.sub(r"=\$CAST\$", "= $CAST$", text)
    text = text.replace("$CAST$ ", "$CAST$").replace("$ITERABLE_TYPE$)", "$ITERABLE_TYPE$)")
    text = re.sub(r"(\$\w+\$): \$MAP", r"\1 : $MAP", text)
    text = text.replace("($TYPE$)$EXPR$", "($TYPE$) $EXPR$")
    return re.sub(r"[ ]+\n", "\n", text)


def main():
    texts = {name: properties(path) for name, path in BUNDLES.items()}
    for name, path in FILES.items():
        group = ET.fromstring((UPSTREAM / path).read_text(encoding="utf-8"))
        for template in list(group):
            contexts = [option.get("name") for option in template.iter("option") if option.get("value") == "true"]
            if contexts and NO_CONTEXTS.issuperset(contexts):
                group.remove(template)
                continue
            for context in list(template.iter("context")):
                for option in list(context):
                    if option.get("name") in ("JSX_HTML", "TSX_HTML"):
                        context.remove(option)
                if len(context) == 0:
                    # Emmet's own templates, which it expands in HTML.
                    ET.SubElement(context, "option", name="HTML_TEXT", value="true")
            bundle, key = template.attrib.pop("resource-bundle", None), template.attrib.pop("key", None)
            if key:
                template.set("description", texts[bundle][key])
            if name == "Java":
                template.set("value", formatted_java(template.get("value")))
        ET.indent(group, "  ")
        text = ET.tostring(group, encoding="unicode").replace(" />", "/>")
        (TARGET / f"{name}.xml").write_text('<?xml version="1.0" encoding="UTF-8"?>\n' + text + "\n", encoding="utf-8")


main()
