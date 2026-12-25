; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(method name: [(identifier) (constant)] @function.definition)
(singleton_method name: [(identifier) (constant)] @function.definition)
(class name: (constant) @type.definition)
(module name: (constant) @type.definition)
(interpolation ["#{" "}"] @string.escape)
