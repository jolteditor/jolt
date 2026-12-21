; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(function_definition name: (identifier) @function.definition)
(decorator "@" @attribute)
(decorator (identifier) @attribute)
(decorator (call function: (identifier) @attribute))
(interpolation ["{" "}"] @string.escape)
; Docstrings.
(module . (comment)* . (expression_statement (string) @comment.documentation))
(class_definition body: (block . (expression_statement (string) @comment.documentation)))
(function_definition body: (block . (expression_statement (string) @comment.documentation)))
