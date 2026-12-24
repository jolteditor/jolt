// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/base/src/com/intellij/openapi/util/text/Pluralizer.java
// - platform/util/base/src/com/intellij/openapi/util/text/Strings.java
// - platform/util/text-matching/src/com/intellij/psi/codeStyle/NameUtil.java
// - java/java-impl/src/com/intellij/psi/impl/source/codeStyle/JavaCodeStyleManagerImpl.java

//! Names for what a template declares: the singular of a collection's name, and the words of a type's.

use std::sync::OnceLock;

use jolt_ui::name_matcher::name_to_word_list;
use regex::Regex;

/// Words with a plural of their own.
const IRREGULAR: [(&str, &str); 34] = [
    ("this", "these"),
    ("that", "those"),
    ("echo", "echoes"),
    ("dingo", "dingoes"),
    ("volcano", "volcanoes"),
    ("tornado", "tornadoes"),
    ("torpedo", "torpedoes"),
    ("genus", "genera"),
    ("viscus", "viscera"),
    ("stigma", "stigmata"),
    ("stoma", "stomata"),
    ("dogma", "dogmata"),
    ("lemma", "lemmata"),
    ("anathema", "anathemata"),
    ("ox", "oxen"),
    ("axe", "axes"),
    ("die", "dice"),
    ("yes", "yeses"),
    ("foot", "feet"),
    ("eave", "eaves"),
    ("goose", "geese"),
    ("tooth", "teeth"),
    ("quiz", "quizzes"),
    ("human", "humans"),
    ("proof", "proofs"),
    ("carve", "carves"),
    ("valve", "valves"),
    ("looey", "looies"),
    ("thief", "thieves"),
    ("groove", "grooves"),
    ("pickaxe", "pickaxes"),
    ("whiskey", "whiskies"),
    ("index", "indices"),
    ("person", "people"),
];

/// The singular's rules, of which the last that fits counts.
const SINGULAR: [(&str, &str); 28] = [
    ("(.)s$", "$1"),
    ("([^aeiou]s)es$", "$1"),
    ("(wi|kni|(?:after|half|high|low|mid|non|night|[^\\w]|^)li)ves$", "${1}fe"),
    ("(ar|(?:wo|[ae])l|[eo][ao])ves$", "${1}f"),
    ("ies$", "y"),
    ("\\b([pl]|zomb|(?:neck|cross)?t|coll|faer|food|gen|goon|group|lass|talk|goal|cut)ies$", "${1}ie"),
    ("\\b(mon|smil)ies$", "${1}ey"),
    ("^(m|l)ice$", "${1}ouse"),
    ("(seraph|cherub)im$", "$1"),
    (".(x|ch|ss|sh|zz|tto|go|cho|alias|[^aou]us|t[lm]as|gas|(?:her|at|gr)o|ris)(?:es)?$", "$1"),
    ("(analy|^ba|diagno|parenthe|progno|synop|the|empha|cri)(?:sis|ses)$", "${1}sis"),
    ("(movie|twelve|abuse|e[mn]u)s$", "$1"),
    ("(test)(?:is|es)$", "${1}is"),
    ("(x|ch|.ss|sh|zz|tto|go|cho|alias|[^aou]us|tlas|gas|(?:her|at|gr)o|ris)(?:es)?$", "$1"),
    ("(e[mn]u)s?$", "$1"),
    ("(cookie|movie|twelve)s$", "$1"),
    ("(cris|test|diagnos)(?:is|es)$", "${1}is"),
    ("(alumn|syllab|octop|vir|radi|nucle|fung|cact|stimul|termin|bacill|foc|uter|loc|strat)(?:us|i)$", "${1}us"),
    ("(agend|addend|millenni|dat|extrem|bacteri|desiderat|strat|candelabr|errat|ov|symposi|curricul|quor)a$", "${1}um"),
    ("(apheli|hyperbat|periheli|asyndet|noumen|phenomen|criteri|organ|prolegomen|hedr|automat)a$", "${1}on"),
    ("(alumn|alg|vertebr)ae$", "${1}a"),
    ("(cod|mur|sil|vert|ind)ices$", "${1}ex"),
    ("(matr|append)ices$", "${1}ix"),
    ("(pe)(rson|ople)$", "${1}rson"),
    ("(child)ren$", "$1"),
    ("(eau)x?$", "$1"),
    ("men$", "man"),
    // The rules of uncountable words.
    ("(([^aeiou]ese|deer|fish|measles|o[iu]s|pox|sheep)$)", "$1"),
];

