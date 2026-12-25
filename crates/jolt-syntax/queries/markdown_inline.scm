; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(code_span) @code
(code_span_delimiter) @code.marker
(emphasis) @italic
(strong_emphasis) @bold
(emphasis (emphasis_delimiter) @italic.marker)
(strong_emphasis (emphasis_delimiter) @bold.marker)
(strikethrough) @strikethrough
(strikethrough (emphasis_delimiter) @strikethrough)
(inline_link) @link
[(image) (full_reference_link) (collapsed_reference_link)] @link.reference
(image (link_destination)) @link
(image "!" @image)
[(link_text) (image_description)] @link.text
; The grammar leaves the brackets out of the text.
(inline_link ["[" "]"] @link.text)
(image ["[" "]"] @link.text)
(full_reference_link ["[" "]"] @link.text)
(collapsed_reference_link ["[" "]"] @link.text)
(link_label) @link.label
(link_destination) @link.destination
(link_title) @link.title
[(uri_autolink) (email_autolink)] @link.auto
; `[text]` alone names its definition.
(shortcut_link) @link.label
(shortcut_link (link_text) @link.label)
; Titles of alerts.
((shortcut_link) @alert.note (#any-of? @alert.note "[!NOTE]" "[!note]"))
((shortcut_link) @alert.tip (#any-of? @alert.tip "[!TIP]" "[!tip]"))
((shortcut_link) @alert.important (#any-of? @alert.important "[!IMPORTANT]" "[!important]"))
((shortcut_link) @alert.warning (#any-of? @alert.warning "[!WARNING]" "[!warning]"))
((shortcut_link) @alert.caution (#any-of? @alert.caution "[!CAUTION]" "[!caution]"))
