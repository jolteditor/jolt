// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/templates/PostfixLiveTemplate.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/templates/editable/EditablePostfixTemplate.java
// - java/java-impl/src/com/intellij/codeInsight/template/postfix/templates/JavaPostfixTemplateProvider.java, and the templates beside it
// - java/java-impl/src/com/intellij/codeInsight/template/postfix/templates/editable/JavaPostfixTemplateExpressionCondition.java
// - python/python-code-insight/src/com/jetbrains/python/codeInsight/postfix/PyPostfixTemplateProvider.java, and the templates beside it

//! Postfix templates: a key after an expression that puts code around it, as `value.if` does. Those of Java and Python are
//! IntelliJ's; the others are Jolt's own.

use std::collections::BTreeSet;
use std::ops::Range;

use gpui::{App, Global};
use jolt_syntax::{Candidate, Creates};

use crate::Document;
use crate::live_templates::{ExpandKey, LiveTemplate, TemplateVariable, of_value};
use crate::statement_moving::PARSE_BUDGET;
use crate::surrounding::with_free_name;

/// `PostfixTemplatesSettings`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostfixSettings {
    pub enabled: bool,
    /// `templatesCompletionEnabled`.
    pub in_completion: bool,
    /// `isShowAsSeparateGroup`: under a header at the end of the suggestions.
    pub as_group: bool,
    pub expands_with: ExpandKey,
    /// The templates that are off, by their language's name and their key.
    pub disabled: BTreeSet<(String, String)>,
}

impl Default for PostfixSettings {
    fn default() -> Self {
        Self { enabled: true, in_completion: true, as_group: true, expands_with: ExpandKey::Tab, disabled: BTreeSet::new() }
    }
}

impl Global for PostfixSettings {}

impl PostfixSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    fn is_on(&self, language: &str, key: &str) -> bool {
        self.disabled.is_empty() || !self.disabled.contains(&(language.to_owned(), key.to_owned()))
    }
}

/// What a template changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    /// An expression that is a statement (`selectorTopmost`), with its semicolon.
    Statement,
    /// Any expression that ends there (`selectorAllExpressionsWithCurrentOffset`).
    Expression,
    /// Any, with its statement from the start if it is only a part of that.
    Extracted,
    /// A statement's or a whole value (`SwitchStatementPostfixTemplate.selectorTopmost`).
    Value,
    /// The statement, whatever it is.
    Whole,
}

