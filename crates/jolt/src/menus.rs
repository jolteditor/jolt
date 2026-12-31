//! The main menu, built from IntelliJ's `MainMenu` action group: macOS's menu bar, and the menus each window shows itself
//! elsewhere. Items of actions that are not ported yet show disabled.

use std::collections::HashSet;

use gpui::{App, Global, KeyBinding, Menu, SystemMenuType, actions};
use jolt_actions::customization::CustomActionsSchema;
use jolt_actions::{ActionSystem, MAIN_MENU, MenuEntry};
use jolt_settings::customization::Customization;
use jolt_ui::menu_bar::BarMenu;
use jolt_ui::mnemonic::Mnemonic;
use jolt_ui::popup_menu::{MenuEntry as Entry, MenuIcon, MenuItem};

actions!(jolt, [Quit, Hide, HideOthers, ShowAll]);

pub use jolt_ui::PerformAction;

/// `ActionPlaces.MAIN_MENU`: the texts actions override there.
const PLACE: &str = "MainMenu";

/// Actions that hide in the main menu on macOS, whose application menu has them (`ActionPlaces.isMacSystemMenuAction`).
const IN_APP_MENU: &[&str] = if cfg!(target_os = "macos") { &["Exit", "About", "ShowSettings", "CheckForUpdate"] } else { &[] };

/// Actions Jolt can run so far.
const IMPLEMENTED: &[&str] = &[
    "Exit",
    "About",
    "ShowSettings",
    "CustomizeMainToolbarAction",
    "CheckForUpdate",
    "CreateLauncherScript",
    "ShowLog",
    "ShowTrustProjectDialog",
    "ShowProcessWindow",
    "OpenFile",
    "Vcs.VcsClone",
    "Git.Clone",
    "SaveAll",
    "Synchronize",
    "ChangeFileEncodingAction",
    "RecentFiles",
    "RecentChangedFiles",
    "Switcher",
    "GotoAction",
    "GotoFile",
    "GotoClass",
    "GotoSymbol",
    "SearchEverywhere",
    "TextSearchAction",
    "RecentLocations",
    "ShowRecentFindUsagesGroup",
    "ShowNavBar",
    "FocusStatusBar",
    "FocusMainToolbar",
    "FocusProjectList",
    "ProjectList.open",
    "ProjectList.folded",
    "ProjectList.hidden",
    "NavBarLocationTop",
    "NavBarLocationBottom",
    "NavBarLocationHide",
    "ShowMembersInNavigationBar",
    "ViewToolButtons",
    "ViewStatusBar",
    "ViewToolBar",
    "ToggleBookmark",
    "ShowBookmarks",
    "GotoNextBookmark",
    "GotoPreviousBookmark",
    "GotoNextBookmarkInEditor",
    "GotoPreviousBookmarkInEditor",
    "ReopenClosedTab",
    "Back",
    "Forward",
    "JumpToLastChange",
    "JumpToNextChange",
    "ToggleInlayHintsGloballyAction",
    "EditorGutterToggleGlobalLineNumbers",
    "EditorGutterToggleGlobalIndentLines",
    "EditorGutterToggleGlobalStickyLines",
    "PreviousTab",
    "NextTab",
    "SplitVertically",
    "TabList",
    "SplitHorizontally",
    "MoveTabRight",
    "MoveTabDown",
    "MoveEditorToOppositeTabGroup",
    "OpenEditorInOppositeTabGroup",
    "PinActiveEditorTab",
    "KeepTabOpen",
    "ConfigureEditorTabs",
    "CloseContent",
    "CloseAllEditorsButActive",
    "CloseAllEditors",
    "CloseAllUnpinnedEditors",
    "CloseAllToTheLeft",
    "CloseAllToTheRight",
    "CloseAllReadonly",
    "Unsplit",
    "UnsplitAll",
    "ChangeSplitOrientation",
    "NextSplitter",
    "PrevSplitter",
    "StretchSplitToTop",
    "StretchSplitToLeft",
    "StretchSplitToBottom",
    "StretchSplitToRight",
    "MaximizeEditorInSplit",
];

struct Actions(std::rc::Rc<ActionSystem>);

impl Global for Actions {}

