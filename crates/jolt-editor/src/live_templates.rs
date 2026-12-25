// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/TemplateSettings.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/TemplateManagerImpl.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/ListTemplatesHandler.java
// - platform/analysis-impl/src/com/intellij/codeInsight/template/impl/TemplateBase.java

//! Live templates: texts with places to fill in, each inserted by typing its abbreviation. The bundled ones and the user's
//! changes to them are in IntelliJ's own file format.

mod contexts;
mod expansion;
mod macros;
mod names;

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::OnceLock;

use gpui::{App, Global};
use jolt_ui::lookup_popup::LookupAction;
use jolt_ui::popup_menu::ActionTexts;

use crate::Document;
use crate::statement_moving::PARSE_BUDGET;

pub use contexts::{ContextType, EVERYWHERE, context_types, language_of};
pub(crate) use contexts::{applicable, applicable_around};
pub(crate) use expansion::with_full_names;
pub(crate) use expansion::{Current, Expanded, Fill, Rules, Spot, expand};
pub use macros::macro_names;
pub(crate) use macros::{Expression, Surroundings};
pub(crate) use names::of_value;

/// The bundled groups, IntelliJ's first.
const BUNDLED: [&str; 11] = [
    include_str!("../live-templates/Java.xml"),
    include_str!("../live-templates/Python.xml"),
    include_str!("../live-templates/html_xml.xml"),
    include_str!("../live-templates/zen_html.xml"),
    include_str!("../live-templates/ShellScript.xml"),
    include_str!("../live-templates/ShellScriptArray.xml"),
    include_str!("../live-templates/Rust.xml"),
    include_str!("../live-templates/Go.xml"),
    include_str!("../live-templates/JavaScript.xml"),
    include_str!("../live-templates/C.xml"),
    include_str!("../live-templates/CSharp.xml"),
];

/// The variables that a text can have without declaring them.
pub(crate) const END: &str = "END";
pub(crate) const SELECTION: &str = "SELECTION";
pub(crate) const SELECTION_START: &str = "SELECTION_START";
pub(crate) const SELECTION_END: &str = "SELECTION_END";
pub(crate) const ARGUMENT: &str = "ARG";

/// The key that expands a template.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExpandKey {
    /// What the settings say for all.
    #[default]
    Default,
    Space,
    Tab,
    Enter,
    /// The shortcut of the Expand Live Template action.
    Custom,
    None,
}

impl ExpandKey {
    fn name(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Space => Some("SPACE"),
            Self::Tab => Some("TAB"),
            Self::Enter => Some("ENTER"),
            Self::Custom => Some("CUSTOM"),
            Self::None => Some("NONE"),
        }
    }

    pub fn from_name(name: Option<&str>) -> Self {
        let all = [Self::Space, Self::Tab, Self::Enter, Self::Custom, Self::None];
        all.into_iter().find(|key| key.name() == name).unwrap_or_default()
    }

    /// The name it is stored under.
    pub fn stored(self) -> &'static str {
        self.name().unwrap_or("TAB")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateVariable {
    pub name: String,
    pub expression: String,
    pub default: String,
    pub always_stops: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveTemplate {
    pub key: String,
    pub group: String,
    pub text: String,
    pub description: String,
    pub expands_with: ExpandKey,
    /// `isToReformat`, here its lines are indented by what they are in.
    pub reformats: bool,
    /// `isToShortenLongNames`.
    pub shortens_names: bool,
    /// `USE_STATIC_IMPORT_IF_POSSIBLE`.
    pub static_import: bool,
    pub is_off: bool,
    pub variables: Vec<TemplateVariable>,
    /// Where it applies and where not, by the context's ID. One that isn't here is as the one it belongs to.
    pub contexts: BTreeMap<String, bool>,
}

/// A piece of a template's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Piece<'a> {
    Text(&'a str),
    Variable(&'a str),
}

/// `TemplateTextLexer`: `$NAME$` is a variable and `$$` a dollar sign.
pub(crate) fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut found = Vec::new();
    let (mut rest, mut from) = (text, 0);
    while let Some(at) = rest[from..].find('$').map(|at| from + at) {
        let after = &rest[at + 1..];
        let name = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|end| after[*end..].starts_with('$'));
        let Some(name) = name else {
            from = at + 1;
            continue;
        };
        if at > 0 {
            found.push(Piece::Text(&rest[..at]));
        }
        found.push(if name == 0 { Piece::Text("$") } else { Piece::Variable(&after[..name]) });
        (rest, from) = (&after[name + 1..], 0);
    }
    if !rest.is_empty() {
        found.push(Piece::Text(rest));
    }
    found
}