/// The types that a template is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Takes {
    /// Whatever it is, if it is anything.
    Value,
    Any,
    Boolean,
    /// What can be null.
    Object,
    Iterable,
    /// Numbers, and what has numbered elements.
    Indexed,
    /// What a `switch` takes.
    Switched,
    /// These are few, so it has to be known that it is one of them.
    Array,
    ArrayOfObjects,
    Collection,
    Text,
    Throwable,
    Closeable,
    /// One of these types.
    Named(&'static str),
    /// The name of a type, or a call of that.
    Type,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fit {
    No,
    /// The file doesn't tell.
    Perhaps,
    Yes,
}

/// A template. Its text is a live template's, with these variables besides its own:
/// - `EXPR`: the expression, `TIGHT`: with parentheses if it is made of several, `BARE`: without those around it, `NOT`: its opposite
/// - `STATEMENT`: the statement
/// - `BOUND` and `LAST`: how many times to go, and where to start to go back
#[derive(Debug, PartialEq, Eq)]
pub struct Form {
    pub key: &'static str,
    pub example: &'static str,
    text: &'static str,
    scope: Scope,
    takes: Takes,
}

const fn form(key: &'static str, example: &'static str, text: &'static str, scope: Scope, takes: Takes) -> Form {
    Form { key, example, text, scope, takes }
}

use Scope::{Expression, Extracted, Statement, Value, Whole};

const JAVA: &[Form] = &[
    form("!", "!expr", "$NOT$$END$", Expression, Takes::Boolean),
    form("arg", "functionCall(expr)", "$CALL$($EXPR$$END$)", Expression, Takes::Value),
    form("assert", "assert expr", "assert $EXPR$;$END$", Statement, Takes::Boolean),
    form("cast", "((SomeType) expr)", "(($TYPE$) $TIGHT$)$END$", Expression, Takes::Value),
    form("castvar", "T name = (T)expr", "$TYPE$ $NAME$ = ($TYPE$) $TIGHT$;$END$", Statement, Takes::Value),
    form("else", "if (!expr)", "if ($NOT$) {\n    $END$\n}", Statement, Takes::Boolean),
    form("for", "for (T item : expr)", "for ($ITEM_TYPE$ $NAME$ : $EXPR$) {\n    $END$\n}", Statement, Takes::Iterable),
    form(
        "fori",
        "for (int i = 0; i < expr.length; i++)",
        "for ($INDEX_TYPE$ $INDEX$ = 0; $INDEX$ < $BOUND$; $INDEX$++) {\n    $END$\n}",
        Statement,
        Takes::Indexed,
    ),
    form("format", "String.format(expr)", "String.format($EXPR$, $END$)", Expression, Takes::Text),
    form(
        "forr",
        "for (int i = expr.length-1; i >= 0; i--)",
        "for ($INDEX_TYPE$ $INDEX$ = $LAST$; $INDEX$ $SIGN$ 0; $INDEX$--) {\n    $END$\n}",
        Statement,
        Takes::Indexed,
    ),
    form("if", "if (expr)", "if ($BARE$) {\n    $END$\n}", Statement, Takes::Boolean),
    form(
        "inst",
        "expr instanceof Type ? ((Type) expr). : null",
        "$TIGHT$ instanceof $TYPE$ ? (($TYPE$) $TIGHT$)$END$ : null;",
        Statement,
        Takes::Object,
    ),
    form(
        "instanceof",
        "expr instanceof Type ? ((Type) expr). : null",
        "$TIGHT$ instanceof $TYPE$ ? (($TYPE$) $TIGHT$)$END$ : null;",
        Statement,
        Takes::Object,
    ),
    form("iop", "IO.println(expr)", "IO.println($EXPR$);$END$", Statement, Takes::Value),
    form("iter", "for (T item : expr)", "for ($ITEM_TYPE$ $NAME$ : $EXPR$) {\n    $END$\n}", Statement, Takes::Iterable),
    form("lambda", "() -> expr", "() -> $EXPR$", Statement, Takes::Any),
    form("new", "new T()", "new $EXPR$$CALLED$", Expression, Takes::Type),
    form("nn", "if (expr != null)", "if ($EXPR$ != null) {\n    $END$\n}", Statement, Takes::Object),
    form("not", "!expr", "$NOT$$END$", Expression, Takes::Boolean),
    form("notnull", "if (expr != null)", "if ($EXPR$ != null) {\n    $END$\n}", Statement, Takes::Object),
    form("null", "if (expr == null)", "if ($EXPR$ == null) {\n    $END$\n}", Statement, Takes::Object),
    form("opt", "Optional.ofNullable(expr)", "java.util.$OPTIONAL$($EXPR$)", Expression, Takes::Value),
    form("par", "(expr)", "($EXPR$)$END$", Expression, Takes::Value),
    form("reqnonnull", "Objects.requireNonNull(expr)", "java.util.Objects.requireNonNull($EXPR$)", Expression, Takes::Object),
    form("return", "return expr", "return $EXPR$;$END$", Statement, Takes::Value),
    form("serr", "System.err.println(expr)", "System.err.println($EXPR$);$END$", Statement, Takes::Value),
    form("souf", "System.out.printf(\"\", expr)", "System.out.printf(\"$END$\", $EXPR$);", Statement, Takes::Value),
    form("sout", "System.out.println(expr)", "System.out.println($EXPR$);$END$", Statement, Takes::Value),
    form("soutv", "System.out.println(expr)", "System.out.println(\"$EXPR_COPY$ = \" + $EXPR$);$END$", Statement, Takes::Value),
    form("stream", "Arrays.stream(expr)", "java.util.Arrays.stream($EXPR$)", Expression, Takes::Array),
    form("switch", "switch(expr)", "switch ($BARE$) {\n    $END$\n}", Value, Takes::Switched),
    form("synchronized", "synchronized (expr)", "synchronized ($EXPR$) {\n    $END$\n}", Statement, Takes::Object),
    form("throw", "throw expr", "throw $EXPR$;$END$", Statement, Takes::Throwable),
    form("toList", "Arrays.asList(exp)", "java.util.Arrays.asList($EXPR$)$END$", Expression, Takes::ArrayOfObjects),
    form("toList", "List.of(exp)", "java.util.List.of($EXPR$)$END$", Expression, Takes::ArrayOfObjects),
    form("toList", "new ArrayList<>(exp)", "new java.util.ArrayList<>($EXPR$)$END$", Expression, Takes::Collection),
    form(
        "toLocalDate",
        "LocalDate.ofInstant(exp.toInstant(), zoneId)",
        "java.time.LocalDate.ofInstant($EXPR$.toInstant(), $END$)",
        Expression,
        Takes::Named("Date java.util.Date"),
    ),
    form("toSet", "new HashSet<>(exp)", "new java.util.HashSet<>($EXPR$)$END$", Expression, Takes::Collection),
    form(
        "toSqlDate",
        "java.sql.Date.valueOf(exp)",
        "java.sql.Date.valueOf($EXPR$)$END$",
        Expression,
        Takes::Named("LocalDate java.time.LocalDate"),
    ),
    form(
        "try",
        "try { exp } catch(Exception e)",
        "try {\n    $STATEMENT$$END$\n} catch (Exception e) {\n    throw new RuntimeException(e);\n}",
        Whole,
        Takes::Any,
    ),
    form(
        "twr",
        "try(Type f = new Type()) catch (Exception e)",
        "try ($OWN_TYPE$ $NAME$ = $EXPR$) {\n    $END$\n} catch (Exception e) {\n}",
        Statement,
        Takes::Closeable,
    ),
    form("var", "T name = expr", "$OWN_TYPE$ $NAME$ = $BARE$;$REST$$END$", Extracted, Takes::Value),
    form("while", "while (expr) {}", "while ($EXPR$) {\n    $END$\n}", Statement, Takes::Boolean),
];

const PYTHON: &[Form] = &[
    form("await", "await expr", "await $EXPR$$END$", Expression, Takes::Any),
    form("cast", "cast(, expr)", "cast($END$, $EXPR$)", Expression, Takes::Any),
    form("compd", "{k: v for k in expr}", "{$KEY$: $VALUE$ for $VAR$ in $EXPR$}$END$", Expression, Takes::Iterable),
    form("compg", "(e for e in expr)", "($EACH$ for $VAR$ in $EXPR$)$END$", Expression, Takes::Iterable),
    form("compl", "[e for e in expr]", "[$EACH$ for $VAR$ in $EXPR$]$END$", Expression, Takes::Iterable),
    form("comps", "{e for e in expr}", "{$EACH$ for $VAR$ in $EXPR$}$END$", Expression, Takes::Iterable),
    form("dict", "dict(expr)", "dict($EXPR$)$END$", Expression, Takes::Any),
    form("enum", "for i, e in enumerate(expr)", "for $I$, $VAR$ in enumerate($EXPR$):\n    $END$", Statement, Takes::Iterable),
    form("for", "for e in expr", "for $VAR$ in $EXPR$:\n    $END$", Statement, Takes::Iterable),
    form("fore", "for i, e in enumerate(expr)", "for $I$, $VAR$ in enumerate($EXPR$):\n    $END$", Statement, Takes::Iterable),
    form("if", "if expr", "if $BARE$:\n    $END$", Statement, Takes::Any),
    form("ifn", "if expr is None", "if $EXPR$ is None:\n    $END$", Statement, Takes::Any),
    form("ifnn", "if expr is not None", "if $EXPR$ is not None:\n    $END$", Statement, Takes::Any),
    form("isinstance", "isinstance(expr, )", "isinstance($EXPR$, $END$)", Expression, Takes::Any),
    form("iter", "for e in expr", "for $VAR$ in $EXPR$:\n    $END$", Statement, Takes::Iterable),
    form("itere", "for i, e in enumerate(expr)", "for $I$, $VAR$ in enumerate($EXPR$):\n    $END$", Statement, Takes::Iterable),
    form("len", "len(expr)", "len($EXPR$)$END$", Expression, Takes::Iterable),
    form("list", "list(expr)", "list($EXPR$)$END$", Expression, Takes::Any),
    form("main", "if __name__ == '__main__': expr", "if __name__ == '__main__':\n    $STATEMENT$$END$", Whole, Takes::Any),
    form("not", "not expr", "$NOT$$END$", Expression, Takes::Any),
    form("par", "(expr)", "($EXPR$)$END$", Expression, Takes::Any),
    form("print", "print(expr)", "print($EXPR$)$END$", Statement, Takes::Any),
    form("raise", "raise expr", "raise $EXPR$$END$", Statement, Takes::Any),
    form("return", "return expr", "return $EXPR$$END$", Statement, Takes::Any),
    form("set", "set(expr)", "set($EXPR$)$END$", Expression, Takes::Any),
    form("str", "str(expr)", "str($EXPR$)$END$", Expression, Takes::Any),
    form("tuple", "tuple(expr)", "tuple($EXPR$)$END$", Expression, Takes::Any),
    form("while", "while expr", "while $BARE$:\n    $END$", Statement, Takes::Any),
    form("with", "with expr as name:", "with $EXPR$ as $EMPTY$:\n    $END$", Statement, Takes::Any),
    form("yield", "yield expr", "yield $EXPR$$END$", Statement, Takes::Any),
];

const SCRIPT: &[Form] = &[
    form("arg", "call(expr)", "$CALL$($EXPR$$END$)", Expression, Takes::Value),
    form("await", "await expr", "await $TIGHT$$END$", Expression, Takes::Value),
    form("const", "const name = expr", "const $NAME$ = $EXPR$;$REST$$END$", Extracted, Takes::Value),
    form("else", "if (!expr)", "if ($NOT$) {\n    $END$\n}", Statement, Takes::Value),
    form("for", "for (const item of expr)", "for (const $NAME$ of $EXPR$) {\n    $END$\n}", Statement, Takes::Iterable),
    form(
        "fori",
        "for (let i = 0; i < expr.length; i++)",
        "for (let $INDEX$ = 0; $INDEX$ < $BOUND$; $INDEX$++) {\n    $END$\n}",
        Statement,
        Takes::Indexed,
    ),
    form(
        "forr",
        "for (let i = expr.length - 1; i >= 0; i--)",
        "for (let $INDEX$ = $LAST$; $INDEX$ $SIGN$ 0; $INDEX$--) {\n    $END$\n}",
        Statement,
        Takes::Indexed,
    ),
    form("if", "if (expr)", "if ($BARE$) {\n    $END$\n}", Statement, Takes::Value),
    form("instanceof", "expr instanceof Type", "$TIGHT$ instanceof $EMPTY$$END$", Expression, Takes::Object),
    form("let", "let name = expr", "let $NAME$ = $EXPR$;$REST$$END$", Extracted, Takes::Value),
    form("log", "console.log(expr)", "console.log($EXPR$);$END$", Statement, Takes::Value),
    form("new", "new T()", "new $EXPR$$CALLED$", Expression, Takes::Type),
    form("not", "!expr", "$NOT$$END$", Expression, Takes::Value),
    form("notnull", "if (expr != null)", "if ($EXPR$ != null) {\n    $END$\n}", Statement, Takes::Value),
    form("null", "if (expr == null)", "if ($EXPR$ == null) {\n    $END$\n}", Statement, Takes::Value),
    form("par", "(expr)", "($EXPR$)$END$", Expression, Takes::Value),
    form("return", "return expr", "return $EXPR$;$END$", Statement, Takes::Value),
    form("switch", "switch (expr)", "switch ($BARE$) {\n    $END$\n}", Statement, Takes::Value),
    form("throw", "throw expr", "throw $EXPR$;$END$", Statement, Takes::Value),
    form("try", "try { expr } catch (e)", "try {\n    $STATEMENT$\n} catch (e) {\n    $END$\n}", Whole, Takes::Any),
    form("typeof", "typeof expr", "typeof $TIGHT$$END$", Expression, Takes::Value),
    form("while", "while (expr)", "while ($BARE$) {\n    $END$\n}", Statement, Takes::Value),
];

const C_SHARP: &[Form] = &[
    form("arg", "Method(expr)", "$CALL$($EXPR$$END$)", Expression, Takes::Value),
    form("await", "await expr", "await $TIGHT$$END$", Expression, Takes::Value),
    form("cast", "((SomeType) expr)", "(($TYPE$) $TIGHT$)$END$", Expression, Takes::Value),
    form("cw", "Console.WriteLine(expr)", "Console.WriteLine($EXPR$);$END$", Statement, Takes::Value),
    form("else", "if (!expr)", "if ($NOT$) {\n    $END$\n}", Statement, Takes::Boolean),
    form(
        "for",
        "for (var i = 0; i < expr.Length; i++)",
        "for (var $INDEX$ = 0; $INDEX$ < $BOUND$; $INDEX$++) {\n    $END$\n}",
        Statement,
        Takes::Indexed,
    ),
    form("foreach", "foreach (var item in expr)", "foreach (var $NAME$ in $EXPR$) {\n    $END$\n}", Statement, Takes::Iterable),
    form(
        "forr",
        "for (var i = expr.Length - 1; i >= 0; i--)",
        "for (var $INDEX$ = $LAST$; $INDEX$ $SIGN$ 0; $INDEX$--) {\n    $END$\n}",
        Statement,
        Takes::Indexed,
    ),
    form("if", "if (expr)", "if ($BARE$) {\n    $END$\n}", Statement, Takes::Boolean),
    form("lock", "lock (expr)", "lock ($EXPR$) {\n    $END$\n}", Statement, Takes::Object),
    form("new", "new T()", "new $EXPR$$CALLED$", Expression, Takes::Type),
    form("not", "!expr", "$NOT$$END$", Expression, Takes::Boolean),
    form("notnull", "if (expr != null)", "if ($EXPR$ != null) {\n    $END$\n}", Statement, Takes::Object),
    form("null", "if (expr == null)", "if ($EXPR$ == null) {\n    $END$\n}", Statement, Takes::Object),
    form("par", "(expr)", "($EXPR$)$END$", Expression, Takes::Value),
    form("return", "return expr;", "return $EXPR$;$END$", Statement, Takes::Value),
    form("switch", "switch (expr)", "switch ($BARE$) {\n    $END$\n}", Statement, Takes::Value),
    form("throw", "throw expr;", "throw $EXPR$;$END$", Statement, Takes::Throwable),
    form("try", "try { expr } catch (Exception e)", "try {\n    $STATEMENT$\n} catch (Exception e) {\n    $END$\n}", Whole, Takes::Any),
    form("using", "using (var name = expr)", "using (var $NAME$ = $EXPR$) {\n    $END$\n}", Statement, Takes::Object),
    form("var", "var name = expr", "var $NAME$ = $EXPR$;$REST$$END$", Extracted, Takes::Value),
    form("while", "while (expr)", "while ($BARE$) {\n    $END$\n}", Statement, Takes::Boolean),
];

const C: &[Form] = &[
    form("arg", "call(expr)", "$CALL$($EXPR$$END$)", Expression, Takes::Value),
    form("cast", "((type) expr)", "(($TYPE$) $TIGHT$)$END$", Expression, Takes::Value),
    form("deref", "*expr", "*$TIGHT$$END$", Expression, Takes::Value),
    form("else", "if (!expr)", "if ($NOT$) {\n    $END$\n}", Statement, Takes::Value),
    form(
        "fori",
        "for (int i = 0; i < expr; i++)",
        "for (int $INDEX$ = 0; $INDEX$ < $EXPR$; $INDEX$++) {\n    $END$\n}",
        Statement,
        Takes::Value,
    ),
    form("if", "if (expr)", "if ($BARE$) {\n    $END$\n}", Statement, Takes::Value),
    form("not", "!expr", "$NOT$$END$", Expression, Takes::Value),
    form("notnull", "if (expr != NULL)", "if ($EXPR$ != NULL) {\n    $END$\n}", Statement, Takes::Value),
    form("null", "if (expr == NULL)", "if ($EXPR$ == NULL) {\n    $END$\n}", Statement, Takes::Value),
    form("par", "(expr)", "($EXPR$)$END$", Expression, Takes::Value),
    form("printf", "printf(\"\", expr)", "printf(\"$END$\", $EXPR$);", Statement, Takes::Value),
    form("ref", "&expr", "&$TIGHT$$END$", Expression, Takes::Value),
    form("return", "return expr;", "return $EXPR$;$END$", Statement, Takes::Value),
    form("sizeof", "sizeof(expr)", "sizeof($EXPR$)$END$", Expression, Takes::Value),
    form("switch", "switch (expr)", "switch ($BARE$) {\n    $END$\n}", Statement, Takes::Value),
    form("while", "while (expr)", "while ($BARE$) {\n    $END$\n}", Statement, Takes::Value),
];

const CPP: &[Form] = &[
    form("arg", "call(expr)", "$CALL$($EXPR$$END$)", Expression, Takes::Value),
    form("auto", "auto name = expr", "auto $NAME$ = $EXPR$;$REST$$END$", Extracted, Takes::Value),
    form("cast", "static_cast<type>(expr)", "static_cast<$TYPE$>($EXPR$)$END$", Expression, Takes::Value),
    form("cout", "std::cout << expr", "std::cout << $TIGHT$ << std::endl;$END$", Statement, Takes::Value),
    form("deref", "*expr", "*$TIGHT$$END$", Expression, Takes::Value),
    form("else", "if (!expr)", "if ($NOT$) {\n    $END$\n}", Statement, Takes::Value),
    form("for", "for (const auto& item : expr)", "for (const auto& $NAME$ : $EXPR$) {\n    $END$\n}", Statement, Takes::Value),
    form(
        "fori",
        "for (int i = 0; i < expr; i++)",
        "for (int $INDEX$ = 0; $INDEX$ < $EXPR$; $INDEX$++) {\n    $END$\n}",
        Statement,
        Takes::Value,
    ),
    form("if", "if (expr)", "if ($BARE$) {\n    $END$\n}", Statement, Takes::Value),
    form("move", "std::move(expr)", "std::move($EXPR$)$END$", Expression, Takes::Value),
    form("not", "!expr", "$NOT$$END$", Expression, Takes::Value),
    form("notnull", "if (expr != nullptr)", "if ($EXPR$ != nullptr) {\n    $END$\n}", Statement, Takes::Value),
    form("null", "if (expr == nullptr)", "if ($EXPR$ == nullptr) {\n    $END$\n}", Statement, Takes::Value),
    form("par", "(expr)", "($EXPR$)$END$", Expression, Takes::Value),
    form("ref", "&expr", "&$TIGHT$$END$", Expression, Takes::Value),
    form("return", "return expr;", "return $EXPR$;$END$", Statement, Takes::Value),
    form("switch", "switch (expr)", "switch ($BARE$) {\n    $END$\n}", Statement, Takes::Value),
    form("throw", "throw expr;", "throw $EXPR$;$END$", Statement, Takes::Value),
    form("while", "while (expr)", "while ($BARE$) {\n    $END$\n}", Statement, Takes::Value),
];

const GO: &[Form] = &[
    form("arg", "call(expr)", "$CALL$($EXPR$$END$)", Expression, Takes::Value),
    form("else", "if !expr", "if $NOT$ {\n    $END$\n}", Statement, Takes::Boolean),
    form("err", "if expr != nil { return expr }", "if $EXPR$ != nil {\n    return $EXPR$$END$\n}", Statement, Takes::Object),
    form("for", "for _, item := range expr", "for $BLANK$, $NAME$ := range $EXPR$ {\n    $END$\n}", Statement, Takes::Iterable),
    form(
        "fori",
        "for i := 0; i < len(expr); i++",
        "for $INDEX$ := 0; $INDEX$ < $BOUND$; $INDEX$++ {\n    $END$\n}",
        Statement,
        Takes::Indexed,
    ),
    form(
        "forr",
        "for i := len(expr) - 1; i >= 0; i--",
        "for $INDEX$ := $LAST$; $INDEX$ $SIGN$ 0; $INDEX$-- {\n    $END$\n}",
        Statement,
        Takes::Indexed,
    ),
    form("if", "if expr", "if $BARE$ {\n    $END$\n}", Statement, Takes::Boolean),
    form("len", "len(expr)", "len($EXPR$)$END$", Expression, Takes::Iterable),
    form("nil", "if expr == nil", "if $EXPR$ == nil {\n    $END$\n}", Statement, Takes::Object),
    form("nn", "if expr != nil", "if $EXPR$ != nil {\n    $END$\n}", Statement, Takes::Object),
    form("not", "!expr", "$NOT$$END$", Expression, Takes::Boolean),
    form("panic", "panic(expr)", "panic($EXPR$)$END$", Statement, Takes::Value),
    form("par", "(expr)", "($EXPR$)$END$", Expression, Takes::Value),
    form("print", "fmt.Println(expr)", "fmt.Println($EXPR$)$END$", Statement, Takes::Value),
    form("return", "return expr", "return $EXPR$$END$", Statement, Takes::Value),
    form("switch", "switch expr", "switch $BARE$ {\n$END$\n}", Statement, Takes::Value),
    form("var", "name := expr", "$NAME$ := $EXPR$$REST$$END$", Extracted, Takes::Value),
];

const RUST: &[Form] = &[
    form("arg", "call(expr)", "$CALL$($EXPR$$END$)", Expression, Takes::Value),
    form("box", "Box::new(expr)", "Box::new($EXPR$)$END$", Expression, Takes::Value),
    form("dbg", "dbg!(expr)", "dbg!($EXPR$)$END$", Expression, Takes::Value),
    form("deref", "*expr", "*$TIGHT$$END$", Expression, Takes::Value),
    form("else", "if !expr", "if $NOT$ {\n    $END$\n}", Statement, Takes::Boolean),
    form("err", "Err(expr)", "Err($EXPR$)$END$", Expression, Takes::Value),
    form("for", "for item in expr", "for $NAME$ in $EXPR$ {\n    $END$\n}", Statement, Takes::Iterable),
    form("if", "if expr", "if $BARE$ {\n    $END$\n}", Statement, Takes::Boolean),
    form("iflet", "if let Some(x) = expr", "if let $PATTERN$ = $EXPR$ {\n    $END$\n}", Statement, Takes::Object),
    form("let", "let name = expr", "let $NAME$ = $EXPR$;$REST$$END$", Extracted, Takes::Value),
    form("letm", "let mut name = expr", "let mut $NAME$ = $EXPR$;$REST$$END$", Extracted, Takes::Value),
    form("match", "match expr", "match $BARE$ {\n    $END$\n}", Value, Takes::Value),
    form("not", "!expr", "$NOT$$END$", Expression, Takes::Boolean),
    form("ok", "Ok(expr)", "Ok($EXPR$)$END$", Expression, Takes::Value),
    form("par", "(expr)", "($EXPR$)$END$", Expression, Takes::Value),
    form("println", "println!(\"{:?}\", expr)", "println!(\"$END${:?}\", $EXPR$);", Statement, Takes::Value),
    form("ref", "&expr", "&$TIGHT$$END$", Expression, Takes::Value),
    form("refm", "&mut expr", "&mut $TIGHT$$END$", Expression, Takes::Value),
    form("return", "return expr", "return $EXPR$;$END$", Statement, Takes::Value),
    form("some", "Some(expr)", "Some($EXPR$)$END$", Expression, Takes::Value),
    form("while", "while expr", "while $BARE$ {\n    $END$\n}", Statement, Takes::Boolean),
];

fn forms(language: &str) -> &'static [Form] {
    match language {
        "java" => JAVA,
        "python" => PYTHON,
        "javascript" | "typescript" | "tsx" => SCRIPT,
        "c_sharp" => C_SHARP,
        "c" => C,
        "cpp" => CPP,
        "go" => GO,
        "rust" => RUST,
        _ => &[],
    }
}

