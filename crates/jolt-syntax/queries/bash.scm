; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(command_name) @function
(function_definition name: (word) @function.definition)
(variable_name) @variable
(command argument: (word) @plain)
(heredoc_start) @keyword
