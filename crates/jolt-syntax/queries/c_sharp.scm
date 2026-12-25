; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(predefined_type) @type.keyword
(method_declaration name: (identifier) @function.definition)
(local_function_statement name: (identifier) @function.definition)
(constructor_declaration name: (identifier) @function.definition)
((comment) @comment.documentation (#match? @comment.documentation "^///[^/]"))
(class_declaration name: (_) @type.definition)
(struct_declaration name: (_) @type.definition)
(record_declaration name: (_) @type.definition)
(enum_declaration name: (_) @type.definition)
(interface_declaration name: (_) @type.interface)
(interpolation_brace) @string.escape
