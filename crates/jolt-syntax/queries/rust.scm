; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(integer_literal) @number
(float_literal) @number
(boolean_literal) @boolean
((identifier) @constant (#match? @constant "^[A-Z][A-Z\\d_]+$"))
(function_item name: (identifier) @function.definition)
(function_signature_item name: (identifier) @function.definition)
(macro_definition name: (identifier) @function.definition)
(self) @keyword
(attribute_item ["#" "[" "]"] @attribute)
(inner_attribute_item ["#" "!" "[" "]"] @attribute)
(lifetime (identifier) @type)
(struct_item name: (_) @type.definition)
(enum_item name: (_) @type.definition)
(union_item name: (_) @type.definition)
(type_item name: (_) @type.definition)
(trait_item name: (_) @type.interface)
(block_comment) @comment.block
(block_comment (doc_comment)) @comment.documentation
