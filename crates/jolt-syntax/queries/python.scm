; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(parameters (identifier) @variable.parameter)
(lambda_parameters (identifier) @variable.parameter)
(typed_parameter (identifier) @variable.parameter)
(default_parameter name: (identifier) @variable.parameter)
(typed_default_parameter name: (identifier) @variable.parameter)
(typed_parameter [(list_splat_pattern (identifier) @variable.parameter) (dictionary_splat_pattern (identifier) @variable.parameter)])
(parameters [(list_splat_pattern (identifier) @variable.parameter) (dictionary_splat_pattern (identifier) @variable.parameter)])
(lambda_parameters [(list_splat_pattern (identifier) @variable.parameter) (dictionary_splat_pattern (identifier) @variable.parameter)])
(type [(identifier) (attribute) (generic_type) (union_type) (binary_operator) (member_type)] @type)
; Python's own names. A server that knows of others with these names corrects it.
((identifier) @builtin
  (#any-of? @builtin
    "abs" "aiter" "all" "anext" "any" "ascii" "bin" "bool" "breakpoint" "bytearray" "bytes" "callable"
    "chr" "classmethod" "compile" "complex" "delattr" "dict" "dir" "divmod" "enumerate" "eval" "exec"
    "filter" "float" "format" "frozenset" "getattr" "globals" "hasattr" "hash" "help" "hex" "id"
    "input" "int" "isinstance" "issubclass" "iter" "len" "list" "locals" "map" "max" "memoryview" "min"
    "next" "object" "oct" "open" "ord" "pow" "print" "property" "range" "repr" "reversed" "round" "set"
    "setattr" "slice" "sorted" "staticmethod" "str" "sum" "super" "tuple" "type" "vars" "zip"
    "NotImplemented" "Ellipsis"))
((identifier) @builtin
  (#match? @builtin "^([A-Z][A-Za-z]*(Error|Exception|Warning)|Exception|BaseException|KeyboardInterrupt|SystemExit|StopIteration|StopAsyncIteration|GeneratorExit)$"))
(attribute attribute: (identifier) @property)
(call function: (attribute attribute: (identifier) @function.method))
((identifier) @self
  (#any-of? @self "self" "cls"))
(keyword_argument name: (identifier) @keyword_argument)
(function_definition name: (identifier) @function.definition)
(function_definition body: (block (function_definition name: (identifier) @function.definition.nested)))
(function_definition body: (block (decorated_definition (function_definition name: (identifier) @function.definition.nested))))
(class_definition name: (identifier) @type.definition)
(class_definition type_parameters: (type_parameter (type) @type.parameter))
(function_definition type_parameters: (type_parameter (type) @type.parameter))
((identifier) @predefined
  (#match? @predefined "^__[a-z0-9_]+__$"))
((function_definition name: (identifier) @predefined.definition)
  (#match? @predefined.definition "^__[a-z0-9_]+__$"))
(decorator "@" @attribute)
(decorator (identifier) @attribute)
(decorator (call function: (identifier) @attribute))
["and" "in" "is" "not" "or" "is not" "not in"] @keyword
; Code in a string is not a string, but its format is.
(interpolation) @plain
(format_specifier) @string
(interpolation ["{" "}"] @interpolation.brace)
(format_expression) @plain
(format_expression ["{" "}"] @interpolation.brace)
(type_conversion) @interpolation.conversion
(format_specifier ":" @interpolation.colon)
((string (string_start) @_start) @string.bytes (#match? @_start "[bB]"))
(string_content "\\" @escape.invalid)
; Docstrings.
(module . (comment)* . (expression_statement (string) @comment.documentation))
(class_definition body: (block . (expression_statement (string) @comment.documentation)))
(function_definition body: (block . (expression_statement (string) @comment.documentation)))
