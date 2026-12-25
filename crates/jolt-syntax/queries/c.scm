; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(primitive_type) @type.keyword
(sized_type_specifier) @type.keyword
(function_declarator declarator: (identifier) @function.definition)
((comment) @comment.documentation (#match? @comment.documentation "^/\\*\\*[^/*]"))
(struct_specifier name: (type_identifier) @type.definition body: (_))
(union_specifier name: (type_identifier) @type.definition body: (_))
(enum_specifier name: (type_identifier) @type.definition body: (_))
