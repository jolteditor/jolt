; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(text) @plain
(tag_name) @tag
; The names of custom elements.
((tag_name) @tag.custom (#match? @tag.custom "-"))
(erroneous_end_tag_name) @tag
(attribute_name) @tag.attribute
(quoted_attribute_value) @string
(doctype) @tag.attribute
["<!" "doctype"] @tag.bracket
"=" @string
["<" ">" "</" "/>"] @tag.bracket
(entity) @entity