/// Whether what is after a dot can be a postfix template in the language of a document.
pub(crate) fn is_supported(doc: &Document) -> bool {
    doc.syntax().is_some_and(|syntax| !forms(syntax.language().name).is_empty())
}

/// The variables of the templates' own: their expressions, their defaults, and whether they always stop.
const VARIABLES: [(&str, &str, &str, bool); 17] = [
    ("TYPE", "", "", true),
    ("ITEM_TYPE", "iterableComponentType(EXPR)", "", false),
    ("NAME", "suggestVariableName()", "\"value\"", true),
    ("INDEX", "suggestIndexName()", "\"i\"", true),
    ("I", "\"i\"", "\"i\"", true),
    ("VAR", "collectionElementName(EXPR)", "\"e\"", true),
    ("EACH", "VAR", "VAR", true),
    ("KEY", "VAR", "VAR", true),
    ("VALUE", "VAR", "VAR", true),
    ("CALL", "", "", true),
    ("EMPTY", "", "", true),
    ("BLANK", "\"_\"", "\"_\"", true),
    ("PATTERN", "\"Some(value)\"", "\"Some(value)\"", true),
    ("EXPR_COPY", "escapeString(EXPR)", "", false),
    ("OWN_TYPE", "", "", false),
    ("INDEX_TYPE", "", "", false),
    ("SIGN", "", "", false),
];

