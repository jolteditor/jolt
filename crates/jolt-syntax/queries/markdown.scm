; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(atx_heading) @markdown.heading
(setext_heading) @markdown.heading
[(atx_h1_marker) (atx_h2_marker) (atx_h3_marker) (atx_h4_marker) (atx_h5_marker) (atx_h6_marker)] @keyword
(fenced_code_block_delimiter) @keyword
(info_string (language) @constant)
(code_fence_content) @markdown.fence
(indented_code_block) @string
[(list_marker_plus) (list_marker_minus) (list_marker_star) (list_marker_dot) (list_marker_parenthesis)] @markdown.list
(thematic_break) @keyword
(block_quote_marker) @markdown.quote
(link_label) @keyword
(link_destination) @markdown.destination