/// The variables of a text that it can define, in order.
pub fn variable_names(text: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for piece in pieces(text) {
        if let Piece::Variable(name) = piece
            && ![END, SELECTION, SELECTION_START, SELECTION_END, ARGUMENT].contains(&name)
            && !names.iter().any(|known| known == name)
        {
            names.push(name.to_owned());
        }
    }
    names
}

/// `TemplateImplUtil.isValidVariableName`.
pub fn is_variable_name(name: &str) -> bool {
    pieces(&format!("${name}$")) == [Piece::Variable(name)]
}

impl LiveTemplate {
    pub fn new(group: &str, key: &str, text: &str, description: &str) -> Self {
        Self {
            key: key.into(),
            group: group.into(),
            text: text.into(),
            description: description.into(),
            expands_with: ExpandKey::Default,
            reformats: false,
            shortens_names: true,
            static_import: false,
            is_off: false,
            variables: Vec::new(),
            contexts: BTreeMap::new(),
        }
    }

    /// `isEnabled` in a context.
    pub fn is_enabled(&self, context: &str) -> bool {
        self.contexts.get(context).copied().unwrap_or_else(|| contexts::base_of(context).is_some_and(|base| self.is_enabled(base)))
    }

    /// `makeInheritanceExplicit`: contexts that are off because the one they belong to is stay off when that one is turned on.
    fn make_explicit(&mut self) {
        let is_off_by_base = |id: &str| {
            let mut around = contexts::base_of(id);
            while let Some(base) = around {
                if let Some(state) = self.contexts.get(base) {
                    return !state;
                }
                around = contexts::base_of(base);
            }
            false
        };
        let off: Vec<_> =
            context_types().iter().map(|context| context.id).filter(|id| !self.contexts.contains_key(*id) && is_off_by_base(id)).collect();
        self.contexts.extend(off.into_iter().map(|id| (id.to_owned(), false)));
    }

    /// Whether its text has a place for what is selected.
    pub fn takes_selection(&self) -> bool {
        self.uses(SELECTION)
            || self.variables.iter().any(|variable| {
                [&variable.expression, &variable.default].into_iter().any(|expression| Expression::parse(expression).uses(SELECTION))
            })
    }

    fn uses(&self, name: &str) -> bool {
        pieces(&self.text).contains(&Piece::Variable(name))
    }

    /// Changes its text, its variables following (`updateVariablesByTemplateText`): those that are still there keep what they
    /// have, in the order they had.
    pub fn set_text(&mut self, text: String) {
        self.text = text;
        let names = variable_names(&self.text);
        let mut kept = self.variables.iter().filter(|variable| names.contains(&variable.name)).cloned();
        let bare =
            |name: &String| TemplateVariable { name: name.clone(), expression: String::new(), default: String::new(), always_stops: true };
        let variables = names.iter().map(|name| {
            let was_there = self.variables.iter().any(|variable| variable.name == *name);
            was_there.then(|| kept.next()).flatten().unwrap_or_else(|| bare(name))
        });
        self.variables = variables.collect();
    }

    /// `TemplateContext.setEnabled`.
    pub fn set_enabled(&mut self, context: &str, enabled: bool) {
        self.contexts.insert(context.to_owned(), enabled);
    }

    /// As it is put on the clipboard: without the contexts that the bundled template has too.
    pub fn copied(&self) -> String {
        write_template(self, LiveTemplates::bundled_of(self))
    }

    /// The templates in a copied text, for `group`.
    pub fn pasted(text: &str, group: &str) -> Vec<Self> {
        parse_group(&format!("<templateSet group=\"{}\">{text}</templateSet>", escaped(group)))
    }