pub fn init(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| perform("Exit", cx));
    #[cfg(target_os = "macos")]
    {
        cx.on_action(|_: &Hide, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    }
    cx.on_action(|action: &PerformAction, cx| perform(&action.id, cx));

    let bundled = std::rc::Rc::new(ActionSystem::load_bundled(jolt_actions::default_keymap_name()));
    cx.set_global(jolt_settings::Keymaps { active: bundled.clone(), bundled });
    let base: Vec<_> = cx.key_bindings().borrow().bindings().cloned().collect();
    let install_again = move |cx: &mut App| {
        cx.clear_key_bindings();
        cx.bind_keys(base.clone());
        install(cx);
    };
    cx.observe_global::<jolt_settings::KeymapSchemes>(install_again.clone()).detach();
    // `CustomActionsListener.schemaChanged`.
    cx.observe_global::<Customization>(move |cx| {
        install_again(cx);
        cx.refresh_windows();
    })
    .detach();
    // What Compact Mode, Enable Command Completion, Show Sticky Lines and Distraction Free Mode show as checked.
    cx.observe_global::<jolt_settings::AppearanceOptions>(jolt_workbench::main_menu::rebuild_soon).detach();
    cx.observe_global::<jolt_editor::CompletionSettings>(jolt_workbench::main_menu::rebuild_soon).detach();
    cx.observe_global::<jolt_editor::EditorSettings>(jolt_workbench::main_menu::rebuild_soon).detach();
    cx.observe_global::<jolt_editor::ViewMode>(jolt_workbench::main_menu::rebuild_soon).detach();
    install(cx);
}

/// The actions that work wherever the focus is and are in no menu of the menu bar.
const IN_NO_MENU: [&str; 8] = [
    jolt_ui::SHOW_CONTEXT_MENU,
    jolt_workbench::main_menu::SHOW_MENU,
    "Switcher",
    "SurroundWithLiveTemplate",
    "NewScratchFile",
    "ZoomInIdeAction",
    "ZoomOutIdeAction",
    "ResetIdeScaleAction",
];

/// Whether a shortcut starts with a modifier or a key that writes nothing.
fn has_modifier(shortcut: &jolt_actions::Shortcut) -> bool {
    let first = &shortcut.first;
    first.ctrl || first.alt || first.meta || first.key.starts_with('f') && first.key.len() > 1 || first.key == "menu"
}

/// Binds a shortcut to an action, each way gpui may report its keys. The menu shows the first.
fn bind(
    bindings: &mut Vec<KeyBinding>,
    shortcut: &jolt_actions::Shortcut,
    action: &PerformAction,
    context: Option<std::rc::Rc<gpui::KeyBindingContextPredicate>>,
    cx: &App,
) {
    for keys in shortcut.typed_forms() {
        match KeyBinding::load(&keys, Box::new(action.clone()), context.clone(), false, None, cx) {
            Ok(binding) => bindings.push(binding),
            Err(error) => log::debug!("cannot bind {keys} to {}: {error}", action.id),
        }
    }
}

