// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/options/colors/pages/GeneralColorsPage.kt
// - platform/lang-impl/src/com/intellij/openapi/options/colors/pages/DefaultLanguageColorsPage.java
// - xml/xml-common/src/com/intellij/openapi/options/colors/pages/HTMLColorsPage.java
// - json/src/com/intellij/json/highlighting/JsonColorsPage.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/highlighting/MarkdownColorSettingsPage.java
// - python/python-syntax/src/com/jetbrains/python/highlighting/PythonColorsPage.java
// - plugins/sh/core/src/com/intellij/sh/highlighter/ShColorPage.java
// - xml/xml-common/src/com/intellij/openapi/options/colors/pages/XMLColorsPage.java
// - plugins/yaml/src/YAMLColorsPage.java
// - plugins/markdown/core/resources/org/intellij/plugins/markdown/highlighting/SampleDocument.md

//! The texts that show the options of the color pages: with tags around the places that have a key's attributes.
//! Written by `scripts/color-pages.py`.

use super::preview::SampleText;

pub const GENERAL: SampleText = SampleText {
    file: None,
    tags: &[
        ("folded_text", "FOLDED_TEXT_ATTRIBUTES"),
        ("folded_text_with_highlighting", "WARNING_ATTRIBUTES"),
        ("deleted_text", "DELETED_TEXT_ATTRIBUTES"),
        ("search_result", "SEARCH_RESULT_ATTRIBUTES"),
        ("search_result_wr", "WRITE_SEARCH_RESULT_ATTRIBUTES"),
        ("search_text", "TEXT_SEARCH_RESULT_ATTRIBUTES"),
        ("identifier", "IDENTIFIER_UNDER_CARET_ATTRIBUTES"),
        ("identifier_write", "WRITE_IDENTIFIER_UNDER_CARET_ATTRIBUTES"),
        ("template_active", "LIVE_TEMPLATE_ATTRIBUTES"),
        ("template_var", "TEMPLATE_VARIABLE_ATTRIBUTES"),
        ("injected_lang", "INJECTED_LANGUAGE_FRAGMENT"),
        ("todo", "TODO_DEFAULT_ATTRIBUTES"),
        ("hyperlink", "HYPERLINK_ATTRIBUTES"),
        ("hyperlink_f", "FOLLOWED_HYPERLINK_ATTRIBUTES"),
        ("ref_hyperlink", "CTRL_CLICKABLE"),
        ("inactive_hyperlink", "INACTIVE_HYPERLINK_ATTRIBUTES"),
        ("wrong_ref", "WRONG_REFERENCES_ATTRIBUTES"),
        ("deprecated", "DEPRECATED_ATTRIBUTES"),
        ("for_removal", "MARKED_FOR_REMOVAL_ATTRIBUTES"),
        ("unused", "NOT_USED_ELEMENT_ATTRIBUTES"),
        ("error", "ERRORS_ATTRIBUTES"),
        ("warning", "WARNING_ATTRIBUTES"),
        ("weak_warning", "INFO_ATTRIBUTES"),
        ("server_error", "GENERIC_SERVER_ERROR_OR_WARNING"),
        ("server_duplicate", "DUPLICATE_FROM_SERVER"),
        ("runtime_error", "RUNTIME_ERROR"),
        ("template_inactive", "LIVE_TEMPLATE_INACTIVE_SEGMENT"),
    ],
    hints: &[],
    colors: &[("folded_text_with_highlighting", "FOLDED_TEXT_BORDER_COLOR")],
    text: r#"<todo>//TODO: Visit Web resources:</todo>
Home Page: <hyperlink_f>http://www.example.com</hyperlink_f>
Developer Community: <hyperlink>https://www.example.com/devnet</hyperlink>
<ref_hyperlink>ReferenceHyperlink</ref_hyperlink>
Inactive hyperlink in code: "<inactive_hyperlink>http://example.com</inactive_hyperlink>"

Search:
  <search_result_wr>result</search_result_wr> = "<search_text>text</search_text>, <search_text>text</search_text>, <search_text>text</search_text>";
  <identifier_write>i</identifier_write> = <search_result>result</search_result>
  return <identifier>i;</identifier>

<folded_text>Folded text</folded_text>
<folded_text_with_highlighting>Folded text with highlighting</folded_text_with_highlighting>
<deleted_text>Deleted text</deleted_text>
Live template: <template_active>active</template_active> <template_inactive>inactive</template_inactive> <template_var>$VARIABLE$</template_var>
Injected language: <injected_lang>\.(gif|jpg|png)$</injected_lang>

Code Inspections:
  <error>Error</error>
  <warning>Warning</warning>
  <weak_warning>Weak warning</weak_warning>
  <deprecated>Deprecated symbol</deprecated>
  <for_removal>Deprecated symbol marked for removal</for_removal>
  <unused>Unused symbol</unused>
  <wrong_ref>Unknown symbol</wrong_ref>
  <runtime_error>Runtime problem</runtime_error>
  <server_error>Problem from server</server_error>
  <server_duplicate>Duplicate from server</server_duplicate>
"#,
};