const UNCOUNTABLE: &str = "adulthood advice agenda aid alcohol ammo anime athletics audio bison blood bream buffalo butter carp cash \
    chassis chess clothing cod commerce cooperation corps debris diabetes digestion elk energy equipment excretion expertise \
    flounder fun gallows garbage graffiti headquarters health herpes highjinks homework housework information jeans justice kudos \
    labour literature machinery mackerel mail media mews moose music news pike plankton pliers police pollution premises rain \
    research rice salmon scissors series sewage shambles shrimp species staff swine tennis traffic transportation trout tuna wealth \
    welfare whiting wildebeest wildlife you";

/// `Pluralizer.restoreCase`, for words of letters.
fn with_case_of(word: &str, result: &str) -> String {
    let is_upper = word.chars().next_back().is_some_and(char::is_uppercase);
    let mut old = word.chars();
    let mut same = true;
    result
        .chars()
        .map(|c| {
            let before = old.next().filter(|before| same && before.to_lowercase().eq(c.to_lowercase()));
            same = before.is_some();
            before.unwrap_or_else(|| if is_upper { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() })
        })
        .collect()
}

/// `StringUtil.unpluralize`: the singular of a word, none if it isn't known to be a plural.
pub(super) fn singular(word: &str) -> Option<String> {
    static RULES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let rules = RULES.get_or_init(|| {
        let rule = |(rule, by): &(&str, &'static str)| Some((Regex::new(&format!("(?i){rule}")).ok()?, *by));
        SINGULAR.iter().filter_map(rule).collect()
    });
    let lower = word.to_lowercase();
    if word.is_empty() || IRREGULAR.iter().any(|(one, _)| *one == lower) || UNCOUNTABLE.split(' ').any(|other| other == lower) {
        return Some(word.to_owned());
    }
    if let Some((one, _)) = IRREGULAR.iter().find(|(_, many)| *many == lower) {
        return Some(with_case_of(word, one));
    }
    let rule = rules.iter().rev().find(|(rule, _)| rule.is_match(word));
    let result = rule.map(|(rule, by)| with_case_of(word, &rule.replace(word, *by)));
    result.or_else(|| Some(word.strip_suffix("es").or(word.strip_suffix('s'))?.to_owned())).filter(|result| !result.is_empty())
}

pub(super) fn decapitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_lowercase().chain(chars).collect()).unwrap_or_default()
}

/// The words of a name, without what is between them.
pub(super) fn words(name: &str) -> Vec<String> {
    name_to_word_list(name).into_iter().filter(|word| word.starts_with(char::is_alphanumeric)).collect()
}

/// `NameUtil.getSuggestionsByName`: a name's words, then without the first, and so on.
fn endings(name: &str) -> Vec<String> {
    let words = words(name);
    let ending = |from: usize| {
        let first = words[from].to_lowercase();
        let first = if words[from].chars().all(char::is_uppercase) { first } else { decapitalized(&words[from]) };
        first + &words[from + 1..].concat()
    };
    (0..words.len()).filter(|from| !words[*from].starts_with(|c: char| c.is_ascii_digit())).map(ending).collect()
}

/// The names for a value of a type, as `suggestVariableNameByType` gives them.
fn by_type(sort: &str) -> Vec<String> {
    let bare = sort.split('<').next().unwrap_or_default().trim_end_matches(['[', ']', ' ']);
    let bare = bare.rsplit('.').next().unwrap_or_default();
    let is_list = sort.trim_end().ends_with("[]");
    let short = match bare {
        "int" | "Integer" => "i",
        "long" | "Long" => "l",
        "double" | "float" | "Double" | "Float" => "v",
        "byte" | "boolean" | "Byte" | "Boolean" => "b",
        "char" | "Character" => "c",
        "short" | "Short" => "i",
        "Object" => "o",
        "String" => "s",
        _ => "",
    };
    match short {
        "" => {
            let many = |name: String| if is_list { name.trim_end_matches('s').to_owned() + "s" } else { name };
            endings(bare).into_iter().map(many).collect()
        }
        "s" if !is_list => vec!["s".to_owned(), "string".to_owned()],
        short if is_list => vec![format!("{}s", decapitalized(bare)), short.to_owned() + "s"],
        short => vec![short.to_owned()],
    }
}