fn install(cx: &mut App) {
    let bundled = cx.global::<jolt_settings::Keymaps>().bundled.clone();
    let schemes = jolt_settings::KeymapSchemes::get(cx).checked(&bundled);
    let overrides = schemes.edits();
    let bundled = std::rc::Rc::new(bundled.with_keymap(schemes.active_parent()));
    let system = std::rc::Rc::new(overrides.applied_to(&bundled));
    let bundled_keymap = bundled.keymap.clone();
    cx.set_global(jolt_settings::Keymaps { active: system.clone(), bundled });
    // Bind the shortcuts of the actions in the menu so the menu shows them. Only shortcuts with a
    // modifier or a function key: plain keys belong to whatever has focus.
    let mut ids = HashSet::new();
    collect_ids(&system.registry.menu(MAIN_MENU), &mut ids);
    // The app menu's own items, which macOS puts outside the main menu.
    ids.insert("ShowSettings".to_owned());
    ids.extend(IN_NO_MENU.map(str::to_owned));
    // The actions on the bookmark with a digit or letter.
    let signs = jolt_workbench::BookmarkType::all_signs().filter_map(|sign| sign.mnemonic());
    ids.extend(signs.flat_map(|sign| [format!("ToggleBookmark{sign}"), format!("GotoBookmark{sign}")]));
    ids.extend(overrides.0.keys().filter(|id| !jolt_editor::ACTIONS.contains(&id.as_str())).cloned());
    // The tool windows' activation actions (`ActivateToolWindowAction`), which the main menu's
    // dynamic Tool Windows group holds.
    ids.extend(system.keymap.action_ids().filter(|id| id.starts_with("Activate") && id.ends_with("ToolWindow")).map(str::to_owned));
    // `TerminalEventDispatcher`: in a terminal, most keys go to its program.
    let outside_terminals = Some(std::rc::Rc::new(
        gpui::KeyBindingContextPredicate::parse(&format!("!{}", jolt_workbench::terminal::KEY_CONTEXT)).expect("a valid context predicate"),
    ));
    let context_of = |id: &str, shortcut: &jolt_actions::Shortcut| {
        let has_command = cfg!(target_os = "macos") && shortcut.first.meta;
        if jolt_workbench::terminal::is_allowed(id, has_command) { None } else { outside_terminals.clone() }
    };
    let mut bindings =
        vec![KeyBinding::new("cmd-q", Quit, None), KeyBinding::new("cmd-h", Hide, None), KeyBinding::new("alt-cmd-h", HideOthers, None)];
    for id in ids {
        for shortcut in system.keymap.shortcuts(&id) {
            if has_modifier(shortcut) {
                let action = PerformAction { id: id.clone().into() };
                bind(&mut bindings, shortcut, &action, context_of(&id, shortcut), cx);
            }
        }
    }
    // Editor actions, bound where an editor has focus so that plain keys such as arrows stay free
    // elsewhere.
    let editor_context = Some(std::rc::Rc::new(gpui::KeyBindingContextPredicate::parse("Editor").expect("a valid context predicate")));
    for id in jolt_editor::ACTIONS {
        for shortcut in system.keymap.shortcuts(id) {
            let action = PerformAction { id: (*id).into() };
            bind(&mut bindings, shortcut, &action, editor_context.clone(), cx);
        }
    }
    // The shortcuts the user added go before the others with the same keys, the editor's too.
    for (id, shortcuts) in &overrides.0 {
        let added = shortcuts.iter().filter(|shortcut| !bundled_keymap.shortcuts(id).contains(shortcut));
        for shortcut in added {
            let action = PerformAction { id: id.clone().into() };
            if has_modifier(shortcut) && !jolt_editor::ACTIONS.contains(&id.as_str()) {
                bind(&mut bindings, shortcut, &action, context_of(id, shortcut), cx);
            }
            bind(&mut bindings, shortcut, &action, editor_context.clone(), cx);
        }
    }
    // Plain keys of the Project view's actions on its selection (`DeleteAction`'s Delete and
    // Backspace), bound only there as IntelliJ's editor actions leave them to it. The tree's speed
    // search takes a plain Backspace first while it shows (see `jolt_ui::tree`).
    let project_context =
        Some(std::rc::Rc::new(gpui::KeyBindingContextPredicate::parse("ProjectView").expect("a valid context predicate")));
    for id in ["$Delete"] {
        for shortcut in system.keymap.shortcuts(id) {
            let first = &shortcut.first;
            if first.ctrl || first.alt || first.meta {
                continue;
            }
            let action = PerformAction { id: id.into() };
            bind(&mut bindings, shortcut, &action, project_context.clone(), cx);
        }
    }
    // Keymap actions a component registers on itself (`registerCustomShortcutSet`), plain keys
    // included, bound only where that component has the focus: `ScrollingUtil`'s on tables and
    // the log table's own.
    for (context, ids) in jolt_workbench::component_keymap_actions() {
        let predicate = Some(std::rc::Rc::new(gpui::KeyBindingContextPredicate::parse(context).expect("a valid context predicate")));
        // `IdeKeyEventDispatcher`: a component keeps plain Backspace, Space, letters and digits for its speed search while
        // that shows, and typing starts it.
        let speed_search = jolt_workbench::SPEED_SEARCH_KEY_CONTEXTS.contains(&context);
        for id in ids {
            for shortcut in system.keymap.shortcuts(id) {
                let first = &shortcut.first;
                // `CommonShortcuts.getNewForDialogs` leaves Ctrl+Enter to the dialog.
                if context == jolt_settings::PATTERNS_LIST_KEY_CONTEXT && first.ctrl && first.key == "enter" {
                    continue;
                }
                let plain = !(first.ctrl || first.alt || first.meta || first.shift);
                if speed_search
                    && shortcut.second.is_none()
                    && plain
                    && (matches!(first.key.as_str(), "backspace" | "space") || first.key.chars().count() == 1)
                {
                    continue;
                }
                let action = PerformAction { id: id.into() };
                bind(&mut bindings, shortcut, &action, predicate.clone(), cx);
            }
        }
    }
    // Last, so that these go before the others with their keys, which have their turn where these are disabled
    // (`MarkdownActionPromoter`).
    let markdown = gpui::KeyBindingContextPredicate::parse(jolt_editor::MARKDOWN_KEY_CONTEXT).expect("a valid context predicate");
    let markdown = Some(std::rc::Rc::new(markdown));
    for id in jolt_editor::MARKDOWN_ACTIONS {
        for shortcut in system.keymap.shortcuts(id) {
            bind(&mut bindings, shortcut, &PerformAction { id: id.into() }, markdown.clone(), cx);
        }
    }
    cx.bind_keys(bindings);

    // Popup menus build their entries from the same registry and keymap.
    let groups = system.clone();
    let keymap = groups.clone();
    let keymap_system = groups.clone();
    let popup_texts = groups.clone();
    let schema = Customization::schema(cx);
    let code_toolbar = jolt_workbench::code_toolbar_name(cx);
    cx.set_global(jolt_ui::popup_menu::ActionGroups(std::rc::Rc::new(move |group, place| {
        let entries = match group {
            jolt_editor::selection_toolbar::GROUP => groups.customized_menu(group, &code_toolbar, &schema, place),
            _ => groups.registry.menu_at(group, place),
        };
        popup_entries(&groups, &schema, &entries, place)
    })));
    cx.set_global(jolt_ui::words::WordSettingsSource(jolt_editor::word_settings));
    cx.set_global(jolt_ui::documentation_font_size::WheelChangesFontSize(|cx| jolt_editor::GeneralSettings::get(cx).wheel_zooms));
    let text_keys = keymap.clone();
    cx.set_global(jolt_ui::popup_menu::ActionTextKeys(std::rc::Rc::new(move |id| {
        text_keys.keymap.shortcut_in_texts(id, &bundled_keymap).map(|shortcut| jolt_ui::keymap_text::text_keys(&strokes(shortcut)))
    })));
    let one_stroke = keymap.clone();
    cx.set_global(jolt_ui::popup_menu::ActionShortcuts(std::rc::Rc::new(move |id| shortcut_texts(&keymap, id).collect())));
    // Each one-stroke shortcut of an action in gpui's keystroke syntax, for a component's own
    // shortcuts (`registerCustomShortcutSet`).
    cx.set_global(jolt_ui::popup_menu::ActionKeystrokes(std::rc::Rc::new(move |id| {
        one_stroke
            .keymap
            .shortcuts(id)
            .iter()
            .filter(|shortcut| shortcut.second.is_none())
            .flat_map(|shortcut| shortcut.typed_forms())
            .collect()
    })));
    let clicks = keymap_system.clone();
    cx.set_global(jolt_ui::popup_menu::ActionClickTexts(std::rc::Rc::new(move |id| {
        let click = clicks.keymap.clicks(id).first()?;
        let modifiers = jolt_ui::keymap_text::modifiers_text(click.ctrl, click.alt, click.shift, click.meta);
        // KeyMapBundle's `mouse.click.shortcut.text` and `mouse.double.click.shortcut.text`.
        let double = if click.clicks > 1 { "Double " } else { "" };
        let button = match click.button {
            1 => "",
            2 => "Middle-",
            3 => "Right-",
            4 => "Button 4 ",
            _ => "Button 5 ",
        };
        Some(format!("{modifiers}{double}{button}Click"))
    })));
    let clicks = keymap_system.clone();
    cx.set_global(jolt_ui::popup_menu::ActionClicks(std::rc::Rc::new(move |modifiers, button, clicked| {
        let button = match button {
            gpui::MouseButton::Left => 1,
            gpui::MouseButton::Middle => 2,
            gpui::MouseButton::Right => 3,
            gpui::MouseButton::Navigate(gpui::NavigationDirection::Back) => 4,
            gpui::MouseButton::Navigate(gpui::NavigationDirection::Forward) => 5,
        };
        let gpui::Modifiers { control: ctrl, alt, shift, platform: meta, .. } = modifiers;
        let shortcut = jolt_actions::MouseShortcut { ctrl, alt, shift, meta, button, clicks: clicked };
        clicks.keymap.clicked(shortcut).map(str::to_owned).collect()
    })));
    let (texts, described, messages) = (popup_texts.clone(), popup_texts.clone(), popup_texts);
    // Bundles that only the settings crate carries.
    let others = std::cell::OnceCell::new();
    cx.set_global(jolt_ui::popup_menu::ActionTexts {
        text: std::rc::Rc::new(move |id, place| {
            texts.registry.get(id).and_then(|def| def.text_at(place)).map(|text| jolt_actions::strip_mnemonic(text).into())
        }),
        description: std::rc::Rc::new(move |id| described.registry.get(id)?.description.clone().map(Into::into)),
        message: std::rc::Rc::new(move |bundle, key| {
            let text = messages.bundles.get(bundle, key);
            text.or_else(|| others.get_or_init(jolt_settings::registry::bundles).get(bundle, key)).map(|text| text.to_owned().into())
        }),
    });

    let (catalog, changes, listed) = (keymap_system.clone(), Customization::schema(cx), std::cell::OnceCell::new());
    cx.set_global(jolt_ui::popup_menu::ActionCatalog(std::rc::Rc::new(move || {
        listed.get_or_init(|| all_actions(&catalog, &changes)).clone()
    })));

    // Find Action and the other lists of actions see them enabled as the menu bar does.
    let state = |presentation: Option<jolt_workbench::main_menu::MenuPresentation>, id: &str, cx: &App| match presentation {
        Some(presentation) => {
            jolt_ui::popup_menu::ActionState { enabled: presentation.visible && presentation.enabled, selected: presentation.checked }
        }
        None => jolt_ui::popup_menu::ActionState { enabled: IMPLEMENTED.contains(&id), selected: is_on(id, cx) },
    };
    cx.set_global(jolt_ui::popup_menu::ActionAvailability {
        in_lists: std::rc::Rc::new(move |id, text, cx| state(jolt_workbench::main_menu::present_in_search(id, text, cx), id, cx)),
        in_toolbars: std::rc::Rc::new(move |id, text, cx| state(jolt_workbench::main_menu::present_at_focus(id, text, cx), id, cx)),
    });
    cx.set_global(Actions(system));
    jolt_workbench::update_main_toolbar(cx);
    cx.set_global(jolt_workbench::main_menu::PresentMenu(std::rc::Rc::new(|entries, cx| {
        menu_entries(&cx.global::<Actions>().0.clone(), entries, false, cx)
    })));
    // The workbench has the menu bar rebuilt when what its actions see changes.
    cx.set_global(jolt_workbench::main_menu::RefreshMenus(std::rc::Rc::new(set_menus)));
    cx.set_global(jolt_workbench::main_menu::MainMenus(std::rc::Rc::new(|cx| main_menus(cx))));
    set_menus(cx);
}

