// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - java/java-impl/src/com/intellij/codeInsight/template/postfix/templates/JavaPostfixTemplateProvider.java, and the templates beside it
// - java/java-impl/src/com/intellij/codeInsight/template/postfix/templates/editable/JavaPostfixTemplateExpressionCondition.java
// - python/python-code-insight/src/com/jetbrains/python/codeInsight/postfix/PyPostfixTemplateProvider.java, and the templates beside it
// - python/python-code-insight/src/com/jetbrains/python/codeInsight/postfix/PyPostfixTemplateExpressionCondition.kt

//! The templates that Jolt has, and the types that each is for.

use std::borrow::Cow;
use std::rc::Rc;

use jolt_syntax::Creates;

use super::own::{Condition, OwnTemplate};

/// What a template changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Takes {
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
    /// What a template of the user's is for.
    OneOf(Rc<[Condition]>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Fit {
    No,
    /// The file doesn't tell.
    Perhaps,
    Yes,
}

/// A template. Its text is a live template's, with these variables besides its own:
/// - `EXPR`: the expression, `TIGHT`: with parentheses if it is made of several, `BARE`: without those around it, `NOT`: its opposite
/// - `STATEMENT`: the statement
/// - `BOUND` and `LAST`: how many times to go, and where to start to go back
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Form {
    /// `PostfixTemplate.getId`: the key it comes with, or the example where several have that.
    pub id: Cow<'static, str>,
    pub key: Cow<'static, str>,
    pub example: Cow<'static, str>,
    pub(super) text: Cow<'static, str>,
    pub(super) scope: Scope,
    pub(super) takes: Takes,
}

const fn form(key: &'static str, example: &'static str, text: &'static str, scope: Scope, takes: Takes) -> Form {
    let id = Cow::Borrowed(if matches!(key.as_bytes(), b"toList") { example } else { key });
    Form { id, key: Cow::Borrowed(key), example: Cow::Borrowed(example), text: Cow::Borrowed(text), scope, takes }
}

impl Form {
    /// `PostfixTemplate.getKey`: `!` is the only one without a dot.
    pub fn key_with_dot(&self) -> String {
        if self.key == "!" { self.key.to_string() } else { format!(".{}", self.key) }
    }

    /// `PostfixTemplatesCheckboxTree.isEditable`.
    pub fn is_editable(&self) -> bool {
        self.key != "!"
    }

    /// Whether it is one of the user's, whose variables are only the expression and places to fill in.
    pub(super) fn is_own(&self) -> bool {
        matches!(self.takes, Takes::OneOf(_))
    }

    /// This one as the user changed it, or one of the user's.
    pub fn of(own: &OwnTemplate, changed: Option<&Form>) -> Option<Form> {
        let (id, key) = (Cow::Owned(own.id.clone()), Cow::Owned(own.key.clone()));
        Some(match (&own.body, changed) {
            (None, changed) => {
                let changed = changed?;
                let (example, text) = (changed.example.clone(), changed.text.clone());
                Form { id, key, example, text, scope: changed.scope, takes: changed.takes.clone() }
            }
            (Some(body), _) => Form {
                id,
                key,
                example: Cow::Borrowed(""),
                text: Cow::Owned(body.text.clone()),
                scope: if body.topmost { Statement } else { Expression },
                takes: Takes::OneOf(body.conditions.clone().into()),
            },
        })
    }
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

/// The languages with templates, by the one that the others of a group share them with, and their names in the settings.
pub const GROUPS: [(&str, &str); 8] = [
    ("c", "C"),
    ("cpp", "C++"),
    ("c_sharp", "C#"),
    ("go", "Go"),
    ("java", "Java"),
    ("javascript", "JavaScript and TypeScript"),
    ("python", "Python"),
    ("rust", "Rust"),
];

/// The group that a language is in.
pub(crate) fn group_of(language: &str) -> Option<&'static str> {
    let language = if matches!(language, "typescript" | "tsx") { "javascript" } else { language };
    GROUPS.iter().map(|(group, _)| *group).find(|group| *group == language)
}

thread_local! {
    static BUNDLED: [Rc<[Rc<Form>]>; GROUPS.len()] = GROUPS.map(|(group, _)| table(group).iter().cloned().map(Rc::new).collect());
}

/// A group's templates as they come with Jolt.
pub fn bundled(group: &str) -> Rc<[Rc<Form>]> {
    let index = GROUPS.iter().position(|(other, _)| *other == group);
    index.map_or_else(|| Rc::from([]), |index| BUNDLED.with(|bundled| bundled[index].clone()))
}

fn table(group: &str) -> &'static [Form] {
    match group {
        "java" => JAVA,
        "python" => PYTHON,
        "javascript" => SCRIPT,
        "c_sharp" => C_SHARP,
        "c" => C,
        "cpp" => CPP,
        "go" => GO,
        "rust" => RUST,
        _ => &[],
    }
}

/// `JavaPostfixTemplatesUtils.isNumber`, with the numbers of the other languages.
pub(super) fn is_number(sort: &str) -> bool {
    let whole = "int byte short long Integer Byte Short Long uint ulong sbyte ushort size_t number";
    whole.split(' ').any(|other| other == sort)
        || sort
            .strip_prefix(['i', 'u'])
            .or(sort.strip_prefix("int"))
            .or(sort.strip_prefix("uint"))
            .is_some_and(|bits| matches!(bits, "8" | "16" | "32" | "64" | "128" | "size"))
}

