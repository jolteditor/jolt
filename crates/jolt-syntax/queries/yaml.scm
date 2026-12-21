; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(string_scalar) @plain
(block_mapping_pair key: (flow_node [(double_quote_scalar) (single_quote_scalar)] @yaml.key))
(block_mapping_pair key: (flow_node (plain_scalar (string_scalar) @yaml.key)))
(flow_mapping (_ key: (flow_node [(double_quote_scalar) (single_quote_scalar)] @yaml.key)))
(flow_mapping (_ key: (flow_node (plain_scalar (string_scalar) @yaml.key))))