/// `ActionPlaces.ACTION_SEARCH`.
const ACTION_SEARCH: &str = "GoToAction";

/// The registry's actions that have a text, by id.
fn all_actions(system: &ActionSystem, schema: &CustomActionsSchema) -> Vec<jolt_ui::popup_menu::CatalogAction> {
    let mut groups = system.group_names();
    let mut actions: Vec<_> = system
        .registry
        .actions()
        .filter(|def| !def.is_group())
        .filter_map(|def| {
            let text = def.text_at(Some(ACTION_SEARCH)).map(jolt_actions::strip_mnemonic).filter(|text| !text.is_empty())?;
            Some(jolt_ui::popup_menu::CatalogAction {
                id: def.id.clone().into(),
                text: text.into(),
                description: def.description.clone().map(Into::into),
                // `ToggleUseSoftWrapsMenuAction.update`: an icon only on a toolbar.
                icon: (def.id != "EditorToggleUseSoftWraps")
                    .then(|| jolt_settings::customization::action_icon(&def.id, schema, system))
                    .flatten(),
                shortcut: shortcut_text(system, &def.id),
                group: groups.remove(&def.id).map(Into::into),
                toggle: system.is_toggle(&def.id),
            })
        })
        .collect();
    actions.sort_by(|a, b| a.id.cmp(&b.id));
    actions
}