const KEYWORDS: &str = "abstract as assert async await boolean break byte case catch char class const continue crate def default defer del \
    do double dyn elif else enum except extends extern final finally float fn for from func function global go goto if impl implements \
    import in instanceof int interface is lambda let long loop map match mod move mut native new nil nonlocal not null or package pass \
    private protected pub public raise range ref return self short static struct super switch synchronized this throw throws trait \
    transient true try type union unsafe use using var void volatile where while with yield";

pub(super) fn is_free(name: &str, taken: &[String]) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_alphanumeric() || c == '_')
        && !KEYWORDS.split(' ').any(|word| word == name)
        && !taken.iter().any(|other| other == name)
}

/// What a collection's elements are called by its name, or by that of what gives it (`getUsers()`).
pub(super) fn element_name(collection: &str) -> Option<String> {
    let bare = collection.trim().trim_end_matches(|c: char| !(c.is_alphanumeric() || c == '_'));
    let start = bare.rfind(|c: char| !(c.is_alphanumeric() || c == '_')).map_or(0, |at| at + 1);
    let name = &bare[start..];
    let name = name.strip_prefix("get").filter(|rest| rest.starts_with(char::is_uppercase)).map_or(name.to_owned(), decapitalized);
    let one = if let Some(name) = name.strip_suffix("_list") { Some(name.to_owned()) } else { singular_of_last(&name) };
    one.filter(|one| *one != name && !one.is_empty())
}

/// The singular of a name's last word.
fn singular_of_last(name: &str) -> Option<String> {
    let last = name_to_word_list(name).pop().filter(|last| last.starts_with(char::is_alphabetic))?;
    let start = name.len() - last.len();
    Some(name[..start].to_owned() + &singular(&last)?)
}

/// What a value is called by what gives it (`suggestVariableNameByExpressionOnly`): `getUserName()` a user name, `users[0]` a user.
fn by_value(value: &str) -> Option<String> {
    let is_part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    // Calls can go over several lines.
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ").replace(" .", ".");
    let value = value.trim();
    // Without what is called with.
    let without_last = |value: &str, open: char, close: char| {
        let mut depth = 0;
        let start = value.char_indices().rev().find(|(_, c)| {
            depth += i32::from(*c == close) - i32::from(*c == open);
            depth == 0
        });
        start.map(|(start, _)| value[..start].trim_end().to_owned())
    };
    // A text that could be a name.
    if let Some(text) = value.strip_prefix(['"', '\'']).and_then(|text| text.strip_suffix(['"', '\''])) {
        return (text.chars().all(is_part) && !text.starts_with(|c: char| c.is_ascii_digit())).then(|| text.to_owned());
    }
    if value.ends_with(']') {
        return element_name(&without_last(value, '[', ']')?);
    }
    let is_call = value.ends_with(')');
    let called = if is_call { without_last(value, '(', ')')? } else { value.to_owned() };
    if called.starts_with("new ") || called.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let start = called.rfind(|c: char| !is_part(c)).map_or(0, |at| at + 1);
    let name = &called[start..];
    // Something with signs, or a macro.
    let is_path = called.chars().filter(|c| !is_part(*c)).all(|c| "()[].,:<>?\"'&* ".contains(c)) && !called.contains(" ");
    if name.is_empty() || !is_path {
        return None;
    }
    let words = name_to_word_list(name);
    let first = words.first()?.to_lowercase();
    let is_prefix = matches!(first.as_str(), "get" | "is" | "find" | "create" | "as" | "to");
    if is_prefix && words.len() == 1 {
        return None;
    }
    let rest = if is_prefix { name[first.len()..].trim_start_matches('_') } else { name };
    Some(decapitalized(rest))
}

