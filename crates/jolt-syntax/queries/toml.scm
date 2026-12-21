; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(pair) @plain
(bare_key) @property
(quoted_key) @property
(table (bare_key) @keyword)
(table (dotted_key (bare_key) @keyword))
(table_array_element (bare_key) @keyword)
(table_array_element (dotted_key (bare_key) @keyword))