/// The first shortcut of the action `id`.
fn shortcut_text(system: &ActionSystem, id: &str) -> Option<gpui::SharedString> {
    shortcut_texts(system, id).next()
}

fn shortcut_texts(system: &ActionSystem, id: &str) -> impl Iterator<Item = gpui::SharedString> {
    system.keymap.shortcuts(id).iter().map(|shortcut| jolt_ui::keymap_text::shortcut_text(&strokes(shortcut)).into())
}

fn strokes(shortcut: &jolt_actions::Shortcut) -> Vec<jolt_ui::keymap_text::Stroke<'_>> {
    let strokes = std::iter::once(&shortcut.first).chain(shortcut.second.as_ref());
    strokes.map(|stroke| (stroke.ctrl, stroke.alt, stroke.shift, stroke.meta, stroke.key.as_str())).collect()
}

/// A group's entries for a popup menu: each action's text and first shortcut, disabled until the
/// menu's owner presents it.
fn popup_entries(system: &ActionSystem, schema: &CustomActionsSchema, entries: &[MenuEntry], place: Option<&str>) -> Vec<Entry> {
    entries
        .iter()
        .map(|entry| match entry {
            MenuEntry::Separator(caption) => separator(caption),
            MenuEntry::Action { id, text } => {
                let shortcut = shortcut_text(system, id);
                Entry::Item(MenuItem {
                    shortcut,
                    enabled: false,
                    icon: action_icon(system, schema, id),
                    mnemonic: mnemonic_at(system, id, place),
                    unported: true,
                    ..MenuItem::new(id.clone(), text.clone())
                })
            }
            MenuEntry::Submenu { id, text, children } => Entry::Item(MenuItem {
                unported: true,
                enabled: false,
                icon: action_icon(system, schema, id),
                submenu: Some(popup_entries(system, schema, children, place)),
                mnemonic: mnemonic_at(system, id, place),
                ..MenuItem::new(id.clone(), text.clone())
            }),
        })
        .collect()
}

/// The option of every editor that a toggle turns on and off.
fn editor_option<'a>(id: &str, settings: &'a mut jolt_editor::EditorSettings) -> Option<&'a mut bool> {
    Some(match id {
        "EditorGutterToggleGlobalIndentLines" => &mut settings.indent_guides,
        "EditorGutterToggleGlobalStickyLines" => &mut settings.sticky_lines,
        "EditorGutterToggleGlobalLineNumbers" => &mut settings.line_numbers,
        _ => return None,
    })
}