    /// `templatesDiffer`, the other way round.
    pub fn is_same_as(&self, other: &Self) -> bool {
        let contexts = |template: &Self| context_types().iter().map(|context| template.is_enabled(context.id)).collect::<Vec<_>>();
        let bare = |template: &Self| Self { contexts: BTreeMap::new(), ..template.clone() };
        bare(self) == bare(other) && contexts(self) == contexts(other)
    }
}

#[derive(Clone, Debug)]
pub struct LiveTemplates {
    /// In order of their groups and keys.
    pub all: Vec<LiveTemplate>,
    pub expands_with: ExpandKey,
}

impl Global for LiveTemplates {}

impl Default for LiveTemplates {
    fn default() -> Self {
        Self { all: Self::bundled().to_vec(), expands_with: ExpandKey::Tab }
    }
}

pub fn parse_group(xml: &str) -> Vec<LiveTemplate> {
    let Ok(document) = roxmltree::Document::parse(xml) else { return Vec::new() };
    let set = document.root_element();
    if set.tag_name().name() != "templateSet" {
        return Vec::new();
    }
    let group = set.attribute("group").unwrap_or("user");
    let named = |node: roxmltree::Node, name: &str| node.tag_name().name() == name;
    let read = |node: roxmltree::Node| {
        let text = |name: &str| node.attribute(name).unwrap_or_default().replace("\r\n", "\n");
        let flag = |name: &str| node.attribute(name) == Some("true");
        let variables = node.children().filter(|child| named(*child, "variable")).map(|child| {
            let text = |name: &str| child.attribute(name).unwrap_or_default().to_owned();
            TemplateVariable {
                name: text("name"),
                expression: text("expression"),
                default: text("defaultValue"),
                always_stops: child.attribute("alwaysStopAt") == Some("true"),
            }
        });
        let contexts = node.children().find(|child| named(*child, "context"));
        let options = contexts.into_iter().flat_map(|context| context.children()).filter(|child| named(*child, "option"));
        let contexts = options.filter_map(|option| Some((option.attribute("name")?.to_owned(), option.attribute("value")? == "true")));
        let mut template = LiveTemplate {
            key: text("name"),
            group: group.into(),
            text: text("value"),
            description: text("description"),
            expands_with: ExpandKey::from_name(node.attribute("shortcut")),
            reformats: flag("toReformat"),
            shortens_names: flag("toShortenFQNames"),
            static_import: flag("useStaticImport"),
            is_off: flag("deactivated"),
            variables: variables.collect(),
            contexts: contexts.collect(),
        };
        template.make_explicit();
        template
    };
    set.children().filter(|child| named(*child, "template")).map(read).filter(|template| !template.key.is_empty()).collect()
}

/// An attribute's value.
fn escaped(text: &str) -> String {
    let mut escaped = String::new();
    for char in text.chars() {
        match char {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\n' => escaped.push_str("&#10;"),
            '\t' => escaped.push_str("&#9;"),
            '\r' => escaped.push_str("&#13;"),
            char => escaped.push(char),
        }
    }
    escaped
}

/// `serializeTemplate`; of the contexts only those that differ from the bundled template's.
fn write_template(template: &LiveTemplate, bundled: Option<&LiveTemplate>) -> String {
    let flag = |value: bool| if value { "true" } else { "false" };
    let element = |name: &str, attributes: &[(&str, &str)]| {
        let attributes = attributes.iter().map(|(name, value)| format!(" {name}=\"{}\"", escaped(value)));
        format!("<{name}{}", attributes.collect::<String>())
    };
    let mut attributes = vec![("name", template.key.as_str()), ("value", &template.text)];
    attributes.extend(template.expands_with.name().map(|name| ("shortcut", name)));
    attributes.extend([
        ("description", template.description.as_str()),
        ("toReformat", flag(template.reformats)),
        ("toShortenFQNames", flag(template.shortens_names)),
    ]);
    attributes.extend(template.static_import.then_some(("useStaticImport", "true")));
    attributes.extend(template.is_off.then_some(("deactivated", "true")));
    let mut written = format!("  {}>\n", element("template", &attributes));
    for variable in &template.variables {
        let attributes = [
            ("name", variable.name.as_str()),
            ("expression", &variable.expression),
            ("defaultValue", &variable.default),
            ("alwaysStopAt", flag(variable.always_stops)),
        ];
        written += &format!("    {} />\n", element("variable", &attributes));
    }
    // `TemplateContext.isValueChanged`: from the bundled template's own state, or from the context it belongs to.
    let is_changed = |id: &str, state: bool| match bundled.and_then(|bundled| bundled.contexts.get(id)) {
        Some(bundled) => *bundled != state,
        None => state != contexts::base_of(id).is_some_and(|base| template.is_enabled(base)),
    };
    let known = |id: &str| context_types().iter().any(|context| context.id == id);
    let own = template.contexts.iter().filter(|(id, state)| !known(id) || is_changed(id, **state));
    let options: String =
        own.map(|(id, state)| format!("      {} />\n", element("option", &[("name", id), ("value", flag(*state))]))).collect();
    if !options.is_empty() {
        written += &format!("    <context>\n{options}    </context>\n");
    }
    written + "  </template>\n"
}

