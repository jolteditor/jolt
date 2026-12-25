; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(call_expression function: (identifier) @function)
(call_expression function: (selector_expression field: (field_identifier) @function))
(function_declaration name: (identifier) @function.definition)
(method_declaration name: (field_identifier) @function.definition)
((type_identifier) @type.builtin
 (#match? @type.builtin "^(any|bool|byte|comparable|complex64|complex128|error|float32|float64|int|int8|int16|int32|int64|rune|string|uint|uint8|uint16|uint32|uint64|uintptr)$"))
(type_spec name: (_) @type.definition)
(type_spec name: (_) @type.interface type: (interface_type))