/// `ToggleAction.isSelected`, for a toggle the app runs itself.
fn is_on(id: &str, cx: &App) -> bool {
    if let Some(on) = jolt_workbench::frame_option(id, cx) {
        return on;
    }
    if id == "ToggleInlayHintsGloballyAction" {
        return jolt_editor::GeneralSettings::get(cx).inlay_hints;
    }
    editor_option(id, &mut jolt_editor::EditorSettings::get(cx)).is_some_and(|on| *on)
}

fn perform(id: &str, cx: &mut App) {
    match id {
        "Exit" | "SaveAll" => {
            let quit = id == "Exit";
            cx.defer(move |cx| {
                jolt_workbench::save_all(cx, move |is_saved, cx| {
                    if is_saved && quit {
                        cx.quit()
                    }
                })
            })
        }
        // `OpenFileAction`: a folder chosen natively opens as a project.
        "OpenFile" => jolt_workbench::open_project_with_chooser(cx),
        // `GetFromVersionControlAction`, `GitCloneAction`.
        "Vcs.VcsClone" | "Git.Clone" => jolt_workbench::clone_repository(cx),
        "ShowSettings" => {
            // The active window's project, or the first one open.
            let project = jolt_workbench::OpenProjects::find(cx.active_window().map(|window| window.window_id()), cx)
                .map(|project| (project.name, project.root));
            jolt_settings::open(project, cx);
        }
        "About" => crate::about::show(cx),
        "CheckForUpdate" => jolt_workbench::check_for_updates(cx),
        "ShowLog" => crate::log_file::show(cx),
        "FocusProjectList" => jolt_workbench::focus_project_list(cx),
        "CreateLauncherScript" => crate::terminal::show_instructions(cx),
        "ToggleInlayHintsGloballyAction" => {
            let mut settings = jolt_editor::GeneralSettings::get(cx);
            settings.inlay_hints = !settings.inlay_hints;
            cx.set_global(settings);
            jolt_settings::save(cx);
            cx.refresh_windows();
        }
        // `ToggleLineNumbersAction` from the gutter's Appearance menu: the option of every editor.
        "EditorGutterToggleGlobalIndentLines" | "EditorGutterToggleGlobalStickyLines" | "EditorGutterToggleGlobalLineNumbers" => {
            let mut settings = jolt_editor::EditorSettings::get(cx);
            if let Some(on) = editor_option(id, &mut settings) {
                *on = !*on;
            }
            jolt_settings::set_editor_settings(settings, cx);
        }
        _ if jolt_workbench::choose_frame_option(id, cx) => {}
        // Without an editor, which has these itself.
        _ if jolt_workbench::place_breadcrumbs(id, None, cx) => {}
        // Nothing handles it: the keystroke's next binding gets its turn, as a dialog's Enter after
        // an editor's in a text field.
        _ => {
            if !jolt_editor::ACTIONS.contains(&id) && !jolt_editor::MARKDOWN_ACTIONS.contains(&id) {
                log::info!("action {id} is not ported yet");
            }
            cx.propagate();
        }
    }
}

fn collect_ids(entries: &[MenuEntry], ids: &mut HashSet<String>) {
    for entry in entries {
        match entry {
            MenuEntry::Action { id, .. } => {
                ids.insert(id.clone());
            }
            MenuEntry::Submenu { children, .. } => collect_ids(children, ids),
            MenuEntry::Separator(_) => {}
        }
    }
}

