; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(predefined_type) @type.keyword
(method_declaration name: (identifier) @function.definition)
(local_function_statement name: (identifier) @function.definition)
(constructor_declaration name: (identifier) @function.definition)