/// A template that can be expanded where the caret is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Typed<'a> {
    pub template: &'a LiveTemplate,
    /// The key with its argument, as characters of the text.
    pub range: Range<usize>,
    pub argument: Option<String>,
}

/// `Character.isJavaIdentifierPart`.
fn is_part(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

impl LiveTemplates {
    pub fn get(cx: &App) -> &Self {
        static DEFAULT: OnceLock<LiveTemplates> = OnceLock::new();
        cx.try_global::<Self>().unwrap_or_else(|| DEFAULT.get_or_init(Self::default))
    }

    /// `LiveTemplateLookupActionProvider.fillActions`: to edit it in the settings, and to turn it off.
    pub fn actions(template: &LiveTemplate, cx: &App) -> [LookupAction; 2] {
        let action = |key: &str, of: &[&str], icon: &str| LookupAction {
            text: ActionTexts::message("messages.CodeInsightBundle", key, of, cx).unwrap_or_default(),
            icon: jolt_icons::action_icon(icon).unwrap_or_default().into(),
        };
        [
            action("action.text.edit.live.template.settings", &[], "AllIcons.Actions.Edit"),
            action("action.text.disable.live.template", &[&template.key], "AllIcons.Actions.Cancel"),
        ]
    }

    /// `setDeactivated`.
    pub fn turn_off(template: &LiveTemplate, cx: &mut App) {
        let mut templates = Self::get(cx).clone();
        let same = |other: &&mut LiveTemplate| other.key == template.key && other.group == template.group;
        if let Some(template) = templates.all.iter_mut().find(same) {
            template.is_off = true;
            cx.set_global(templates);
        }
    }

    /// The templates as they come with Jolt.
    pub fn bundled() -> &'static [LiveTemplate] {
        static BUNDLED_TEMPLATES: OnceLock<Vec<LiveTemplate>> = OnceLock::new();
        BUNDLED_TEMPLATES.get_or_init(|| BUNDLED.iter().flat_map(|xml| parse_group(xml)).collect())
    }

    /// The bundled template that one has changed, or is.
    pub fn bundled_of(template: &LiveTemplate) -> Option<&'static LiveTemplate> {
        Self::bundled().iter().find(|other| other.key == template.key && other.group == template.group)
    }

    /// Whether a template isn't as it came with Jolt.
    pub fn is_changed(template: &LiveTemplate) -> bool {
        Self::bundled_of(template).is_none_or(|bundled| !bundled.is_same_as(template))
    }

    /// The bundled templates with the user's files, and without those that are deleted.
    pub fn from_stored(files: &[String], deleted: &[(String, String)], expands_with: ExpandKey) -> Self {
        let is_deleted = |template: &&LiveTemplate| !deleted.iter().any(|(group, key)| *group == template.group && *key == template.key);
        let mut all: Vec<_> = Self::bundled().iter().filter(is_deleted).cloned().collect();
        for mut template in files.iter().flat_map(|xml| parse_group(xml)) {
            if let Some(bundled) = Self::bundled_of(&template) {
                let mut contexts = bundled.contexts.clone();
                contexts.append(&mut template.contexts);
                template.contexts = contexts;
            }
            match all.iter_mut().find(|other| other.key == template.key && other.group == template.group) {
                Some(other) => *other = template,
                None => all.push(template),
            }
        }
        Self { all, expands_with }
    }

    /// The files of the groups that the user changed, by the group's name, and the bundled templates that are deleted.
    pub fn stored(&self) -> (Vec<(String, String)>, Vec<(String, String)>) {
        let mut files: Vec<(String, String)> = Vec::new();
        for template in self.all.iter().filter(|template| Self::is_changed(template)) {
            let written = write_template(template, Self::bundled_of(template));
            match files.iter_mut().find(|(group, _)| *group == template.group) {
                Some((_, file)) => *file += &written,
                None => files.push((template.group.clone(), written)),
            }
        }
        for (group, file) in &mut files {
            *file = format!("<templateSet group=\"{}\">\n{file}</templateSet>\n", escaped(group));
        }
        let is_there = |bundled: &&LiveTemplate| self.all.iter().any(|other| other.key == bundled.key && other.group == bundled.group);
        let deleted = Self::bundled().iter().filter(|bundled| !is_there(bundled));
        (files, deleted.map(|template| (template.group.clone(), template.key.clone())).collect())
    }

    /// The key that expands a template.
    pub fn key_of(&self, template: &LiveTemplate) -> ExpandKey {
        if template.expands_with == ExpandKey::Default { self.expands_with } else { template.expands_with }
    }

    /// `findMatchingTemplates` with `collectMatchingCandidates`: the templates whose key ends the text, from the longest.
    fn keyed(&self, text: &[char], key: ExpandKey, has_argument: bool) -> Vec<(&LiveTemplate, usize)> {
        let longest = self.all.iter().map(|template| template.key.chars().count()).max().unwrap_or(0);
        for length in (1..=longest.min(text.len())).rev() {
            let start = text.len() - length;
            if (text[start].is_alphabetic() || matches!(text[start], '_' | '$')) && start > 0 && is_part(text[start - 1]) {
                continue;
            }
            let typed: String = text[start..].iter().collect();
            let matches = |template: &&LiveTemplate| {
                template.key == typed && !template.is_off && self.key_of(template) == key && (!has_argument || template.uses(ARGUMENT))
            };
            let found: Vec<_> = self.all.iter().filter(matches).map(|template| (template, start)).collect();
            if !found.is_empty() {
                return found;
            }
        }
        Vec::new()
    }

    /// The templates to expand for a key typed at the end of `text`, which apply by `applies` where they start.
    pub(crate) fn typed(&self, text: &[char], key: ExpandKey, applies: impl Fn(&LiveTemplate, usize) -> bool) -> Vec<Typed<'_>> {
        let mut found: Vec<Typed> = Vec::new();
        for (template, start) in self.keyed(text, key, false) {
            if applies(template, start) {
                found.push(Typed { template, range: start..text.len(), argument: None });
            }
        }
        // `passArgumentBack`: a word after the key, which a blank can separate.
        let argument = text.len() - text.iter().rev().take_while(|c| is_part(**c)).count();
        let gap = argument >= 2 && text[argument - 1] == ' ' && is_part(text[argument - 2]);
        let end = if gap { argument - 1 } else { argument };
        for (template, start) in self.keyed(&text[..end], key, true) {
            if applies(template, start) {
                found.push(Typed { template, range: start..text.len(), argument: Some(text[argument..].iter().collect()) });
            }
        }
        found
    }

    /// `filterTemplatesByPrefix`: of these templates those whose key's start ends the text, with how much of it does. Sorted.
    pub(crate) fn begun<'a>(text: &[char], templates: Vec<&'a LiveTemplate>, in_descriptions: bool) -> Vec<(&'a LiveTemplate, usize)> {
        let word: String = {
            let length = text.iter().rev().take_while(|c| is_part(**c)).count();
            text[text.len() - length..].iter().collect()
        };
        let described = |template: &LiveTemplate| {
            let is_start = |at: usize| {
                template.description[..at].chars().next_back().is_none_or(|before| !(before.is_alphanumeric() || before == '_'))
            };
            in_descriptions && !word.is_empty() && template.description.match_indices(&word).any(|(at, _)| is_start(at))
        };
        let begun = |template: &'a LiveTemplate| {
            let key: Vec<char> = template.key.chars().collect();
            let is_typed = |length: usize| {
                let start = text.len() - length;
                (start == 0 || !is_part(text[start - 1])) && text[start..] == key[..length]
            };
            let typed = (1..=key.len().min(text.len())).rev().find(|length| is_typed(*length));
            typed.or_else(|| described(template).then(|| word.chars().count())).map(|typed| (template, typed))
        };
        let mut found: Vec<_> = templates.into_iter().filter_map(begun).collect();
        found.sort_by_key(|(template, _)| sort_key(template));
        found
    }

    /// The templates that apply in one of these contexts.
    pub(crate) fn applying<'a>(&'a self, contexts: &[&str], takes_selection: bool) -> Vec<&'a LiveTemplate> {
        let applies = |template: &&LiveTemplate| {
            !template.is_off && (!takes_selection || template.takes_selection()) && contexts.iter().any(|id| template.is_enabled(id))
        };
        self.all.iter().filter(applies).collect()
    }
}

