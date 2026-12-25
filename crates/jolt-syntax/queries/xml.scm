; Added after the grammar's own rules, where later rules win. See ../src/keys.rs for the captures.

(CharData) @plain
(CData) @plain
(CDStart ["<![" "CDATA" "["] @plain)
(CDSect "]]>" @plain)

; What is in a tag shows on its background. Of instructions and of what has errors `markup::on_tag` tells the parts.
[(STag) (ETag) (EmptyElemTag) (XMLDecl) (PI) (StyleSheetPI) (XmlModelPI) (ERROR)] @tag.whole
(doctypedecl ["<!" "DOCTYPE" (Name)] @tag.whole)
(doctypedecl (ExternalID ["SYSTEM" "PUBLIC" (SystemLiteral) (PubidLiteral)] @tag.whole))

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
(_ . "<!" ">" @punctuation.bracket .)
(doctypedecl ">" @tag)
(doctypedecl (ExternalID ["SYSTEM" "PUBLIC"] @tag))
(StyleSheetPI "xml-stylesheet" @tag)
(XmlModelPI "xml-model" @tag)
(NotationDecl (Name) @entity)
(PseudoAtt (Name) @tag.attribute)
