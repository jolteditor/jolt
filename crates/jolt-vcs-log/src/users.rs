// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/UserFilterPopupComponent.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogUserFilterImpl.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/VcsLogUserResolver.kt
// - platform/vcs-impl/shared/src/com/intellij/vcs/log/util/VcsUserUtil.java

//! The people who made the commits, and which of them a name stands for.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::filters::ME;

/// A user as the log knows them (`VcsUser`): a name and an email in lower case.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct User {
    pub name: String,
    pub email: String,
}

impl User {
    pub fn new(name: &str, email: &str) -> Self {
        Self { name: name.to_owned(), email: email.to_lowercase() }
    }
}

/// `VcsUserUtil.getNameFromEmail`: the email's part before its `@`.
fn name_from_email(email: &str) -> Option<&str> {
    email.find('@').filter(|&at| at > 0).map(|at| &email[..at])
}

/// `VcsUserUtil.getUserName`: the name, or else the email's name part, or the email.
pub fn user_name(name: &str, email: &str) -> String {
    if !name.is_empty() {
        return name.to_owned();
    }
    name_from_email(email).unwrap_or(email).to_owned()
}

/// `VcsUserUtil.getFirstAndLastName`: a name of two words (`\w+`, ASCII) joined by one
/// punctuation or space character (`(\w+)[\p{Punct}\s](\w+)`).
pub fn first_and_last_name(name: &str) -> Option<(&str, &str)> {
    let word = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    name.char_indices().find_map(|(i, c)| {
        (c.is_ascii_punctuation() || c.is_whitespace()).then(|| (&name[..i], &name[i + c.len_utf8()..])).filter(|(a, b)| word(a) && word(b))
    })
}

/// `VcsUserUtil.PRINTABLE_ASCII_PATTERN`.
pub fn is_printable_ascii(text: &str) -> bool {
    text.chars().all(|c| (' '..='~').contains(&c))
}

/// `VcsUserUtil.nameToLowerCase`.
fn name_to_lower_case(name: &str) -> String {
    if is_printable_ascii(name) { name.to_lowercase() } else { name.to_owned() }
}

/// `VcsUserUtil.getNameInStandardForm`: "first last" in lower case for a two word name, else the
/// name in lower case when it is printable ASCII.
pub fn name_in_standard_form(name: &str) -> String {
    match first_and_last_name(name) {
        Some((first, last)) => format!("{} {}", first.to_lowercase(), last.to_lowercase()),
        None => name_to_lower_case(name),
    }
}

/// `VcsUserUtil.capitalizeName`.
fn capitalize_name(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if is_printable_ascii(name) => first.to_uppercase().chain(chars).collect(),
        _ => name.to_owned(),
    }
}

/// `UserFilterPopupComponent.collectUsers`: each user's short presentation, a two word name
/// capitalized, sorted and once.
pub fn user_names(users: &HashSet<User>) -> Vec<String> {
    let names: BTreeSet<String> = users
        .iter()
        .map(|user| {
            let short = user_name(&user.name, &user.email);
            match first_and_last_name(&short) {
                Some((first, last)) => format!("{} {}", capitalize_name(first), capitalize_name(last)),
                None => short,
            }
        })
        .collect();
    names.into_iter().collect()
}

/// `VcsLogUserResolverBase`: users by their names and their emails' name parts, in standard form.
pub struct UserResolver {
    by_name: HashMap<String, HashSet<User>>,
    by_email: HashMap<String, HashSet<User>>,
    current: Option<User>,
}

impl UserResolver {
    pub fn new(users: &HashSet<User>, current: Option<User>) -> Self {
        let mut by_name: HashMap<String, HashSet<User>> = HashMap::new();
        let mut by_email: HashMap<String, HashSet<User>> = HashMap::new();
        for user in users {
            if !user.name.is_empty() {
                by_name.entry(name_in_standard_form(&user.name)).or_default().insert(user.clone());
            }
            if let Some(part) = name_from_email(&user.email) {
                by_email.entry(name_in_standard_form(part)).or_default().insert(user.clone());
            }
        }
        Self { by_name, by_email, current }
    }

    /// `resolveUserName`.
    fn resolve(&self, name: &str) -> HashSet<User> {
        let standard = name_in_standard_form(name);
        let mut users = self.by_name.get(&standard).cloned().unwrap_or_default();
        users.extend(self.by_email.get(&standard).cloned().unwrap_or_default());
        users
    }

    /// The users the current user resolves to.
    pub fn current_users(&self) -> HashSet<User> {
        self.resolve_current()
    }

    /// `resolveCurrentUser`: the users with the current user's name, and those sharing their
    /// emails found by the email's name part.
    fn resolve_current(&self) -> HashSet<User> {
        let Some(current) = &self.current else { return HashSet::new() };
        let mut users = self.resolve(&current.name);
        let Some(part) = name_from_email(&current.email) else { return users };
        let emails: HashSet<String> = users.iter().map(|user| user.email.to_lowercase()).collect();
        let by_email: Vec<User> = self.resolve(part).into_iter().filter(|user| emails.contains(&user.email.to_lowercase())).collect();
        users.extend(by_email);
        users
    }

    /// `VcsLogUserFilterImpl.matches`: whether a commit's author is one of the users a value resolves
    /// to; a name that resolves to none matches an author of that name, or whose email starts
    /// with it and an `@`.
    pub fn matching(&self, values: &[String]) -> impl Fn(&User) -> bool + use<> {
        let mut users = HashSet::new();
        let mut names = Vec::new();
        for value in values {
            let of_value = if value == ME { self.resolve_current() } else { self.resolve(value) };
            if of_value.is_empty() && value != ME {
                names.push(name_to_lower_case(value));
            }
            users.extend(of_value);
        }
        move |author| {
            let is_named = |name: &String| {
                name_to_lower_case(&author.name) == *name
                    || author.email.strip_prefix(name.as_str()).is_some_and(|rest| rest.starts_with('@'))
            };
            users.contains(author) || names.iter().any(is_named)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn users_resolve_by_name_and_email() {
        let (jane, bob) = (User::new("Jane Doe", "jane@example.com"), User::new("bob", "Bob@x.org"));
        let users = HashSet::from([jane.clone(), bob.clone()]);
        let resolver = UserResolver::new(&users, Some(User::new("jane.doe", "jane@example.com")));
        let matches = |value: &str, user: &User| resolver.matching(&[value.to_owned()])(user);
        assert!(matches("jane doe", &jane));
        assert!(matches(ME, &jane));
        assert!(!matches(ME, &bob));
        assert!(matches("Bob", &bob));
        let unknown = User::new("Ann", "ann.b@x.org");
        assert!(matches("ann", &unknown) && matches("ann.b", &unknown) && !matches("ann.", &unknown));
    }

    #[test]
    fn users_are_offered_by_name() {
        let users =
            HashSet::from([User::new("Jane Doe", "jane@example.com"), User::new("jane.doe", "j@x.org"), User::new("bob", "Bob@x.org")]);
        assert_eq!(user_names(&users), vec!["Jane Doe".to_owned(), "bob".to_owned()]);
    }
}
