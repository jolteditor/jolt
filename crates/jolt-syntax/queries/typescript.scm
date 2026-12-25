; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(predefined_type) @type.keyword
(function_signature name: (identifier) @function.definition)
(method_signature name: (property_identifier) @function.definition)
(interface_declaration name: (_) @type.interface)
(type_alias_declaration name: (_) @type.definition)
(enum_declaration name: (_) @type.definition)
(abstract_class_declaration name: (_) @type.definition)
