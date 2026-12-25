; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(function_declaration name: (identifier) @function.definition)
(function_expression name: (identifier) @function.definition)
(generator_function_declaration name: (identifier) @function.definition)
(method_definition name: (property_identifier) @function.definition)
(template_substitution ["${" "}"] @string.escape)
(escape_sequence) @string.escape
(variable_declarator name: (identifier) @function.definition value: [(arrow_function) (function_expression)])
((identifier) @variable (#match? @variable "^(module|console|window|document)$"))
((call_expression function: (identifier) @function) (#eq? @function "require"))
((comment) @comment.documentation (#match? @comment.documentation "^/\\*\\*[^/*]"))
(class_declaration name: (_) @type.definition)
