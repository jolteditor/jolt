; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(pair) @plain
[(bare_key) (quoted_key)] @key
[(offset_date_time) (local_date_time) (local_date) (local_time)] @date
(escape_sequence) @escape
((ERROR) @escape.invalid (#eq? @escape.invalid "\\"))
