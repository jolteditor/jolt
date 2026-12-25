; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(program . (comment) @comment.shebang (#match? @comment.shebang "^#!"))

; Commands. The words after them are plain, options too.
(command_name) @command
(command_name (word) @command)
(command argument: (word) @plain)
(declaration_command ["export" "local" "declare" "typeset" "readonly"] @command)
(unset_command ["unset" "unsetenv"] @command)
(function_definition name: (word) @function.definition)

; Variables.
(variable_name) @variable
(simple_expansion ["$" (special_variable_name)] @variable)
(expansion [(variable_name) (special_variable_name)] @variable.composed)
(expansion (subscript (variable_name) @variable.composed))
(variable_assignment name: (variable_name) @variable.definition)
(variable_assignment name: (subscript (variable_name) @variable.definition))

; Texts.
(number) @number
((word) @number (#match? @number "^(0[xX][0-9a-fA-F]+|[0-9]+(#[0-9a-zA-Z@_]+)?)$"))
(string) @string
(string [(expansion) (command_substitution) (arithmetic_expansion)] @plain)
[(raw_string) (ansi_c_string)] @string.raw
(heredoc_body) @heredoc
(heredoc_start) @heredoc.start
(heredoc_end) @heredoc.end

; Signs.
["${" "}"] @punctuation.brace
["$((" "((" "))"] @punctuation.parenthesis
(command_substitution ["$(" ")"] @subshell)
(command_substitution "`" @backquote)
(subshell ["(" ")"] @subshell)
["[[" "]]" ";;" ";&" ";;&"] @keyword
["&&" "||" "!"] @operator.conditional
(binary_expression operator: ["==" "!=" "=" "=~" "<" ">" "<=" ">="] @operator.conditional)
(file_redirect ["<" ">" ">>" "&>" "&>>" "<&" ">&" ">|"] @operator.redirection)
["<<" "<<-" "<<<"] @operator.redirection
(process_substitution ["<(" ">(" ")"] @punctuation.parenthesis)