/// `JavaPostfixTemplatesUtils.isNumber`, with the numbers of the other languages.
fn is_number(sort: &str) -> bool {
    let whole = "int byte short long Integer Byte Short Long uint ulong sbyte ushort size_t number";
    whole.split(' ').any(|other| other == sort)
        || sort
            .strip_prefix(['i', 'u'])
            .or(sort.strip_prefix("int"))
            .or(sort.strip_prefix("uint"))
            .is_some_and(|bits| matches!(bits, "8" | "16" | "32" | "64" | "128" | "size"))
}

fn is_primitive(sort: &str) -> bool {
    is_number(sort) && !sort.starts_with(|c: char| c.is_ascii_uppercase())
        || matches!(sort, "boolean" | "bool" | "char" | "float" | "double" | "f32" | "f64" | "float32" | "float64")
}

fn is_boolean(sort: &str) -> bool {
    matches!(sort, "boolean" | "bool" | "Boolean")
}

fn is_void(sort: &str) -> bool {
    matches!(sort, "void" | "()" | "None")
}

fn is_text(sort: &str) -> bool {
    matches!(sort, "String" | "string" | "str" | "&str" | "java.lang.String")
}

/// A type's name without its parameters, and without what is before it.
fn bare(sort: &str) -> &str {
    let sort = sort.trim_start_matches(['&', '*']).trim_start_matches("mut ").trim();
    let sort = sort[..sort.find('<').unwrap_or(sort.len())].trim();
    sort.rsplit(['.', ':']).next().unwrap_or(sort)
}

