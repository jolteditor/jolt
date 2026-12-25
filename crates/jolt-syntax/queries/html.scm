; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

[(text) (doctype)] @plain
; What is in a tag shows on its background. Of a doctype and of what has errors `markup::on_tag` tells the parts.
[(start_tag) (end_tag) (self_closing_tag) (erroneous_end_tag) (doctype) (ERROR)] @tag.whole
(tag_name) @tag
; The names of custom elements.
((tag_name) @tag.custom (#match? @tag.custom "-"))
(erroneous_end_tag_name) @tag
(attribute_name) @tag.attribute
(quoted_attribute_value) @string
"=" @string
["<" ">" "</" "/>"] @tag.bracket
(entity) @entity
; A sign in the text, which the grammar takes for a tag's.
((start_tag) @plain (#match? @plain "^<[^A-Za-z]"))
((start_tag "<" @plain (tag_name) @plain) (#match? @plain "^[^A-Za-z]"))
