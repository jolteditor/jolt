// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/templates/editable/EditablePostfixTemplateWithMultipleExpressions.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/templates/editable/PostfixChangedBuiltinTemplate.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/templates/editable/PostfixTemplateWrapper.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/templates/PostfixTemplatesUtils.java
// - java/java-impl/src/com/intellij/codeInsight/template/postfix/templates/editable/JavaPostfixTemplateExpressionCondition.java
// - python/python-code-insight/src/com/jetbrains/python/codeInsight/postfix/PyPostfixTemplateExpressionCondition.kt

//! The templates that the user adds or changes.

/// What an expression has to be for a template (`PostfixTemplateExpressionCondition`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Condition {
    Void,
    NonVoid,
    Boolean,
    Number,
    NotPrimitive,
    Array,
    ArrayOfObjects,
    Text,
    Iterable,
    Dict,
    List,
    Set,
    Tuple,
    NonNone,
    Exception,
    /// `JavaPostfixTemplateExpressionFqnCondition`, `PyClassCondition`.
    Named(String),
}

/// `getId` and `getPresentableName` of each.
const CONDITIONS: [(Condition, &str, &str); 15] = [
    (Condition::Void, "void", "void"),
    (Condition::NonVoid, "non void", "non void"),
    (Condition::Boolean, "boolean", "boolean"),
    (Condition::Number, "number", "number"),
    (Condition::NotPrimitive, "notPrimitive", "not primitive type"),
    (Condition::Array, "array", "array"),
    (Condition::ArrayOfObjects, "array reference", "array of non-primitive types"),
    (Condition::Text, "string", "string"),
    (Condition::Iterable, "iterable", "iterable"),
    (Condition::Dict, "dict", "dict"),
    (Condition::List, "list", "list"),
    (Condition::Set, "set", "set"),
    (Condition::Tuple, "tuple", "tuple"),
    (Condition::NonNone, "non none", "non None"),
    (Condition::Exception, "exception", "exception"),
];

/// What a stored type starts with.
const NAMED: &str = "fqn:";

impl Condition {
    pub fn presentable_name(&self) -> String {
        match self {
            Self::Named(name) => name.clone(),
            other => CONDITIONS.iter().find(|(condition, ..)| condition == other).map_or("", |(.., name)| name).to_owned(),
        }
    }

    pub fn stored(&self) -> String {
        match self {
            Self::Named(name) => format!("{NAMED}{name}"),
            other => CONDITIONS.iter().find(|(condition, ..)| condition == other).map_or("", |(_, id, _)| id).to_owned(),
        }
    }

    pub fn from_stored(text: &str) -> Option<Self> {
        if let Some(name) = text.strip_prefix(NAMED) {
            return Some(Self::Named(name.to_owned()));
        }
        CONDITIONS.iter().find(|(_, id, _)| *id == text).map(|(condition, ..)| condition.clone())
    }

    /// `fillConditions`: those to choose from in a language. Jolt's own languages have the types that their templates know.
    pub fn of(group: &str) -> &'static [Condition] {
        use Condition::*;
        match group {
            "java" => &[Void, NonVoid, Boolean, Number, NotPrimitive, Array],
            "python" => &[Boolean, Number, Text, Iterable, Dict, List, Set, Tuple, NonNone, Exception],
            _ => &[Void, NonVoid, Boolean, Number, Text, NotPrimitive, Array, Iterable],
        }
    }
}

/// What a template of the user's does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Body {
    pub text: String,
    /// One of them is enough, and anything is if there are none.
    pub conditions: Vec<Condition>,
    /// `isUseTopmostExpression`.
    pub topmost: bool,
}

/// A template that the user added, or a change of one that comes with Jolt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnTemplate {
    /// The language, or the group of those that share their templates.
    pub group: String,
    /// That of the changed template, or one that no other has.
    pub id: String,
    pub key: String,
    /// None in a changed template, of which only the key can be another (`DefaultPostfixTemplateEditor`).
    pub body: Option<Body>,
}

/// `PostfixTemplatesUtils.generateTemplateId`.
pub fn new_id(key: &str, is_taken: impl Fn(&str) -> bool) -> String {
    let first = format!("{key}@userDefined");
    let numbered = (1..).map(|number| format!("{first}{number}"));
    std::iter::once(first.clone()).chain(numbered).find(|id| !is_taken(id)).unwrap_or_default()
}