fn is_array(sort: &str) -> bool {
    let sort = sort.trim_start_matches(['&', '*']);
    sort.ends_with(']') && !sort.starts_with("dict") || matches!(sort, "Array" | "list")
}

fn ends_with(sort: &str, endings: &str) -> bool {
    endings.split(' ').any(|ending| bare(sort).ends_with(ending))
}

const LISTS: &str = "List Vector Stack Vec Array Slice VecDeque list";
const COLLECTIONS: &str =
    "Collection List Set Queue Deque Vector Stack Vec Array Slice Map list set dict tuple Dictionary Sequence HashMap";
const ITERABLES: &str = "Iterable Iterator Enumerable IEnumerable Path Generator Range range";

impl Takes {
    fn fit(self, sort: Option<&str>, creates: Option<Creates>, language: &str) -> Fit {
        let is = |fits: bool| if fits { Fit::Yes } else { Fit::No };
        if self == Self::Type {
            return is(creates.is_some());
        }
        // The name of a type is no value.
        let is_type = creates == Some(Creates::Named) && sort.is_none();
        let Some(sort) = sort else {
            let is_loose = matches!(self, Self::Any) || language == "python";
            return if is_type && !is_loose { Fit::No } else { Fit::Perhaps };
        };
        let is_collection = |of: &str| is_array(sort) || ends_with(sort, of);
        // A type of the project could be one of them, unlike the known ones.
        let or_perhaps = |fits: bool| {
            let is_known = is_primitive(sort) || is_boolean(sort) || is_void(sort) || is_text(sort) || is_array(sort) || is_number(sort);
            if fits {
                Fit::Yes
            } else if is_known {
                Fit::No
            } else {
                Fit::Perhaps
            }
        };
        match self {
            Self::Any => Fit::Yes,
            Self::Value => is(!is_void(sort)),
            Self::Boolean => is(is_boolean(sort)),
            Self::Object => is(!is_primitive(sort) && !is_void(sort)),
            Self::Iterable if language == "python" && is_text(sort) => Fit::Yes,
            Self::Iterable => {
                or_perhaps(is_collection(COLLECTIONS) || ends_with(sort, ITERABLES) || language == "go" && sort.starts_with("map["))
            }
            Self::Indexed => or_perhaps(is_number(sort) || is_collection(LISTS)),
            Self::Switched => is(!is_array(sort) && !is_boolean(sort) && !is_void(sort) && !matches!(sort, "long" | "float" | "double")),
            Self::Array => {
                is(is_array(sort) && !["byte", "short", "char", "float", "boolean"].iter().any(|part| sort == format!("{part}[]")))
            }
            Self::ArrayOfObjects => is(is_array(sort) && sort.strip_suffix("[]").is_none_or(|part| !is_primitive(part))),
            Self::Collection => is(!is_array(sort) && ends_with(sort, "Collection List Set Queue Deque Vector Stack")),
            Self::Text => is(is_text(sort)),
            Self::Throwable => or_perhaps(ends_with(sort, "Exception Error Throwable")),
            Self::Closeable if ends_with(sort, "Exception Error Throwable") => Fit::No,
            Self::Closeable => {
                or_perhaps(ends_with(sort, "Stream Reader Writer Closeable Channel Socket Scanner Connection Statement ResultSet Lock"))
            }
            Self::Named(names) => is(names.split(' ').any(|name| name == sort)),
            Self::Type => Fit::No,
        }
    }

    /// Whether few types are this, so that it isn't suggested for one that isn't known.
    fn is_rare(self) -> bool {
        matches!(
            self,
            Self::Array | Self::ArrayOfObjects | Self::Collection | Self::Text | Self::Throwable | Self::Closeable | Self::Named(_)
        )
    }
}

/// A template that can be expanded at a place, with what it can change there, the narrowest first.
#[derive(Clone, Debug)]
pub(crate) struct Postfix {
    pub form: &'static Form,
    pub candidates: Vec<Candidate>,
    /// Whether its types are known to be right.
    pub is_certain: bool,
}

/// The code before a key, as it is without that.
pub(crate) struct Site {
    doc: Document,
    /// The key with its dot, as characters.
    key: Range<usize>,
    /// Whether a semicolon is added for it to be a statement.
    is_ended: bool,
    /// The statement before the key, if that isn't an expression only.
    statement: Option<Range<usize>>,
    candidates: Vec<Candidate>,
}

/// `isTerminalSymbol`: what a key is after.
fn is_terminal(c: char) -> bool {
    c == '.' || c == '!'
}

/// The key before the caret, with the dot before it (`computeTemplateKeyWithoutContextChecking`).
pub(crate) fn key_before(text: &[char]) -> Option<(usize, String)> {
    let word = text.iter().rev().take_while(|c| c.is_alphanumeric() || **c == '_' || **c == '$').count();
    let at = (text.len() - word).checked_sub(1)?;
    if !is_terminal(text[at]) {
        return None;
    }
    // `!` is a key itself, which a dot can be before.
    let key: String = if text[at] == '.' { text[at + 1..].iter().collect() } else { text[at..].iter().collect() };
    let start = if text[at] == '!' && at > 0 && text[at - 1] == '.' { at - 1 } else { at };
    // `a..b` and `a?.b` are something else.
    let before = start.checked_sub(1).map(|before| text[before])?;
    (!is_terminal(before) && !before.is_whitespace()).then(|| (text.len() - start, key))
}