pub const LANGUAGE_DEFAULTS: SampleText = SampleText {
    file: None,
    tags: &[
        ("bad_char", "FAKE_BAD_CHAR"),
        ("template_language", "DEFAULT_TEMPLATE_LANGUAGE_COLOR"),
        ("identifier", "DEFAULT_IDENTIFIER"),
        ("number", "DEFAULT_NUMBER"),
        ("keyword", "DEFAULT_KEYWORD"),
        ("string", "DEFAULT_STRING"),
        ("line_comment", "DEFAULT_LINE_COMMENT"),
        ("block_comment", "DEFAULT_BLOCK_COMMENT"),
        ("operation_sign", "DEFAULT_OPERATION_SIGN"),
        ("braces", "DEFAULT_BRACES"),
        ("doc_comment", "DEFAULT_DOC_COMMENT"),
        ("dot", "DEFAULT_DOT"),
        ("semicolon", "DEFAULT_SEMICOLON"),
        ("comma", "DEFAULT_COMMA"),
        ("brackets", "DEFAULT_BRACKETS"),
        ("parenths", "DEFAULT_PARENTHS"),
        ("func_decl", "DEFAULT_FUNCTION_DECLARATION"),
        ("func_call", "DEFAULT_FUNCTION_CALL"),
        ("param", "DEFAULT_PARAMETER"),
        ("class_name", "DEFAULT_CLASS_NAME"),
        ("class_ref", "DEFAULT_CLASS_REFERENCE"),
        ("inst_method", "DEFAULT_INSTANCE_METHOD"),
        ("inst_field", "DEFAULT_INSTANCE_FIELD"),
        ("static_method", "DEFAULT_STATIC_METHOD"),
        ("static_field", "DEFAULT_STATIC_FIELD"),
        ("label", "DEFAULT_LABEL"),
        ("local_var", "DEFAULT_LOCAL_VARIABLE"),
        ("global_var", "DEFAULT_GLOBAL_VARIABLE"),
        ("const", "DEFAULT_CONSTANT"),
        ("interface", "DEFAULT_INTERFACE_NAME"),
        ("doc_markup", "DEFAULT_DOC_MARKUP"),
        ("doc_tag", "DEFAULT_DOC_COMMENT_TAG"),
        ("doc_tag_value", "DEFAULT_DOC_COMMENT_TAG_VALUE"),
        ("valid_esc_seq", "DEFAULT_VALID_STRING_ESCAPE"),
        ("invalid_esc_seq", "DEFAULT_INVALID_STRING_ESCAPE"),
        ("predefined", "DEFAULT_PREDEFINED_SYMBOL"),
        ("metadata", "DEFAULT_METADATA"),
        ("tag", "DEFAULT_TAG"),
        ("attribute", "DEFAULT_ATTRIBUTE"),
        ("entity", "DEFAULT_ENTITY"),
        ("reassigned_local", "DEFAULT_REASSIGNED_LOCAL_VARIABLE"),
        ("highlighted_reference", "DEFAULT_HIGHLIGHTED_REFERENCE"),
    ],
    hints: &[
        ("parameter_hint", "INLINE_PARAMETER_HINT"),
        ("parameter_hint_highlighted", "INLINE_PARAMETER_HINT_HIGHLIGHTED"),
        ("parameter_hint_current", "INLINE_PARAMETER_HINT_CURRENT"),
        ("inlay_default", "INLAY_DEFAULT"),
        ("inlay_text_without_background", "INLAY_DEFAULT"),
    ],
    colors: &[],
    text: r#"Bad characters: <bad_char>????</bad_char>
<keyword>Keyword</keyword>
<identifier>Identifier</identifier>
<string>'String <valid_esc_seq>\n</valid_esc_seq><invalid_esc_seq>\?</invalid_esc_seq>'</string>
<number>12345</number>
<operation_sign>Operator</operation_sign>
Dot: <dot>.</dot> comma: <comma>,</comma> semicolon: <semicolon>;</semicolon>
<braces>{</braces> Braces <braces>}</braces>
<parenths>(</parenths> Parentheses <parenths>)</parenths>
<brackets>[</brackets> Brackets <brackets>]</brackets>
<line_comment>// Line comment</line_comment>
<block_comment>/* Block comment */</block_comment>
<label>:Label</label>
<predefined>predefined_symbol()</predefined>
<const>CONSTANT</const>
Global <global_var>variable</global_var>
/** RENDERED DOC */
<doc_comment>/** 
 * Doc comment
 * <doc_tag>@tag</doc_tag> <doc_markup><code></doc_markup>Markup<<doc_markup></code></doc_markup>
 * <doc_tag>@param</doc_tag> <doc_tag_value>parameter1</doc_tag_value> documentation
 * <doc_tag>@param</doc_tag> <doc_tag_value>parameter2</doc_tag_value> documentation
 * <doc_tag>@param</doc_tag> <doc_tag_value>parameter3</doc_tag_value> documentation
 * <doc_tag>@param</doc_tag> <doc_tag_value>parameter4</doc_tag_value> documentation
 */</doc_comment>
Function <func_decl>declaration</func_decl> (<param>parameter1</param> <param>parameter2</param> <param>parameter3</param> <param>parameter4</param>)
    Local <local_var>variable1</local_var> <local_var>variable2</local_var> <local_var>variable3</local_var> <local_var>variable4</local_var>
    Reassigned local <reassigned_local>variable</reassigned_local>
Function <func_call>call</func_call>(<parameter_hint p:>0, <parameter_hint param:>1, <parameter_hint parameterName:>2)
Current function <func_call>call</func_call>(<parameter_hint_highlighted param:>0, <parameter_hint_current currentParam:>1)
Interface <interface>Name</interface>
<metadata>@Metadata</metadata>
Class <class_name>Name</class_name>
    instance <inst_method>method</inst_method>
    instance <inst_field>field</inst_field>
    static <static_method>method</static_method>
    static <static_field>field</static_field>

<func_call>function</func_call>(<string>"</string><highlighted_reference>/highlighted/reference/{param}</highlighted_reference><string>"</string>)

<tag><keyword>@TAG</keyword> <attribute>attribute</attribute>=<string>Value</string></tag>
    Entity: <entity>&amp;</entity>
    <template_language>{% Template language %}</template_language>"#,
};

