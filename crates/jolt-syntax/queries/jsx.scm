; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

; What is in a tag shows on its background, but not the code in it.
[(jsx_opening_element) (jsx_closing_element) (jsx_self_closing_element)] @tag.whole
(jsx_opening_element (jsx_attribute (jsx_expression) @tag.code))
(jsx_opening_element (jsx_expression) @tag.code)
(jsx_self_closing_element (jsx_attribute (jsx_expression) @tag.code))
(jsx_self_closing_element (jsx_expression) @tag.code)
(jsx_opening_element ["<" ">"] @tag.bracket)
(jsx_closing_element ["</" ">"] @tag.bracket)
(jsx_self_closing_element ["<" "/>"] @tag.bracket)
; Components too.
(jsx_opening_element name: (identifier) @tag)
(jsx_closing_element name: (identifier) @tag)
(jsx_self_closing_element name: (identifier) @tag)
(jsx_opening_element name: (member_expression [(identifier) (property_identifier) "."] @tag))
(jsx_closing_element name: (member_expression [(identifier) (property_identifier) "."] @tag))
(jsx_self_closing_element name: (member_expression [(identifier) (property_identifier) "."] @tag))
(jsx_attribute (property_identifier) @tag.attribute)
(jsx_attribute "=" @string)
