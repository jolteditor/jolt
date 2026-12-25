; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(string_scalar) @plain
(timestamp_scalar) @plain
(double_quote_scalar) @string.double
((block_scalar) @string.literal (#match? @string.literal "^\\|"))
((block_scalar) @string.folded (#match? @string.folded "^>"))
(block_mapping_pair key: (flow_node [(double_quote_scalar) (single_quote_scalar)] @key))
(block_mapping_pair key: (flow_node (plain_scalar (_) @key)))
(flow_mapping (_ key: (flow_node [(double_quote_scalar) (single_quote_scalar)] @key)))
(flow_mapping (_ key: (flow_node (plain_scalar (_) @key))))
