; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(auto) @type.keyword
(null "nullptr" @keyword)
(function_declarator declarator: (field_identifier) @function.definition)
(function_declarator declarator: (qualified_identifier name: (identifier) @function.definition))
(class_specifier name: (type_identifier) @type.definition body: (_))
