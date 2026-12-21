; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(primitive_type) @type.keyword
(function_definition name: (name) @function.definition)
(method_declaration name: (name) @function.definition)
