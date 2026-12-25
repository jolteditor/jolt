; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(void_type) @type.keyword
(boolean_type) @type.keyword
(integral_type) @type.keyword
(floating_point_type) @type.keyword
(super) @keyword
"@" @attribute
(method_declaration name: (identifier) @function.definition)
(constructor_declaration name: (identifier) @function.definition)
(field_declaration declarator: (variable_declarator name: (identifier) @property))
(field_access field: (identifier) @property)
((identifier) @constant (#match? @constant "^_*[A-Z][A-Z\\d_]+$"))
(block_comment) @comment.block
((block_comment) @comment.documentation (#match? @comment.documentation "^/\\*\\*[^/]"))
(class_declaration name: (_) @type.definition)
(record_declaration name: (_) @type.definition)
(enum_declaration name: (_) @type.definition)
(interface_declaration name: (_) @type.interface)
(annotation_type_declaration name: (_) @type.interface)
