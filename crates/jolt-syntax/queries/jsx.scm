; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(jsx_opening_element ["<" ">"] @tag.bracket)
(jsx_closing_element ["</" ">"] @tag.bracket)
(jsx_self_closing_element ["<" "/>"] @tag.bracket)
(jsx_attribute (property_identifier) @html.attribute)
(jsx_attribute "=" @string)
