; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(CharData) @plain
(CData) @plain
(CDStart ["<![" "CDATA" "["] @plain)
(CDSect "]]>" @plain)

(STag (Name) @xml.tag)
(ETag (Name) @xml.tag)
(EmptyElemTag (Name) @xml.tag)
; While a tag is being written.
(ERROR ["<" "</"] . (Name) @xml.tag)
(Attribute (Name) @xml.attribute)
(Attribute (AttValue) @string)
(EntityRef) @xml.entity
(CharRef) @xml.entity
["<" ">" "</" "/>"] @xml.tag.bracket

"xml" @xml.tag
["version" "encoding" "standalone"] @xml.attribute
(VersionNum) @string
(EncName) @string
["yes" "no"] @string
["\"" "'" "="] @string
(PI (PITarget) @xml.tag)

(doctypedecl "DOCTYPE" @keyword)
(doctypedecl (Name) @xml.attribute)
(PubidLiteral) @string
(SystemLiteral) @string
(SystemLiteral (URI) @string)
(elementdecl (Name) @plain)
(contentspec (_ (Name) @plain))
(AttlistDecl (Name) @plain)
(AttDef (Name) @xml.attribute)
(GEDecl (Name) @xml.entity)
(PEDecl (Name) @xml.entity)
["#REQUIRED" "#IMPLIED" "#FIXED"] @keyword
(StringType) @keyword
(TokenizedType) @keyword
"#PCDATA" @keyword
["EMPTY" "ANY"] @keyword
["<?" "?>"] @xml.prologue
"<!" @punctuation.bracket
(doctypedecl ["<!" ">"] @xml.tag)
(PseudoAtt (Name) @xml.attribute)