/// The items of a group. In a `compact` one those that are disabled hide (`ActionUpdater`'s `hideDisabled`), as do submenus
/// without items; what isn't ported yet stays.
fn menu_entries(system: &ActionSystem, entries: &[MenuEntry], compact: bool, cx: &App) -> Vec<Entry> {
    use jolt_workbench::main_menu;
    let schema = Customization::schema(cx);
    let mut items = Vec::new();
    for entry in entries {
        match entry {
            MenuEntry::Separator(caption) => items.push(separator(caption)),
            MenuEntry::Action { id, text } => {
                if IN_APP_MENU.contains(&id.as_str()) {
                    continue;
                }
                let own = main_menu::own_text(id, cx);
                let mnemonic = own.as_ref().map_or_else(|| mnemonic(system, id), |own| own.mnemonic.clone());
                let own = own.map(|own| own.text);
                // The workbench's actions present themselves for the active project.
                let presentation = main_menu::present_main_menu(id, text, cx);
                let (text, enabled, checked, unported) = match presentation {
                    Some(presentation) if !presentation.visible || presentation.text.is_empty() => continue,
                    Some(presentation) if compact && !presentation.enabled && !presentation.unported => continue,
                    Some(shown) => (shown.text, shown.enabled, shown.checked, shown.unported),
                    None => {
                        let text = own.unwrap_or_else(|| text.clone());
                        // An action that names itself when it shows, not ported.
                        if text.is_empty() {
                            continue;
                        }
                        let implemented = IMPLEMENTED.contains(&id.as_str());
                        (text, implemented, is_on(id, cx), !implemented)
                    }
                };
                let enabled = enabled && (id != "CheckForUpdate" || jolt_workbench::updates_itself(cx));
                let icon = match action_icon(system, &schema, id) {
                    MenuIcon::Path(path) if system.is_toggle(id) => MenuIcon::Toggle { path, on: checked },
                    _ if checked || system.is_toggle(id) => MenuIcon::toggle(checked),
                    icon => icon,
                };
                items.push(Entry::Item(MenuItem {
                    shortcut: shortcut_text(system, id),
                    enabled,
                    icon,
                    mnemonic,
                    unported,
                    ..MenuItem::new(id.clone(), text)
                }));
            }
            MenuEntry::Submenu { id, text, children } => {
                if let Some(item) = main_menu::performing_group(id, text, cx) {
                    items.extend(item);
                    continue;
                }
                if let Some(entries) = main_menu::inline_entries(id, cx) {
                    items.extend(entries);
                    continue;
                }
                let computed = main_menu::group_entries(id, cx);
                // A group that computes its children when it shows; one that isn't ported is left out.
                if children.is_empty() && computed.is_none() {
                    continue;
                }
                let compact = compact || is_compact(id, cx);
                let submenu = computed.unwrap_or_else(|| menu_entries(system, children, compact, cx));
                // A submenu whose items all hide shows disabled (`Utils.expandActionGroup`,
                // `Presentation.isDisableGroupIfEmpty`).
                let empty = submenu.is_empty();
                if empty && compact {
                    continue;
                }
                let text = if text.is_empty() { main_menu::group_text(id, cx) } else { text.clone() };
                items.push(Entry::Item(MenuItem {
                    enabled: !empty,
                    icon: action_icon(system, &schema, id),
                    submenu: Some(submenu),
                    mnemonic: mnemonic(system, id),
                    ..MenuItem::new(id.clone(), text)
                }));
            }
        }
    }
    // One line between items, though what was between two is hidden.
    jolt_ui::popup_menu::tidy_separators(items)
}

/// `Utils.createSeparator`.
fn separator(caption: &Option<String>) -> Entry {
    caption.as_ref().map_or(Entry::Separator, |caption| Entry::Header(caption.clone().into()))
}

/// The mnemonic of an action's or a group's text in the main menu.
fn mnemonic(system: &ActionSystem, id: &str) -> Option<Mnemonic> {
    mnemonic_at(system, id, Some(PLACE))
}

fn mnemonic_at(system: &ActionSystem, id: &str, place: Option<&str>) -> Option<Mnemonic> {
    let (text, index) = jolt_actions::split_mnemonic(system.registry.get(id)?.text_at(place)?);
    Some(Mnemonic::new(text, index?))
}

/// `ActionMenuItem.updateIcon`: an action's or a group's icon, where it has one, or the one the user has chosen for it.
fn action_icon(system: &ActionSystem, schema: &CustomActionsSchema, id: &str) -> MenuIcon {
    jolt_settings::customization::action_icon(id, schema, system).map_or(MenuIcon::None, MenuIcon::Path)
}

/// An item's text. The menu bar is native, so an unported item says so in its text rather than with
/// the unported mark (`jolt_ui::unported`).
fn label(text: String, unported: bool) -> String {
    if unported && jolt_ui::unported::enabled() { format!("{text} (unported)") } else { text }
}

/// The entries in macOS's menu bar.
fn native_items(entries: &[Entry]) -> Vec<gpui::MenuItem> {
    use gpui::MenuItem;
    entries
        .iter()
        .map(|entry| match entry {
            Entry::Separator | Entry::Header(_) => MenuItem::separator(),
            Entry::Item(item) => match &item.submenu {
                Some(entries) => MenuItem::submenu(Menu::new(item.text.clone()).items(native_items(entries)).disabled(entries.is_empty())),
                None => MenuItem::action(label(item.text.to_string(), item.unported), PerformAction { id: item.id.clone() })
                    .checked(item.icon.state() == Some(true))
                    .disabled(!item.enabled),
            },
        })
        .collect()
}

/// Whether a group hides its disabled items (`ActionGroup`'s `compact`).
fn is_compact(id: &str, cx: &App) -> bool {
    cx.global::<Actions>().0.registry.is_compact(id)
}

/// Sets the menu bar again, for what else can be done now.
pub fn refresh(cx: &mut App) {
    set_menus(cx);
}

