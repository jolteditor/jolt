; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(class_name) @css.selector
(id_name) @css.selector
(tag_name) @css.selector
(pseudo_class_selector (class_name) @css.selector)
(unit) @number
(color_value) @number
(color_value "#" @number)