pub(super) fn is_primitive(sort: &str) -> bool {
    is_number(sort) && !sort.starts_with(|c: char| c.is_ascii_uppercase())
        || matches!(sort, "boolean" | "bool" | "char" | "float" | "double" | "f32" | "f64" | "float32" | "float64")
}

pub(super) fn is_boolean(sort: &str) -> bool {
    matches!(sort, "boolean" | "bool" | "Boolean")
}

pub(super) fn is_void(sort: &str) -> bool {
    matches!(sort, "void" | "()" | "None")
}

pub(super) fn is_text(sort: &str) -> bool {
    matches!(sort, "String" | "string" | "str" | "&str" | "java.lang.String")
}

/// A type's name without its parameters, and without what is before it.
pub(super) fn bare(sort: &str) -> &str {
    let sort = sort.trim_start_matches(['&', '*']).trim_start_matches("mut ").trim();
    let sort = sort[..sort.find('<').unwrap_or(sort.len())].trim();
    sort.rsplit(['.', ':']).next().unwrap_or(sort)
}

pub(super) fn is_array(sort: &str) -> bool {
    let sort = sort.trim_start_matches(['&', '*']);
    sort.ends_with(']') && !sort.starts_with("dict") || matches!(sort, "Array" | "list")
}

pub(super) fn ends_with(sort: &str, endings: &str) -> bool {
    endings.split(' ').any(|ending| bare(sort).ends_with(ending))
}

pub(super) const LISTS: &str = "List Vector Stack Vec Array Slice VecDeque list";
const COLLECTIONS: &str =
    "Collection List Set Queue Deque Vector Stack Vec Array Slice Map list set dict tuple Dictionary Sequence HashMap";
const ITERABLES: &str = "Iterable Iterator Enumerable IEnumerable Path Generator Range range";

impl Takes {
    pub fn fit(&self, sort: Option<&str>, creates: Option<Creates>, language: &str) -> Fit {
        let is = |fits: bool| if fits { Fit::Yes } else { Fit::No };
        if let Self::OneOf(conditions) = self {
            // `getExpressionCompositeCondition`.
            let fits = conditions.iter().map(|condition| Self::fit_condition(condition, sort, creates, language));
            return fits.max().unwrap_or(Fit::Yes);
        }
        if *self == Self::Type {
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
            Self::Type | Self::OneOf(_) => Fit::No,
        }
    }

    /// The same types as a condition.
    fn of(condition: &Condition) -> Option<Self> {
        Some(match condition {
            Condition::NonVoid | Condition::NonNone => Self::Value,
            Condition::Boolean => Self::Boolean,
            Condition::NotPrimitive => Self::Object,
            Condition::ArrayOfObjects => Self::ArrayOfObjects,
            Condition::Text => Self::Text,
            Condition::Iterable => Self::Iterable,
            Condition::Exception => Self::Throwable,
            // What inherits from these is known by its name.
            Condition::Named(name) => match bare(name) {
                "Iterable" => Self::Iterable,
                "Collection" => Self::Collection,
                "String" => Self::Text,
                "Throwable" | "Exception" => Self::Throwable,
                _ => return None,
            },
            _ => return None,
        })
    }

    fn fit_condition(condition: &Condition, sort: Option<&str>, creates: Option<Creates>, language: &str) -> Fit {
        if let Some(takes) = Self::of(condition) {
            return takes.fit(sort, creates, language);
        }
        // The same for what isn't known.
        let Some(sort) = sort else { return Self::Value.fit(None, creates, language) };
        let fits = match condition {
            Condition::Void => is_void(sort),
            Condition::Number => is_number(sort),
            Condition::Array => is_array(sort),
            Condition::Dict => matches!(bare(sort), "dict"),
            Condition::List => matches!(bare(sort), "list") || ends_with(sort, "List"),
            Condition::Set => matches!(bare(sort), "set") || ends_with(sort, "Set"),
            Condition::Tuple => bare(sort) == "tuple",
            Condition::Named(name) if bare(name) == "List" => ends_with(sort, LISTS),
            Condition::Named(name) => sort == name || bare(sort) == bare(name),
            _ => false,
        };
        let is_known = is_primitive(sort) || is_boolean(sort) || is_void(sort) || is_text(sort) || is_array(sort) || is_number(sort);
        match condition {
            _ if fits => Fit::Yes,
            // It could be one that inherits from it.
            Condition::Named(_) if !is_known => Fit::Perhaps,
            _ => Fit::No,
        }
    }

    /// Whether few types are this, so that it isn't suggested for one that isn't known.
    pub fn is_rare(&self) -> bool {
        if let Self::OneOf(conditions) = self {
            use Condition::{Boolean, Iterable, NonNone, NonVoid, NotPrimitive, Number};
            let is_rare = |condition: &Condition| !matches!(condition, NonVoid | NonNone | NotPrimitive | Boolean | Number | Iterable);
            return !conditions.is_empty() && conditions.iter().all(is_rare);
        }
        matches!(
            self,
            Self::Array | Self::ArrayOfObjects | Self::Collection | Self::Text | Self::Throwable | Self::Closeable | Self::Named(_)
        )
    }
}