/// The main menu's groups.
fn main_menu_groups(cx: &App) -> Vec<MenuEntry> {
    let shows = |id: &str| jolt_workbench::main_menu::shows_group(id, cx);
    cx.global::<Actions>().0.registry.menu_showing(MAIN_MENU, Some(PLACE), &shows)
}

/// The main menu's menus, and what they show now.
fn main_menus(cx: &App) -> Vec<BarMenu> {
    let system = cx.global::<Actions>().0.clone();
    menus_with(cx, |id, children| {
        let mut entries = menu_entries(&system, children, is_compact(id, cx), cx);
        jolt_workbench::main_menu::require_project(&mut entries, cx);
        // The open projects are the last of its groups (`OpenProjectWindows`).
        if id == "WindowMenu" {
            entries.push(Entry::Separator);
            entries.extend(jolt_workbench::main_menu::project_windows(cx));
        }
        entries
    })
}

/// The main menu's menus, each with the entries that `entries` has for its id and its actions.
fn menus_with(cx: &App, entries: impl Fn(&str, &[MenuEntry]) -> Vec<Entry>) -> Vec<BarMenu> {
    let system = cx.global::<Actions>().0.clone();
    let menu = |entry: &MenuEntry| {
        let MenuEntry::Submenu { id, text, children } = entry else { return None };
        let (text, mnemonic) = match id.as_str() {
            "VcsGroups" => {
                let shown = jolt_workbench::main_menu::vcs_menu_text(cx);
                (shown.text, shown.mnemonic)
            }
            _ => (text.clone(), mnemonic(&system, id)),
        };
        Some(BarMenu { id: id.clone().into(), text: text.into(), mnemonic, entries: entries(id, children) })
    };
    main_menu_groups(cx).iter().filter_map(menu).collect()
}

/// The main menu's lines for the debug port, where the system has no menu bar that has them.
#[cfg(feature = "debug-port")]
pub fn describe(cx: &App) -> Option<String> {
    if cfg!(target_os = "macos") {
        return None;
    }
    let mut out = String::new();
    for menu in main_menus(cx) {
        out.push_str(&format!("{} >\t#{}\n", menu.text, menu.id));
        jolt_ui::popup_menu::describe(&menu.entries, 1, &mut out);
    }
    Some(out)
}

/// Sets macOS's menu bar. Elsewhere each window has a menu of its own, which looks at what it shows as it opens.
fn set_menus(cx: &mut App) {
    if jolt_ui::window_header::has_main_menu(cx) {
        jolt_workbench::main_menu::MenuNames::set(menus_with(cx, |_, _| Vec::new()), cx);
    }
    if !cfg!(target_os = "macos") {
        return;
    }
    use gpui::MenuItem;
    let product = crate::updates::product();
    let mut menus = vec![Menu::new(product).items([
        MenuItem::action(format!("About {product}"), PerformAction { id: "About".into() }),
        MenuItem::action("Check for Updates…", PerformAction { id: "CheckForUpdate".into() }).disabled(!jolt_workbench::updates_itself(cx)),
        MenuItem::separator(),
        MenuItem::action("Settings…", PerformAction { id: "ShowSettings".into() }),
        MenuItem::separator(),
        MenuItem::os_submenu("Services", SystemMenuType::Services),
        MenuItem::separator(),
        MenuItem::action(format!("Hide {product}"), Hide),
        MenuItem::action("Hide Others", HideOthers),
        MenuItem::action("Show All", ShowAll),
        MenuItem::separator(),
        MenuItem::action(format!("Quit {product}"), Quit),
    ])];
    menus.extend(main_menus(cx).into_iter().map(|menu| Menu::new(menu.text).items(native_items(&menu.entries))));
    cx.set_menus(menus);
    check_active_layout(&main_menu_groups(cx), cx);
}

/// The active layout's submenu of Window | Layouts is checked (`CustomLayoutActionGroup` is a `Toggleable`).
fn check_active_layout(main_menu: &[MenuEntry], cx: &App) {
    fn submenu<'a>(entries: &'a [MenuEntry], wanted: &str) -> Option<(&'a str, &'a [MenuEntry])> {
        entries.iter().find_map(|entry| match entry {
            MenuEntry::Submenu { id, text, children } if id == wanted => Some((text.as_str(), children.as_slice())),
            _ => None,
        })
    }
    let Some((window, children)) = submenu(main_menu, "WindowMenu") else { return };
    let Some((layouts, _)) = submenu(children, "LayoutsGroup") else { return };
    for entry in jolt_workbench::main_menu::inline_entries("CustomLayoutsGroup", cx).unwrap_or_default() {
        if let jolt_ui::popup_menu::MenuEntry::Item(item) = entry
            && item.icon == jolt_ui::popup_menu::MenuIcon::Checked
        {
            crate::platform::check_submenu(&[window, layouts, &item.text]);
        }
    }
}