impl Site {
    /// What is before a key, which goes from its dot.
    pub fn new(doc: &Document, key: Range<usize>) -> Option<Self> {
        let language = doc.syntax()?.language().name;
        if forms(language).is_empty() {
            return None;
        }
        let (line, column) = doc.position_of(key.end);
        let text = doc.line(line);
        let after = text.chars().skip(column).collect::<String>();
        let after = after.trim_start();
        // `semicolonNeeded`: nothing is after it that goes on with the statement.
        let is_open = after.is_empty() || after.starts_with('}') || after.starts_with("//") || after.starts_with("/*");
        let ends = !matches!(language, "python" | "go");
        // Rust's last expression is a statement without one.
        let is_last = || {
            let following = (line + 1..doc.line_count()).map(|line| doc.line(line)).find(|line| !line.trim().is_empty());
            language == "rust" && (after.starts_with('}') || following.is_some_and(|line| line.trim_start().starts_with('}')))
        };
        let is_ended = is_open && ends && !is_last();
        let mut without = doc.clone();
        without.replace(key.start, key.end, if is_ended { ";" } else { "" });
        without.parse(Some(PARSE_BUDGET));
        let end = without.rope().char_to_byte(key.start);
        let syntax = without.syntax()?;
        let candidates = syntax.expressions_before(without.rope(), end);
        let statement = syntax.statement_before(without.rope(), end);
        let to_chars = |bytes: Range<usize>| without.rope().byte_to_char(bytes.start)..without.rope().byte_to_char(bytes.end);
        let candidates = candidates.into_iter().map(|candidate| Candidate {
            range: to_chars(candidate.range),
            statement: candidate.statement.map(to_chars),
            before: candidate.before.map(|before| without.rope().byte_to_char(before)),
            ..candidate
        });
        let (candidates, statement) = (candidates.collect(), statement.map(to_chars));
        Some(Self { doc: without, key, is_ended, statement, candidates })
    }

    fn language(&self) -> &'static str {
        self.doc.syntax().map_or("", |syntax| syntax.language().name)
    }

    /// Where something that ends at the key or after it does in the text with that.
    fn outer(&self, end: usize) -> usize {
        self.key.end + (end - self.key.start).saturating_sub(usize::from(self.is_ended))
    }

    /// The templates that apply. `is_tried` tells that one is asked for, not only looked for.
    pub fn templates(&self, is_tried: bool, settings: &PostfixSettings) -> Vec<Postfix> {
        let language = self.language();
        let forms = forms(language).iter().filter(|form| settings.is_on(language, form.key)).filter_map(|form| {
            if form.scope == Whole {
                let is_there = self.statement.is_some();
                return is_there.then(|| Postfix { form, candidates: Vec::new(), is_certain: true });
            }
            let fit = |candidate: &Candidate| form.takes.fit(candidate.sort.as_deref(), candidate.creates, language);
            let in_scope = |candidate: &&Candidate| match form.scope {
                Statement => candidate.statement.is_some(),
                Value => candidate.statement.is_some() || candidate.is_whole_value,
                Extracted => candidate.before.is_some(),
                _ => true,
            };
            // `collectExpressions` leaves out those in parentheses, and only some templates take the whole statement then.
            let is_editable = !matches!(form.key, "!" | "not" | "cast" | "par" | "new" | "stream" | "var");
            let is_left_out = |candidate: &Candidate| {
                let is_any = matches!(form.scope, Expression | Extracted);
                let is_kept = !is_editable && candidate.statement.is_some();
                is_any && (candidate.is_assignment || language == "java" && candidate.in_parentheses && !is_kept)
            };
            let is_negating = form.text.contains("$NOT$") && form.scope == Expression;
            let candidates =
                self.candidates.iter().filter(in_scope).filter(|candidate| fit(candidate) != Fit::No && !is_left_out(candidate));
            let candidates: Vec<_> = candidates.filter(|candidate| !is_negating || candidate.negated.is_some()).cloned().collect();
            let is_certain = candidates.iter().any(|candidate| fit(candidate) == Fit::Yes);
            (!candidates.is_empty()).then_some(Postfix { form, candidates, is_certain })
        });
        forms.filter(|found| is_tried || found.is_certain || !found.form.takes.is_rare()).collect()
    }

    pub fn text(&self, range: Range<usize>) -> String {
        self.doc.text(range.start, range.end)
    }

    /// A level of indentation.
    fn level(&self) -> String {
        match self.doc.indent_style() {
            (_, true) => "\t".to_owned(),
            (width, false) => " ".repeat(width),
        }
    }

    /// Text that goes a level deeper, but for its first line.
    fn deeper(&self, text: &str) -> String {
        let unit = self.level();
        let lines = text.split('\n').enumerate();
        let lines = lines.map(|(index, line)| if index == 0 || line.trim().is_empty() { line.to_owned() } else { format!("{unit}{line}") });
        lines.collect::<Vec<_>>().join("\n")
    }

    /// An import that the code needs, as an edit of the text with the key (`AddImportHelper.addOrUpdateFromImportStatement`).
    pub fn import(&self, form: &Form) -> Option<(Range<usize>, String)> {
        if self.language() != "python" || form.key != "cast" {
            return None;
        }
        let doc = &self.doc;
        let is_import = |line: &str| line.starts_with("import ") || line.starts_with("from ");
        let lines = || (0..doc.position_of(self.key.start).0).map(|line| (line, doc.line(line)));
        let names_it = |line: &str| line.starts_with("from typing import") && line.split([',', ' ', '(']).any(|name| name.trim() == "cast");
        if lines().any(|(_, line)| names_it(&line)) {
            return None;
        }
        // After the last of the first imports, or else before the code.
        let last = lines().take_while(|(_, line)| is_import(line) || line.trim().is_empty() || line.starts_with('#'));
        let (at, gap) = match last.filter(|(_, line)| is_import(line)).last() {
            Some((line, _)) => (line + 1, ""),
            None => (lines().take_while(|(_, line)| line.starts_with('#')).count(), "\n\n"),
        };
        let at = doc.char_index(at, 0);
        Some((at..at, format!("from typing import cast\n{gap}")))
    }

    /// The live template that a template is for one of its candidates, and what of the text with the key it replaces.
    pub fn expansion(&self, form: &'static Form, candidate: Option<&Candidate>) -> Option<(LiveTemplate, Range<usize>)> {
        let language = self.language();
        let mut template = LiveTemplate::new("", form.key, form.text, form.example);
        template.text = form.text.replace("    ", &self.level());
        let mut values: Vec<(&str, String)> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        let range = match candidate {
            None => {
                let statement = self.statement.clone()?;
                let ends = if self.is_ended { statement.end.min(self.key.start) } else { statement.end };
                let text = self.text(statement.start..ends);
                let ended = if self.is_ended && !text.ends_with([';', '}']) { ";" } else { "" };
                values.push(("STATEMENT", self.deeper(&text) + ended));
                template.text = with_free_name(&template.text, &self.doc, statement.start);
                statement.start..self.outer(statement.end)
            }
            Some(candidate) => {
                let text = self.text(candidate.range.clone());
                let (sort, value) = (candidate.sort.as_deref(), text.clone());
                let inner = text.strip_prefix('(').and_then(|text| text.strip_suffix(')')).filter(|_| candidate.in_parentheses);
                let bare = inner.map_or(text.clone(), |inner| inner.trim().to_owned());
                let not = candidate.negated.clone().unwrap_or_default();
                let not = match not.strip_prefix('(').and_then(|not| not.strip_suffix(')')) {
                    Some(inner) if candidate.in_parentheses && form.scope == Statement && language != "java" => inner.to_owned(),
                    _ => not,
                };
                let is_counted = sort.is_some_and(is_number);
                let bound = if is_counted { text.clone() } else { length_of(&text, sort, language) };
                let last = if is_counted { bound.clone() } else { format!("{bound} - 1") };
                let index_type = sort.filter(|_| is_counted).unwrap_or("int").to_owned();
                let own_type = match (language, sort) {
                    ("java", Some(sort)) if !matches!(sort, "Array" | "list") => sort.to_owned(),
                    _ => "var".to_owned(),
                };
                let optional = match sort {
                    Some("int") => "OptionalInt.of",
                    Some("long") => "OptionalLong.of",
                    Some("double") => "OptionalDouble.of",
                    Some(sort) if is_primitive(sort) => "Optional.of",
                    _ if text.starts_with('"') || text.starts_with("new ") => "Optional.of",
                    _ => "Optional.ofNullable",
                };
                let called = if candidate.creates == Some(Creates::Called) { "$END$" } else { "($END$)" };
                template.text = template.text.replace("$CALLED$", called).replace("$OPTIONAL$", optional);
                let is_part = form.scope == Extracted && candidate.statement.is_none();
                let start = candidate.before.filter(|_| is_part).unwrap_or(candidate.range.start);
                if is_part {
                    // The rest of the statement goes on with the name.
                    values.push(("BEFORE", self.text(start..candidate.range.start)));
                    template.text = template.text.replace("$REST$", "\n$BEFORE$$NAME$");
                } else {
                    template.text = template.text.replace("$REST$", "");
                }
                let tight = if candidate.is_loose { format!("({text})") } else { text.clone() };
                values.extend([("EXPR", text), ("TIGHT", tight), ("BARE", bare), ("NOT", not), ("BOUND", bound), ("LAST", last)]);
                values.extend([("OWN_TYPE", own_type), ("INDEX_TYPE", index_type)]);
                if form.text.contains("$NAME$ = $") || form.text.contains("$NAME$ := $") {
                    let syntax = self.doc.syntax()?;
                    let declared = syntax.declared(self.doc.rope(), self.doc.rope().char_to_byte(candidate.range.start));
                    let taken: Vec<_> = declared.into_iter().map(|variable| variable.name).collect();
                    names = of_value(&value, sort, &taken, matches!(language, "rust" | "python" | "c"));
                }
                values.push(("SIGN", if is_counted { ">" } else { ">=" }.to_owned()));
                let whole = candidate.statement.as_ref().filter(|_| matches!(form.scope, Statement | Extracted | Value));
                start..whole.map_or(self.key.end, |statement| self.outer(statement.end))
            }
        };
        let is_used = |name: &str| template.text.contains(&format!("${name}$"));
        let constants = values.iter().filter(|(name, _)| is_used(name)).map(|(name, value)| {
            let value = quoted(value);
            TemplateVariable { name: (*name).to_owned(), default: value.clone(), expression: value, always_stops: false }
        });
        let constants: Vec<_> = constants.collect();
        let own = VARIABLES.iter().filter(|(name, ..)| is_used(name) && values.iter().all(|(other, _)| other != name));
        let own = own.map(|(name, expression, default, always_stops)| {
            let default = match *name {
                "ITEM_TYPE" => "\"var\"",
                // `SuggestVariableNameMacro` has none for what isn't known.
                "NAME" if language == "java" => "",
                _ => default,
            };
            TemplateVariable {
                name: (*name).to_owned(),
                expression: (*expression).to_owned(),
                default: default.to_owned(),
                always_stops: *always_stops,
            }
        });
        let mut own: Vec<_> = own.collect();
        if let (Some(variable), Some(first)) = (own.iter_mut().find(|variable| variable.name == "NAME"), names.first()) {
            variable.default = quoted(first);
            let all: Vec<_> = names.iter().map(|name| quoted(name)).collect();
            variable.expression = if all.len() > 1 { format!("enum({})", all.join(",")) } else { quoted(first) };
        }
        template.variables = constants.into_iter().chain(own).collect();
        // Nothing of these is at the end of a line that ended already.
        let ends_itself = matches!(language, "javascript" | "typescript" | "tsx") && !self.is_ended && range.end == self.key.end;
        if ends_itself && form.scope == Statement {
            template.text = template.text.replace(";$END$", "$END$");
        }
        Some((template, range))
    }
}

