; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(paragraph (inline) @plain)
((atx_heading (atx_h1_marker)) @heading.1)
((atx_heading (atx_h2_marker)) @heading.2)
((atx_heading (atx_h3_marker)) @heading.3)
((atx_heading (atx_h4_marker)) @heading.4)
((atx_heading (atx_h5_marker)) @heading.5)
((atx_heading (atx_h6_marker)) @heading.6)
(setext_heading (paragraph (inline) @heading.1) (setext_h1_underline))
(setext_heading (paragraph (inline) @heading.2) (setext_h2_underline))
[(atx_h1_marker) (atx_h2_marker) (atx_h3_marker) (atx_h4_marker) (atx_h5_marker) (atx_h6_marker)] @heading.marker
[(setext_h1_underline) (setext_h2_underline)] @heading.marker
(fenced_code_block_delimiter) @code.fence.marker
(info_string (language) @code.fence.language)
(code_fence_content) @code.fence
(fenced_code_block (info_string) (code_fence_content) @code.fence.injected)
(indented_code_block) @code.block
(list (list_item [(list_marker_plus) (list_marker_minus) (list_marker_star)])) @list.unordered
(list (list_item [(list_marker_dot) (list_marker_parenthesis)])) @list.ordered
(list_item) @list.item
[(list_marker_plus) (list_marker_minus) (list_marker_star) (list_marker_dot) (list_marker_parenthesis)] @list.marker
(thematic_break) @rule.marker
(block_quote) @quote
(block_quote_marker) @quote.marker
((block_continuation) @quote.marker (#match? @quote.marker ">"))
(link_reference_definition) @link.definition
(link_label) @link.label
(link_destination) @link.destination
(link_title) @link.title
(pipe_table_header "|" @table.marker)
(pipe_table_row "|" @table.marker)
(pipe_table_delimiter_row) @table.marker
