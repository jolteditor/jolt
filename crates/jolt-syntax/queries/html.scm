; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(tag_name) @tag
(erroneous_end_tag_name) @tag
(attribute_name) @html.attribute
(quoted_attribute_value) @string
(doctype) @html.attribute
["<!" "doctype"] @tag.bracket
"=" @string
["<" ">" "</" "/>"] @tag.bracket
(entity) @html.entity
