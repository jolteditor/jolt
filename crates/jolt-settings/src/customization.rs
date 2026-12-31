// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/ui/customization/CustomActionsSchema.kt.

//! The user's changes to toolbars, which are saved among the settings.

use std::rc::Rc;

use gpui::{App, Global, SharedString};
use jolt_actions::ActionSystem;
use jolt_actions::customization::{ActionUrl, Change, Component, CustomActionsSchema};
use jolt_util::machine_path::MachinePath;
use serde_json::{Map, Value, json};

use crate::AppProperties;

const KEY: &str = "customization";

/// `CustomActionsSchema.getInstance`. Whoever shows a toolbar observes it.
#[derive(Clone, Default)]
pub struct Customization(Rc<CustomActionsSchema>);

impl Global for Customization {}

impl Customization {
    /// Reads the saved changes.
    pub fn load(cx: &mut App) {
        let saved = AppProperties::get(KEY).map(|saved| from_json(&saved)).unwrap_or_default();
        cx.set_global(Self(Rc::new(saved)));
    }

    pub fn schema(cx: &App) -> Rc<CustomActionsSchema> {
        cx.try_global::<Self>().map(|own| own.0.clone()).unwrap_or_default()
    }

    /// Saves other changes, and shows them everywhere.
    pub fn set(schema: CustomActionsSchema, cx: &mut App) {
        AppProperties::set(KEY, to_json(&schema));
        cx.set_global(Self(Rc::new(schema)));
    }
}

/// The path of the icon that `id` has with the changes `schema`: the one chosen for it, else its own.
pub fn action_icon(id: &str, schema: &CustomActionsSchema, system: &ActionSystem) -> Option<SharedString> {
    let own = || own_icon(id, system).map(SharedString::from);
    match schema.icon(id) {
        Some(reference) => icon_by_reference(reference, system).or_else(own),
        None => own(),
    }
}

/// The icon that an action is declared with (`getOriginalIconFrom`).
pub(crate) fn own_icon(id: &str, system: &ActionSystem) -> Option<&'static str> {
    system.registry.get(id)?.icon.as_deref().and_then(jolt_icons::action_icon)
}

/// `getIconForPath`: another action's icon, one of Jolt's or a file of the user's.
pub(crate) fn icon_by_reference(reference: &str, system: &ActionSystem) -> Option<SharedString> {
    if let Some(icon) = own_icon(reference, system) {
        return Some(icon.into());
    }
    let is_file = MachinePath::new(reference).is_absolute();
    let is_icon = if is_file { jolt_ui::user_icon::check(reference).is_ok() } else { jolt_icons::load(reference, false).is_some() };
    is_icon.then(|| reference.to_owned().into())
}

fn to_json(schema: &CustomActionsSchema) -> Value {
    let actions: Vec<Value> = schema.actions().iter().map(url_to_json).collect();
    json!({ "actions": actions, "icons": schema.icons() })
}

fn from_json(saved: &Value) -> CustomActionsSchema {
    let actions = saved["actions"].as_array().into_iter().flatten().filter_map(url_from_json).collect();
    let icons = saved["icons"].as_object().into_iter().flatten();
    let icons = icons.filter_map(|(id, reference)| Some((id.clone(), reference.as_str()?.to_owned()))).collect();
    CustomActionsSchema::new(actions, icons)
}

fn url_to_json(url: &ActionUrl) -> Value {
    let component = match &url.component {
        Component::Separator => json!({ "separator": true }),
        Component::Action(id) => json!({ "action": id }),
        Component::Group { id, name, popup } => json!({ "group": id, "name": name, "popup": popup }),
    };
    let mut saved = component.as_object().cloned().unwrap_or_else(Map::new);
    saved.insert("path".to_owned(), json!(url.path));
    saved.insert("position".to_owned(), json!(url.position));
    let (change, from) = match url.change {
        Change::Added => ("added", None),
        Change::Deleted => ("deleted", None),
        Change::Moved(from) => ("moved", Some(from)),
    };
    saved.insert("change".to_owned(), change.into());
    if let Some(from) = from {
        saved.insert("from".to_owned(), json!(from));
    }
    saved.into()
}

fn url_from_json(saved: &Value) -> Option<ActionUrl> {
    let text = |key: &str| saved[key].as_str().map(str::to_owned);
    let place = |key: &str| saved[key].as_u64().and_then(|place| usize::try_from(place).ok());
    let component = if let Some(id) = text("action") {
        Component::Action(id)
    } else if let Some(id) = text("group") {
        Component::Group { id, name: text("name")?, popup: saved["popup"].as_bool().unwrap_or_default() }
    } else if saved["separator"].as_bool() == Some(true) {
        Component::Separator
    } else {
        return None;
    };
    let change = match saved["change"].as_str()? {
        "added" => Change::Added,
        "deleted" => Change::Deleted,
        "moved" => Change::Moved(place("from")?),
        _ => return None,
    };
    let path = saved["path"].as_array()?.iter().map(|name| name.as_str().map(str::to_owned)).collect::<Option<_>>()?;
    Some(ActionUrl { path, component, change, position: place("position")? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_saved_and_read_again() {
        let url = |component, change, position| ActionUrl { path: vec!["Main Toolbar".into(), "Left".into()], component, change, position };
        let group = Component::Group { id: "HelpMenu".into(), name: "Help".into(), popup: true };
        let actions = vec![
            url(Component::Action("SaveAll".into()), Change::Deleted, 2),
            url(Component::Separator, Change::Added, 0),
            url(group, Change::Added, 1),
            url(Component::Action("Back".into()), Change::Moved(4), 3),
        ];
        let icons = [("SaveAll".to_owned(), "expui/general/add.svg".to_owned())].into();
        let schema = CustomActionsSchema::new(actions, icons);
        let read = from_json(&serde_json::from_str(&to_json(&schema).to_string()).expect("JSON"));
        assert_eq!(read, schema);
        // What can't be read is left out.
        let mut saved = to_json(&schema);
        saved["actions"][0]["change"] = "turned".into();
        assert_eq!(from_json(&saved).actions().len(), 3);
        assert!(from_json(&Value::Null).is_empty());
    }

    #[test]
    fn an_action_has_the_icon_chosen_for_it() {
        let system = ActionSystem::load_bundled(jolt_actions::MAC_KEYMAP);
        let icon = |reference: Option<&str>| {
            let mut schema = CustomActionsSchema::default();
            schema.set_icon("SaveAll", reference.map(str::to_owned));
            action_icon("SaveAll", &schema, &system)
        };
        let own = icon(None).expect("its own icon");
        assert_eq!(own_icon("SaveAll", &system), Some(own.as_ref()));
        assert_eq!(icon(Some("Back")).as_deref(), own_icon("Back", &system));
        assert_eq!(icon(Some("expui/general/add.svg")).as_deref(), Some("expui/general/add.svg"));
        // One that is gone leaves its own.
        assert_eq!(icon(Some("/no/such/file.svg")), Some(own));
    }
}