pub const HTML: SampleText = SampleText {
    file: Some("a.html"),
    tags: &[("custom_tag_name", "HTML_CUSTOM_TAG_NAME")],
    hints: &[],
    colors: &[],
    text: r#"<!DOCTYPE HTML PUBLIC "-//W3C//DTD HTML 3.2//EN">
<!--
*        Sample comment
-->
<HTML>
<head>
<title>Jolt</title>
</head>
<body>
<h1>Jolt</h1>
<p><br><b><IMG border=0 height=12 src="images/hg.gif" width=18 >
What is Jolt? &#x00B7; &Alpha; </b><br><br>
<<custom_tag_name>custom-tag</custom_tag_name>>hello</<custom_tag_name>custom_tag</custom_tag_name>>
</body>
</html>"#,
};

pub const JSON: SampleText = SampleText {
    file: Some("a.json"),
    tags: &[("propertyKey", "JSON.PROPERTY_KEY")],
    hints: &[],
    colors: &[],
    text: r#"{
  // Line comments are not included in standard but nonetheless allowed.
  /* As well as block comments. */
  <propertyKey>"the only keywords are"</propertyKey>: [true, false, null],
  <propertyKey>"strings with"</propertyKey>: {
    <propertyKey>"no escapes"</propertyKey>: "pseudopolinomiality",
    <propertyKey>"valid escapes"</propertyKey>: "C-style\r\n and unicode\u0021",
    <propertyKey>"illegal escapes"</propertyKey>: "\0377\x\"
  },
  <propertyKey>"some numbers"</propertyKey>: [
    42,
    -0.0e-0,
    6.626e-34
  ] 
}"#,
};