/// What is around a template that goes in place of a range, looked at without the text of it.
pub(crate) fn around(doc: &Document, range: Range<usize>) -> Surroundings {
    let mut probed = doc.clone();
    if let Some(probe) = doc.syntax().map(|syntax| syntax.probe(true)) {
        probed.replace(range.start, range.end, &probe);
        probed.parse(Some(PARSE_BUDGET));
    }
    Surroundings::new(&probed, range.start)
}

/// `TemplateListPanel.TEMPLATE_COMPARATOR`.
pub fn sort_key(template: &LiveTemplate) -> (String, String, String, String) {
    (template.key.to_lowercase(), template.key.clone(), template.group.to_lowercase(), template.group.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text() {
        let show = |text| {
            pieces(text)
                .iter()
                .map(|piece| match piece {
                    Piece::Text(text) => format!("'{text}'"),
                    Piece::Variable(name) => format!("<{name}>"),
                })
                .collect::<String>()
        };
        assert_eq!(show("for ($A$ : $B_1$) $$5 $ $C"), "'for ('<A>' : '<B_1>') ''$''5 $ $C'");
        assert_eq!(show("$END$"), "<END>");
        assert_eq!(show("a $b c$ d$E$"), "'a $b c$ d'<E>");
    }

    #[test]
    fn variables_follow_the_text() {
        let mut template = LiveTemplate::new("user", "a", "", "");
        let shown = |template: &LiveTemplate| {
            template.variables.iter().map(|variable| format!("{}={} ", variable.name, variable.default)).collect::<String>()
        };
        template.set_text("$A$ $B$ $END$ $A$ $SELECTION$".into());
        assert_eq!(shown(&template), "A= B= ");
        template.variables[0].default = "1".into();
        template.variables[1].default = "2".into();
        // The dialog's order stays.
        template.variables.swap(0, 1);
        template.set_text("$A$ $B$ $C$".into());
        assert_eq!(shown(&template), "B=2 A=1 C= ");
        template.set_text("$C$ $A$".into());
        assert_eq!(shown(&template), "A=1 C= ");
        assert!(is_variable_name("A_1") && !is_variable_name("a b") && !is_variable_name(""));
    }

    #[test]
    fn copies_can_be_pasted() {
        let mut template = LiveTemplate::new("user", "a", "<\"$A$\">\n", "it's");
        template.set_text(template.text.clone());
        template.set_enabled("JAVA_CODE", true);
        let pasted = LiveTemplate::pasted(&template.copied(), "A & B");
        assert_eq!(pasted.len(), 1);
        assert_eq!(pasted[0], LiveTemplate { group: "A & B".into(), contexts: pasted[0].contexts.clone(), ..template.clone() });
        assert!(pasted[0].is_enabled("JAVA_STATEMENT") && !pasted[0].is_enabled("RUST"));
    }

    #[test]
    fn macros_go_with_the_contexts() {
        let has = |contexts: &[&str], name: &str| macro_names(contexts).iter().any(|macro_| macro_.starts_with(name));
        assert!(has(&["RUST_STATEMENT"], "className(") && !has(&["HTML"], "className("));
        assert!(has(&["Python_Class"], "pyClassName(") && !has(&["JAVA_CODE"], "pyClassName("));
        assert!(has(&["HTML"], "date(") && has(&[], "className("));
    }

    #[test]
    fn bundled_ones_are_read() {
        let all = LiveTemplates::bundled();
        for template in all {
            assert!(!template.description.is_empty() || template.group == "Zen HTML", "{} has no description", template.key);
            let contexts: Vec<_> = context_types().iter().filter(|context| template.is_enabled(context.id)).collect();
            assert!(!contexts.is_empty(), "{} of {} applies nowhere", template.key, template.group);
            for piece in pieces(&template.text) {
                if let Piece::Variable(name) = piece {
                    let known = [END, SELECTION, SELECTION_START, SELECTION_END, ARGUMENT].contains(&name);
                    assert!(known || template.variables.iter().any(|variable| variable.name == name), "{name} in {}", template.key);
                }
            }
            for variable in &template.variables {
                Expression::parse(&variable.expression).unknown_macro().map(|name| panic!("{name} in {}", template.key));
            }
        }
        let twice = all
            .iter()
            .enumerate()
            .find(|(index, one)| all[..*index].iter().any(|other| (&one.group, &one.key) == (&other.group, &other.key)));
        assert_eq!(twice, None);
    }

    #[test]
    fn what_changed_is_stored() {
        let mut templates = LiveTemplates::default();
        assert_eq!(templates.stored(), (Vec::new(), Vec::new()));
        templates.all.retain(|template| template.key != "psvm");
        let sout = templates.all.iter_mut().find(|template| template.key == "sout").unwrap();
        sout.text = "print(\"<$END$>\");\n".into();
        sout.contexts.insert("JAVA_EXPRESSION".into(), true);
        sout.is_off = true;
        let mut own = LiveTemplate::new("user", "a&b", "\t$A$", "\"Own\"");
        own.variables.push(TemplateVariable {
            name: "A".into(),
            expression: "date(\"y\")".into(),
            default: String::new(),
            always_stops: true,
        });
        own.contexts.insert("OTHER".into(), true);
        templates.all.push(own);
        let (files, deleted) = templates.stored();
        assert_eq!(deleted, [("Java".to_owned(), "psvm".to_owned())]);
        assert_eq!(files.iter().map(|(group, _)| group.as_str()).collect::<Vec<_>>(), ["Java", "user"]);
        assert!(
            files[0].1.contains("<context>\n      <option name=\"JAVA_EXPRESSION\" value=\"true\" />\n    </context>"),
            "{}",
            files[0].1
        );
        let files: Vec<_> = files.into_iter().map(|(_, file)| file).collect();
        let again = LiveTemplates::from_stored(&files, &deleted, ExpandKey::Enter);
        assert_eq!(again.all.len(), templates.all.len());
        for (one, other) in again.all.iter().zip(&templates.all) {
            assert!(one.is_same_as(other), "{one:?} {other:?}");
        }
    }

    #[test]
    fn what_is_typed() {
        let templates = LiveTemplates::default();
        let typed = |text: &str| {
            let text: Vec<char> = text.chars().collect();
            let found = templates.typed(&text, ExpandKey::Tab, |template, _| template.group == "Java");
            found.into_iter().map(|typed| (typed.template.key.as_str(), typed.range)).collect::<Vec<_>>()
        };
        assert_eq!(typed("a.sout"), [("sout", 2..6)]);
        assert_eq!(typed("asout"), []);
        assert_eq!(typed("sou"), []);
        assert_eq!(typed("} else-if"), [("else-if", 2..9)]);
        let begun = |text: &str, described| {
            let text: Vec<char> = text.chars().collect();
            let java = templates.applying(&["JAVA_STATEMENT"], false);
            LiveTemplates::begun(&text, java, described)
                .into_iter()
                .map(|(template, typed)| (template.key.as_str(), typed))
                .collect::<Vec<_>>()
        };
        assert_eq!(begun("  ite", false), [("itar", 0); 0].into_iter().chain([("iten", 3), ("iter", 3)]).collect::<Vec<_>>());
        assert_eq!(begun("  soutx", false), []);
        assert_eq!(begun("Enum", true), [("iten", 4)]);
    }
}
