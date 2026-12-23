; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

; Python's own names. A server that knows of others with these names corrects it.
((identifier) @python.builtin
  (#any-of? @python.builtin
    "abs" "aiter" "all" "anext" "any" "ascii" "bin" "bool" "breakpoint" "bytearray" "bytes" "callable"
    "chr" "classmethod" "compile" "complex" "delattr" "dict" "dir" "divmod" "enumerate" "eval" "exec"
    "filter" "float" "format" "frozenset" "getattr" "globals" "hasattr" "hash" "help" "hex" "id"
    "input" "int" "isinstance" "issubclass" "iter" "len" "list" "locals" "map" "max" "memoryview" "min"
    "next" "object" "oct" "open" "ord" "pow" "print" "property" "range" "repr" "reversed" "round" "set"
    "setattr" "slice" "sorted" "staticmethod" "str" "sum" "super" "tuple" "type" "vars" "zip"
    "NotImplemented" "Ellipsis"))
((identifier) @python.builtin
  (#match? @python.builtin "^([A-Z][A-Za-z]*(Error|Exception|Warning)|Exception|BaseException|KeyboardInterrupt|SystemExit|StopIteration|StopAsyncIteration|GeneratorExit)$"))
(attribute attribute: (identifier) @property)
(call function: (attribute attribute: (identifier) @function.method))
((identifier) @python.self
  (#any-of? @python.self "self" "cls"))
(keyword_argument name: (identifier) @python.keyword_argument)
(function_definition name: (identifier) @function.definition)
((identifier) @python.predefined
  (#match? @python.predefined "^__[a-z0-9_]+__$"))
(decorator "@" @attribute)
(decorator (identifier) @attribute)
(decorator (call function: (identifier) @attribute))
["and" "in" "is" "not" "or" "is not" "not in"] @keyword
; Code in a string is not a string, but its format is.
(interpolation) @plain
(format_specifier) @string
(interpolation ["{" "}"] @string.escape)
; Docstrings.
(module . (comment)* . (expression_statement (string) @comment.documentation))
(class_definition body: (block . (expression_statement (string) @comment.documentation)))
(function_definition body: (block . (expression_statement (string) @comment.documentation)))