pub const MARKDOWN: SampleText = SampleText {
    file: Some("a.md"),
    tags: &[
        ("hh1", "MARKDOWN_HEADER_LEVEL_1"),
        ("hh2", "MARKDOWN_HEADER_LEVEL_2"),
        ("hh3", "MARKDOWN_HEADER_LEVEL_3"),
        ("hh4", "MARKDOWN_HEADER_LEVEL_4"),
        ("hh5", "MARKDOWN_HEADER_LEVEL_5"),
        ("hh6", "MARKDOWN_HEADER_LEVEL_6"),
        ("bold", "MARKDOWN_BOLD"),
        ("boldm", "MARKDOWN_BOLD_MARKER"),
        ("italic", "MARKDOWN_ITALIC"),
        ("italicm", "MARKDOWN_ITALIC_MARKER"),
        ("strike", "MARKDOWN_STRIKE_THROUGH"),
        ("highlight", "MARKDOWN_HIGHLIGHT"),
        ("alink", "MARKDOWN_AUTO_LINK"),
        ("link_def", "MARKDOWN_LINK_DEFINITION"),
        ("link_text", "MARKDOWN_LINK_TEXT"),
        ("link_label", "MARKDOWN_LINK_LABEL"),
        ("link_dest", "MARKDOWN_LINK_DESTINATION"),
        ("link_img", "MARKDOWN_IMAGE"),
        ("link_title", "MARKDOWN_LINK_TITLE"),
        ("citation", "MARKDOWN_CITATION"),
        ("code_span", "MARKDOWN_CODE_SPAN"),
        ("code_block", "MARKDOWN_CODE_BLOCK"),
        ("code_fence", "MARKDOWN_CODE_FENCE"),
        ("quote", "MARKDOWN_BLOCK_QUOTE"),
        ("ul", "MARKDOWN_UNORDERED_LIST"),
        ("ol", "MARKDOWN_ORDERED_LIST"),
        ("dl", "MARKDOWN_DEFINITION_LIST"),
        ("dd", "MARKDOWN_DEFINITION"),
        ("dt", "MARKDOWN_TERM"),
        ("dm", "MARKDOWN_DEFINITION_LIST_MARKER"),
        ("footnote_def", "MARKDOWN_FOOTNOTE_DEFINITION"),
        ("inline_footnote", "MARKDOWN_INLINE_FOOTNOTE"),
        ("alert_note", "MARKDOWN_ALERT_TITLE_NOTE"),
        ("alert_tip", "MARKDOWN_ALERT_TITLE_TIP"),
        ("alert_important", "MARKDOWN_ALERT_TITLE_IMPORTANT"),
        ("alert_warning", "MARKDOWN_ALERT_TITLE_WARNING"),
        ("alert_caution", "MARKDOWN_ALERT_TITLE_CAUTION"),
    ],
    hints: &[],
    colors: &[],
    text: r#"<hh1>Test Markdown document
======================</hh1>

<hh2>Text
----</hh2>

Here is a paragraph with bold text. <bold><boldm>**</boldm>This is some bold text.<boldm>**</boldm></bold> Here is a
paragraph with bold text. <bold><boldm>__</boldm>This is also some bold text.<boldm>__</boldm></bold>

Here is another one with italic text. <italic><italicm>*</italicm>This is some italic text.<italicm>*</italicm></italic> Here is
another one with italic text. <italic><italicm>_</italicm>This is some italic text.<italicm>_</italicm></italic>

Here is another one with struckout text. <strike>~~This is some struckout text.~~</strike>

Here is another one with highlighted text. <highlight>==This is some highlighted text.==</highlight>


<hh2>Links
-----</hh2>

Autolink: <alink><http://example.com></alink>

Link: <link_text>[Example]</link_text>(<link_dest>http://example.com</link_dest>)

Reference style <link_text>[link]</link_text><link_label>[1]</link_label>.

<link_def><link_label>[1]</link_label>: <link_dest>http://example.com</link_dest>  <link_title>"Example"</link_title></link_def>


<hh2>Images
------</hh2>

Image: <link_img>!<link_text>[My image]</link_text>(<link_dest>http://www.foo.bar/image.png</link_dest>)</link_img>

<hh2>Headers
-------</hh2>

<hh1># First level title</hh1>
<hh2>## Second level title</hh2>
<hh3>### Third level title</hh3>
<hh4>#### Fourth level title</hh4>
<hh5>##### Fifth level title</hh5>
<hh6>###### Sixth level title</hh6>

<hh3>### Title with [link](http://localhost)</hh3>
<hh3>### Title with ![image](http://localhost)</hh3>

<hh2>Code
----</hh2>

<code_fence>```
This
  is
    code
      fence
```</code_fence>

Inline <code_span>`code span in a`</code_span> paragraph.

This is a code block:

    <code_block>/**
     * Sorts the specified array into ascending numerical order.
     *
     * <p>Implementation note: The sorting algorithm is a Dual-Pivot Quicksort
     * by Vladimir Yaroslavskiy, Jon Bentley, and Joshua Bloch. This algorithm
     * offers O(n log(n)) performance on many data sets that cause other
     * quicksorts to degrade to quadratic performance, and is typically
     * faster than traditional (one-pivot) Quicksort implementations.
     *
     * @param a the array to be sorted
     */
    public static void sort(byte[] a) {
        DualPivotQuicksort.sort(a);
    }</code_block>

<hh2>Quotes
------</hh2>

<quote>> This is the first level of quoting.
>
> > This is nested blockquote.
>
> Back to the first level.
</quote>

<quote>> A list within a blockquote:
>
> *	asterisk 1
> *	asterisk 2
> *	asterisk 3
</quote>

<quote>> Formatting within a blockquote:
>
> ### header
> Link: [Example](http://example.com)
</quote>


<hh2>Html
-------</hh2>

This is inline <span>html</html>.
And this is an html block.

<table>
  <tr>
    <th>Column 1</th>
    <th>Column 2</th>
  </tr>
  <tr>
    <td>Row 1 Cell 1</td>
    <td>Row 1 Cell 2</td>
  </tr>
  <tr>
    <td>Row 2 Cell 1</td>
    <td>Row 2 Cell 2</td>
  </tr>
</table>

<!-- This is an HTML comment -->

<hh2>Horizontal rules
----------------</hh2>

---

___


***


<hh2>Lists
-----</hh2>

Unordered list:

<ul>*	asterisk 1
*	asterisk 2
*	asterisk 3
</ul>

Ordered list:

<ol>1.	First
2.	Second
3.	Third
</ol>

Mixed:

<ol>1. First
2. Second:
	<ul>* Fee
	* Fie
	* Foe</ul>
3. Third
</ol>


Definition list:

<dl><dt>Some term</dt>
<dm>:</dm> <dd>First definition</dd>
<dm>:</dm> <dd>Second definition</dd>
</dl>

Tables:

| Header 1 | Header 2 |
| -------- | -------- |
| Data 1   | Data 2   |


<hh2>Footnotes
---------</hh2>

Text with a footnote[^1] and a multiline footnote[^2].

<link_label>[^1]</link_label>: <footnote_def>This is the footnote definition.</footnote_def>

<link_label>[^2]</link_label>: <footnote_def>First paragraph of the multiline footnote.</footnote_def>

    <footnote_def>Continuation line one.</footnote_def>
    <footnote_def>Continuation line two.</footnote_def>

<hh2>Citations and inline footnotes
--------------------------------------------------</hh2>

<inline_footnote>^[This is an inline footnote.]</inline_footnote>

<citation>[@doe99]</citation>

<citation>[see @doe99, pp. 33-35; also @smith04, chap. 1]</citation>

<hh2>Alerts
---------</hh2>

> <alert_note>[!NOTE]</alert_note> 
> Note content

> <alert_tip>[!TIP]</alert_tip> 
> Tip content

> <alert_important>[!IMPORTANT]</alert_important> 
> Important content

> <alert_warning>[!WARNING]</alert_warning> 
> Warning content

> <alert_caution>[!CAUTION]</alert_caution> 
> Caution content"#,
};

pub const PYTHON: SampleText = SampleText {
    file: Some("a.py"),
    tags: &[
        ("docComment", "PY.DOC_COMMENT"),
        ("docCommentTag", "PY.DOC_COMMENT_TAG"),
        ("decorator", "PY.DECORATOR"),
        ("predefined", "PY.PREDEFINED_DEFINITION"),
        ("predefinedUsage", "PY.PREDEFINED_USAGE"),
        ("funcDef", "PY.FUNC_DEFINITION"),
        ("nestedFuncDef", "PY.NESTED_FUNC_DEFINITION"),
        ("classDef", "PY.CLASS_DEFINITION"),
        ("builtin", "PY.BUILTIN_NAME"),
        ("self", "PY.SELF_PARAMETER"),
        ("param", "PY.PARAMETER"),
        ("kwarg", "PY.KEYWORD_ARGUMENT"),
        ("call", "PY.FUNCTION_CALL"),
        ("mcall", "PY.METHOD_CALL"),
        ("annotation", "PY.ANNOTATION"),
        ("localVar", "PY.LOCAL_VARIABLE"),
        ("typeParam", "PY.TYPE_PARAMETER"),
        ("fspecSpecial", "PY.FSTRING_FORMAT_SPEC_SPECIAL_CHAR"),
        ("fspecNumber", "PY.FSTRING_FORMAT_SPEC_NUMBER"),
    ],
    hints: &[],
    colors: &[],
    text: r#"@<decorator>decorator</decorator>(<kwarg>param</kwarg>=1)def f(<param>x</param>):
    <docComment>"""
    Syntax Highlighting Demo
    <docCommentTag>@param</docCommentTag> x Parameter

    """</docComment>

    def <nestedFuncDef>nested_func</nestedFuncDef>(<param>y</param>):
        <call>print</call>(<param>y</param> + 1)

    <localVar>s</localVar> = ("Test", 2+3, {'a': 'b'}, f'{<param>x</param>!s:{"^10"}}', f"{1:<fspecSpecial>0</fspecSpecial><fspecNumber>1</fspecNumber><fspecSpecial>d</fspecSpecial>}")   # Comment
    <call>f</call>(<localVar>s</localVar>[0].<mcall>lower</mcall>())
    <call>nested_func</call>(42)

class <classDef>Foo</classDef>:
    tags: <annotation>List[<builtin>str</builtin>]</annotation>

    def <predefined>__init__</predefined>(<self>self</self>: <annotation>Foo</annotation>):
        <localVar>byte_string</localVar>: <annotation><builtin>bytes</builtin></annotation> = b'newline:\n also newline:\x0a'
        <localVar>text_string</localVar> = u"Cyrillic Я is \u042f. Oops: \u042g"
        <self>self</self>.<mcall>make_sense</mcall>(<kwarg>whatever</kwarg>=1)

    def <funcDef>make_sense</funcDef>[<typeParam>T</typeParam>](<self>self</self>, <param>whatever:</param> <annotation>T</annotation>):
        <self>self</self>.sense = <param>whatever</param>

x = <builtin>len</builtin>('abc')
type my_int = <builtin>int</builtin>
print(f.<predefinedUsage>__doc__</predefinedUsage>)"#,
};

pub const SHELL: SampleText = SampleText {
    file: Some("a.sh"),
    tags: &[
        ("var", "BASH.VAR_DEF"),
        ("composed_var", "BASH.VAR_USE_COMPOSED"),
        ("generic", "BASH.EXTERNAL_COMMAND"),
        ("function", "BASH.FUNCTION_DEF_NAME"),
        ("subshell", "BASH.SUBSHELL_COMMAND"),
    ],
    hints: &[],
    colors: &[],
    text: r#"#!/usr/bin/env sh

#Sample comment
<generic>let</generic> "a=16 << 2";
<var>b</var>="Sample text";

function <function>foo</function>() {
  if [ $string1 == $string2 ]; then
    for url in `<generic>cat</generic> example.txt`; do
      <generic>curl</generic> $url > result.html
    done
  fi
}

<generic>rm</generic> -f $<subshell>(</subshell><generic>find</generic> / -name core<subshell>)</subshell> &> /dev/null
<generic>mkdir</generic> -p "${<composed_var>AGENT_USER_HOME_</composed_var>${<composed_var>PLATFORM</composed_var>}}"

<var>multiline</var>='first line
           second line
           third line'
<generic>cat</generic> << EOF
 Sample text
EOF"#,
};

pub const TOML: SampleText = SampleText {
    file: Some("a.toml"),
    tags: &[],
    hints: &[],
    colors: &[],
    text: r#"# How the garden is watered
[garden]
name = "Kitchen garden\tnorth side"
planted = 2024-04-12T08:30:00Z
is-indoor = false
"wild flowers" = ['poppy', 'cornflower']

[garden.water]
liters = 12.5
days = [1, 3, 5]
at = 06:45:00

[[bed]]
soil = { kind = "clay", depth = 0x1E }
label = "bad \escape"
"#,
};

pub const XML: SampleText = SampleText {
    file: Some("a.xml"),
    tags: &[("custom_tag_name", "XML_CUSTOM_TAG_NAME"), ("np", "XML_NS_PREFIX"), ("bg", "XML_TAG"), ("matched", "MATCHED_TAG_NAME")],
    hints: &[],
    colors: &[],
    text: r#"<?xml version='1.0' encoding='ISO-8859-1'  ?>
<!DOCTYPE index>
<!-- Some xml example -->
<index version="1.0" xmlns:<bg><np>pf</np></bg>="http://test">
   <name>Main Index</name>
   <indexitem text="rename" target="refactoring.rename"/>
   <indexitem text="move" target="refactoring.move"/>
   <indexitem text="migrate" target="refactoring.migrate"/>
   <indexitem text="usage search" target="find.findUsages"/>
   <<matched>indexitem</matched>>Matched tag name</<matched>indexitem</matched>>
   <someTextWithEntityRefs>&amp; &#x00B7;</someTextWithEntityRefs>
   <withCData><![CDATA[
          <object class="MyClass" key="constant">
          </object>
        ]]>
   </withCData>
   <indexitem text="project" target="project.management"/>
   <<custom_tag_name>custom-tag</custom_tag_name>>hello</<custom_tag_name>custom-tag</custom_tag_name>>
   <<bg><np>pf</np></bg>:foo <bg><np>pf</np></bg>:bar="bar"/>
</index>"#,
};

pub const YAML: SampleText = SampleText {
    file: Some("a.yaml"),
    tags: &[],
    hints: &[],
    colors: &[],
    text: r#"---
# Read about fixtures at http://ar.rubyonrails.org/classes/Fixtures.html
static_sidebar:
  id: "foo"
  name: 'side_bar'
  staged_position: 1
  blog_id: 1
  config: |+
    --- !map:HashWithIndifferentAccess
      title: Static Sidebar
      body: The body of a static sidebar
  type: StaticSidebar
  description: >
    Sidebar configuration example
  extensions:
    - &params 
        auto_run: true
        reload: true
    - *params"#,
};