/// How many elements something has.
fn length_of(text: &str, sort: Option<&str>, language: &str) -> String {
    let is_list = sort.is_some_and(|sort| !is_array(sort) && ends_with(sort, LISTS));
    match language {
        "go" => format!("len({text})"),
        "java" if is_list => format!("{text}.size()"),
        "c_sharp" if is_list => format!("{text}.Count"),
        "c_sharp" => format!("{text}.Length"),
        _ => format!("{text}.length"),
    }
}

/// A text as an expression of a template's variable.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_templates::{self, Spot, around};
    use crate::settings::SmartKeysSettings;

    fn document(name: &str, text: &str) -> (Document, usize) {
        let mut doc = Document::from_text(&text.replace('¦', ""));
        doc.set_language(std::path::Path::new(name));
        doc.parse(None);
        (doc, text.chars().position(|c| c == '¦').unwrap())
    }

    /// What a key gives, for the candidate with this number; `¦` is where it ends.
    fn expanded(name: &str, text: &str, index: usize) -> Option<String> {
        let (mut doc, caret) = document(name, text);
        let before: Vec<char> = doc.text(0, caret).chars().collect();
        let (length, key) = key_before(&before)?;
        let site = Site::new(&doc, caret - length..caret)?;
        let found = site.templates(true, &PostfixSettings::default()).into_iter().find(|found| found.form.key == key)?;
        let (template, range) = site.expansion(found.form, found.candidates.get(index))?;
        let around = around(&doc, range.clone());
        let expanded = live_templates::expand(&template, &doc, range.clone(), None, around, SmartKeysSettings::default());
        let end = expanded.spots.iter().find(|(spot, _)| *spot == Spot::End).map(|(_, place)| place.start).unwrap();
        let mut text: Vec<char> = expanded.text.chars().collect();
        text.insert(end, '¦');
        doc.replace(range.start, range.end, &text.into_iter().collect::<String>());
        let mut edits = expanded.edits;
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        edits.iter().for_each(|(range, text)| doc.replace(range.start, range.end, text));
        Some(doc.text(0, doc.len_chars()))
    }

    /// The names of a type that is imported where it is used are written short.
    fn in_java(statement: &str, index: usize) -> String {
        const START: &str =
            "class A {\n    void f(boolean b, int n, long l, String s, String[] xs, List<String> list, Object o, Exception x) {\n        ";
        let text = format!("{START}{statement}\n    }}\n}}\n");
        let text = expanded("A.java", &text, index).unwrap_or_else(|| "nothing".into());
        let text = text.strip_prefix(START).map(|text| text.trim_end_matches("\n    }\n}\n").to_owned()).unwrap_or(text);
        text.replace("\n        ", "\n")
    }

    #[test]
    fn java() {
        let cases = [
            ("b.if¦", "if (b) {\n    ¦\n}"),
            ("(n > 0).if¦", "if (n > 0) {\n    ¦\n}"),
            ("b.if¦;", "if (b) {\n    ¦\n}"),
            ("b.if¦\n        b = true;", "if (b) {\n    ¦\n}\nb = true;"),
            ("n.if¦", "nothing"),
            ("f(.if¦", "nothing"),
            ("n == 1 && b.else¦", "if (n != 1 || !b) {\n    ¦\n}"),
            ("xs.fori¦", "for (int i = 0; i < xs.length; i++) {\n    ¦\n}"),
            ("l.fori¦", "for (long i = 0; i < l; i++) {\n    ¦\n}"),
            ("list.forr¦", "for (int i = list.size() - 1; i >= 0; i--) {\n    ¦\n}"),
            ("n.forr¦", "for (int i = n; i > 0; i--) {\n    ¦\n}"),
            ("xs.for¦", "for (String string : xs) {\n    ¦\n}"),
            ("list.iter¦", "for (String string : list) {\n    ¦\n}"),
            ("s.nn¦", "if (s != null) {\n    ¦\n}"),
            ("n.null¦", "nothing"),
            ("s.sout¦", "System.out.println(s);¦"),
            ("s.soutv¦", "System.out.println(\"s = \" + s);¦"),
            ("s.trim().var¦", "String trim = s.trim();¦"),
            ("s.return¦", "return s;¦"),
            ("o.instanceof¦", "o instanceof  ? (() o)¦ : null;"),
            ("o.cast¦", "(() o)¦"),
            ("x.throw¦", "throw x;¦"),
            ("s.throw¦", "nothing"),
            ("Foo.new¦", "new Foo(¦)"),
            ("Foo(1).new¦", "new Foo(1)¦"),
            ("String t = n + 1.switch¦", "String t = switch (n + 1) {\n    ¦\n}"),
            ("f(1).try¦", "try {\n    f(1);¦\n} catch (Exception e) {\n    throw new RuntimeException(e);\n}"),
            ("int k = f(1).try¦", "try {\n    int k = f(1);¦\n} catch (Exception e) {\n    throw new RuntimeException(e);\n}"),
            ("f(1);.try¦", "try {\n    f(1);¦\n} catch (Exception e) {\n    throw new RuntimeException(e);\n}"),
        ];
        for (typed, wanted) in cases {
            assert_eq!(in_java(typed, 0), wanted, "{typed}");
        }
        assert_eq!(in_java("String t = s.opt¦;", 0).split_once("class").unwrap().0, "import java.util.Optional;\n\n",);
        assert_eq!(in_java("f(s.trim().var¦);", 0), "String trim = s.trim();\nf(trim¦);");
        assert_eq!(in_java("b || n > 1.not¦", 0), "b || n <= 1¦");
        assert_eq!(in_java("b || n > 1.not¦", 1), "!b && n <= 1¦");
    }

    #[test]
    fn other_languages() {
        let cases = [
            ("a.py", "def f(xs):\n    xs.for¦\n", "def f(xs):\n    for x in xs:\n        ¦\n"),
            ("a.py", "def f(a, b):\n    a + b.return¦\n", "def f(a, b):\n    return a + b¦\n"),
            ("a.py", "f(1).main¦\n", "if __name__ == '__main__':\n    f(1)¦\n"),
            ("a.py", "x = xs.compl¦\n", "x = [x for x in xs]¦\n"),
            ("a.py", "x == 1.ifn¦\n", "if x == 1 is None:\n    ¦\n"),
            ("a.js", "function f(xs) {\n    xs.for¦\n}\n", "function f(xs) {\n    for (const x of xs) {\n        ¦\n    }\n}\n"),
            ("a.ts", "f(g(1).const¦);\n", "const g = g(1);\nf(g¦);\n"),
            (
                "a.cs",
                "class A { void F(int[] xs) {\n    xs.forr¦\n} }\n",
                "class A { void F(int[] xs) {\n    for (var i = xs.Length - 1; i >= 0; i--) {\n        ¦\n    }\n} }\n",
            ),
            ("a.cpp", "void f(int a) {\n    a.sizeof¦\n}\n", "nothing"),
            ("a.c", "void f(int a) {\n    a.while¦\n}\n", "void f(int a) {\n    while (a) {\n        ¦\n    }\n}\n"),
            (
                "a.go",
                "package a\n\nfunc f(xs []int) {\n\txs.for¦\n}\n",
                "package a\n\nfunc f(xs []int) {\n\tfor _, x := range xs {\n\t\t¦\n\t}\n}\n",
            ),
            (
                "a.go",
                "package a\n\nfunc f(err error) {\n\terr.err¦\n}\n",
                "package a\n\nfunc f(err error) {\n\tif err != nil {\n\t\treturn err¦\n\t}\n}\n",
            ),
            ("a.rs", "fn f(a: bool) {\n    a.if¦\n}\n", "fn f(a: bool) {\n    if a {\n        ¦\n    }\n}\n"),
            ("a.rs", "fn f(a: u8) {\n    g(h(a).let¦);\n}\n", "fn f(a: u8) {\n    let h = h(a);\n    g(h¦);\n}\n"),
            ("a.rs", "fn f(a: u8) {\n    0..a.if¦\n}\n", "nothing"),
            ("a.rs", "fn f(a: u8) {\n    0..a.for¦\n}\n", "fn f(a: u8) {\n    for value in 0..a {\n        ¦\n    }\n}\n"),
        ];
        for (name, text, wanted) in cases {
            assert_eq!(expanded(name, text, 0).as_deref().unwrap_or("nothing"), wanted, "{text}");
        }
    }

    /// The keys that are suggested after an expression.
    fn keys(statement: &str) -> String {
        let text = format!("class A {{\n    void f(boolean a, int n, String[] xs) {{\n        {statement}\n    }}\n}}\n");
        let (doc, caret) = document("A.java", &text);
        let site = Site::new(&doc, caret - 1..caret).unwrap();
        site.templates(false, &PostfixSettings::default()).iter().map(|found| found.form.key).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn suggested_as_in_intellij() {
        // As the reference build lists them, but for `field`, which isn't ported.
        assert_eq!(keys("a.¦"), "! arg assert cast castvar else if iop lambda not opt par return serr souf sout soutv try var while");
        assert_eq!(keys("n.¦"), "arg cast castvar fori forr iop lambda opt par return serr souf sout soutv switch try var");
        assert_eq!(
            keys("xs.¦"),
            "arg cast castvar for fori forr inst instanceof iop iter lambda nn notnull null opt par reqnonnull return serr souf sout soutv \
             stream synchronized toList toList try var"
        );
        assert_eq!(keys("int k = n.¦"), "arg cast opt par switch try var");
        assert_eq!(keys("f(a.¦);"), "! arg cast not opt par var");
        assert_eq!(keys("(a && n > 1).¦"), "! assert cast castvar else if iop lambda not par return serr souf sout soutv try var while");
    }
}
