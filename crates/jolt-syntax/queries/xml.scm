; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(CharData) @plain
(CData) @plain
(CDStart ["<![" "CDATA" "["] @plain)
(CDSect "]]>" @plain)

(STag (Name) @tag)
(ETag (Name) @tag)
(EmptyElemTag (Name) @tag)
; While a tag is being written.
(ERROR ["<" "</"] . (Name) @tag)
(Attribute (Name) @tag.attribute)
(Attribute (AttValue) @string)
(EntityRef) @entity
(CharRef) @entity
["<" ">" "</" "/>"] @tag.bracket

"xml" @tag
["version" "encoding" "standalone"] @tag.attribute
(VersionNum) @string
(EncName) @string
["yes" "no"] @string
["\"" "'" "="] @string
(PI (PITarget) @tag)

(doctypedecl "DOCTYPE" @keyword)
(doctypedecl (Name) @tag.attribute)
(PubidLiteral) @string
(SystemLiteral) @string
(SystemLiteral (URI) @string)
(elementdecl (Name) @plain)
(contentspec (_ (Name) @plain))
(AttlistDecl (Name) @plain)
(AttDef (Name) @tag.attribute)
(GEDecl (Name) @entity)
(PEDecl (Name) @entity)
["#REQUIRED" "#IMPLIED" "#FIXED"] @keyword
(StringType) @keyword
(TokenizedType) @keyword
"#PCDATA" @keyword
["EMPTY" "ANY"] @keyword
["<?" "?>"] @prologue
"<!" @punctuation.bracket
(doctypedecl ["<!" ">"] @tag)
(PseudoAtt (Name) @tag.attribute)