/// `suggestVariableName` for a value: the names for it, the best first. Taken ones get a number.
pub(crate) fn of_value(value: &str, sort: Option<&str>, taken: &[String], is_snake: bool) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in by_value(value).into_iter().chain(sort.map(by_type).unwrap_or_default()) {
        let name = if is_snake { words(&name).join("_").to_lowercase() } else { name };
        let name = if taken.contains(&name) { numbered(&name, taken) } else { name };
        if is_free(&name, taken) && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// `suggestVariableName`: the names for something of a type that comes from a collection, the best first. Taken ones get a number.
pub(super) fn suggested(sort: Option<&str>, collection: Option<&str>, taken: &[String]) -> Vec<String> {
    let all: Vec<_> = collection.and_then(element_name).into_iter().chain(sort.map(by_type).unwrap_or_default()).collect();
    let mut names: Vec<String> = Vec::new();
    // One that is taken gets a number only if no other is left.
    for name in all.iter().filter(|name| is_free(name, taken)) {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    if names.is_empty() {
        let numbered = all.iter().filter(|name| taken.contains(name)).map(|name| numbered(name, taken));
        names.extend(numbered.filter(|name| is_free(name, taken)));
    }
    names
}

fn numbered(name: &str, taken: &[String]) -> String {
    (1..).map(|number| format!("{name}{number}")).find(|name| !taken.contains(name)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn singulars() {
        for (many, one) in [
            ("names", "name"),
            ("properties", "property"),
            ("children", "child"),
            ("boxes", "box"),
            ("data", "datum"),
            ("indices", "index"),
            ("people", "person"),
            ("Classes", "Class"),
            ("statuses", "status"),
            ("series", "series"),
            ("women", "woman"),
            ("leaves", "leaf"),
        ] {
            assert_eq!(singular(many).as_deref(), Some(one), "{many}");
        }
        assert_eq!(singular("num"), None);
        assert_eq!(element_name("userAccounts").as_deref(), Some("userAccount"));
        assert_eq!(element_name("a.b.getUsers()").as_deref(), Some("user"));
        assert_eq!(element_name("item_list").as_deref(), Some("item"));
        assert_eq!(element_name("c"), None);
    }

    #[test]
    fn names_of_values() {
        let names = |value: &str, sort: Option<&str>| of_value(value, sort, &["s".to_owned()], false).join(" ");
        assert_eq!(names("s.trim()", Some("String")), "trim s1 string");
        assert_eq!(names("s\n    .trim()", None), "trim");
        assert_eq!(names("many.get(0)", Some("Object")), "o");
        assert_eq!(names("user.getFullName(a, f(b))", None), "fullName");
        assert_eq!(names("users[0]", Some("User")), "user");
        assert_eq!(names("new Foo(1)", Some("Foo<String>")), "foo");
        assert_eq!(names("a + b", Some("int")), "i");
        assert_eq!(names("s", Some("String")), "s1 string");
        assert_eq!(names("12", None), "");
        assert_eq!(of_value("HttpServer::to_user_name(x)?.fullPath()", None, &[], true), ["full_path"]);
        assert_eq!(of_value("x.to_user_name()", None, &[], true), ["user_name"]);
    }

    /// What IntelliJ suggests for elements of an array called `data`.
    #[test]
    fn names_of_elements() {
        let names = |sort: &str| suggested(Some(sort), Some("data"), &[]).join(" ");
        assert_eq!(names("UserAccount"), "datum userAccount account");
        assert_eq!(names("String"), "datum s string");
        assert_eq!(names("int"), "datum i");
        assert_eq!(names("double"), "datum v");
        assert_eq!(names("boolean"), "datum b");
        assert_eq!(names("HTTPServerList"), "datum httpServerList serverList list");
        assert_eq!(names("UserAccount[]"), "datum userAccounts accounts");
        assert_eq!(suggested(Some("java.util.List<String>"), None, &[]), ["list"]);
        assert_eq!(suggested(Some("int"), None, &["i".into()]), ["i1"]);
    }
}
