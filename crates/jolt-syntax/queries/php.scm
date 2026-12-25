; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(primitive_type) @type.keyword
(function_definition name: (name) @function.definition)
(method_declaration name: (name) @function.definition)
((comment) @comment.documentation (#match? @comment.documentation "^/\\*\\*[^/*]"))
(class_declaration name: (_) @type.definition)
(enum_declaration name: (_) @type.definition)
(trait_declaration name: (_) @type.definition)
(interface_declaration name: (_) @type.interface)
(encapsed_string ["{" "}"] @string.escape)
