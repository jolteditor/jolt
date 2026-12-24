// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/remote/GitConfigureRemotesDialog.kt
// - plugins/git4idea/backend/src/remote/GitDefineRemoteDialog.kt

//! Git Remotes (`GitConfigureRemotesDialog`): the repository's remotes in a table under the add,
//! remove and edit buttons, and Define Remote (`GitDefineRemoteDialog`), which adds or changes a
//! remote once git reaches its URL.

use std::cell::{Cell as StdCell, RefCell};
use std::rc::Rc;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, Font, FontWeight, IntoElement, ParentElement,
    Pixels, Point, Render, Size, Styled, Window, canvas, div, px, size,
};
use jolt_git::{Repository, ref_name};
use jolt_ui::ActiveTheme;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::form::{BorderedField, Outline};
use jolt_ui::form_layout::{Cell, Row, layout_dialog};
use jolt_ui::table::{Table, TableColumn, TableEvent};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::toolbar_decorator::{DecoratorButton, ToolbarDecorator};
use jolt_ui::validation_popup::ValidationTooltip;

/// `GitRemote.ORIGIN`.
const ORIGIN: &str = "origin";
/// `REMOTE_PADDING` and `UIUtil.DEFAULT_HGAP`: the room the name column leaves past its widest
/// name, and between the columns.
const REMOTE_PADDING: f32 = 30.;
const DEFAULT_HGAP: f32 = 10.;
/// `updateTableWidth`'s least column widths.
const MIN_NAME_WIDTH: f32 = 30.;
const MIN_URL_WIDTH: f32 = 250.;
/// The visible rows: the remotes and three more, at most eight.
const EXTRA_ROWS: usize = 3;
const MAX_VISIBLE_ROWS: usize = 8;
/// `JBTextField(text, 30)` and `ExtendableTextField(text, 30)`.
const FIELD_COLUMNS: usize = 30;

/// A remote: its name and first URL (`GitRemote.url`).
#[derive(Clone)]
struct Remote {
    name: String,
    url: String,
}

/// The remotes, `origin` first and then by name (`sortedRemotes`).
fn load_remotes(repository: &Repository) -> Vec<Remote> {
    let mut remotes: Vec<Remote> = repository
        .remotes_with_urls()
        .unwrap_or_default()
        .into_iter()
        .map(|(name, urls)| Remote { name, url: urls.into_iter().next().unwrap_or_default() })
        .collect();
    remotes.sort_by(|a, b| match (a.name == ORIGIN, b.name == ORIGIN) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.cmp(&b.name),
    });
    remotes
}

pub(crate) struct RemotesDialog {
    repository: Repository,
    remotes: Rc<RefCell<Vec<Remote>>>,
    table: Entity<Table>,
    /// The project's window, for the fetch's notification.
    project_window: AnyWindowHandle,
    /// Runs after a remote changed, for the views that show remotes.
    on_changed: Rc<dyn Fn(&mut App)>,
}

impl RemotesDialog {
    pub fn new(
        repository: &Repository,
        project_window: AnyWindowHandle,
        on_changed: Rc<dyn Fn(&mut App)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let remotes = Rc::new(RefCell::new(load_remotes(repository)));
        let table = {
            let remotes = remotes.clone();
            cx.new(move |cx| {
                // `MyCellRenderer`: the name or the URL, its border cleared.
                let text = |remotes: &RefCell<Vec<Remote>>, row: usize, column: usize| {
                    remotes
                        .borrow()
                        .get(row)
                        .map_or_else(String::new, |remote| if column == 0 { remote.name.clone() } else { remote.url.clone() })
                };
                let cell_remotes = remotes.clone();
                let mut table = Table::new(
                    vec![TableColumn::new("Name", 0.), TableColumn::new("URL", 0.)],
                    move |row, column, state, _, cx| {
                        jolt_ui::tree::paint_element(
                            ColoredCell::new(Table::row_height(cx))
                                .append(Fragment::new(text(&cell_remotes, row, column), state.foreground)),
                        )
                    },
                    cx,
                );
                table.set_cell_width(move |row, column, window, cx| {
                    let foreground = jolt_ui::current_theme::table::foreground(cx.theme());
                    ColoredCell::new(Table::row_height(cx))
                        .append(Fragment::new(text(&remotes, row, column), foreground))
                        .preferred_width(window, cx)
                });
                table
            })
        };
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, window, cx| match event {
            // `DoubleClickListener`: a remote's row edits it.
            TableEvent::DoubleClicked(_) => this.edit_remote(window, cx),
            TableEvent::SelectionChanged(_) => cx.notify(),
            TableEvent::Pressed
            | TableEvent::Clicked { .. }
            | TableEvent::CellPressed(..)
            | TableEvent::ViewChanged
            | TableEvent::ContextMenu(_) => {}
        })
        .detach();
        let mut dialog = Self { repository: repository.clone(), remotes, table, project_window, on_changed };
        dialog.update_table(window, cx);
        dialog
    }

    pub fn focus(&self, cx: &App) -> FocusHandle {
        self.table.focus_handle(cx)
    }

    /// `updateTableWidth`: the columns as wide as the widest name (with the padding and gap) and
    /// URL in the table's bold font, at least 30 and 250; as many visible rows as remotes and
    /// three more, at most eight.
    fn update_table(&mut self, window: &Window, cx: &mut Context<Self>) {
        let theme = cx.theme();
        let font = Font { weight: FontWeight::BOLD, ..jolt_ui::fonts::ui_font(&theme.ui_font_family) };
        let size = theme.ui_font_size;
        let width = |text: &str| f32::from(java_string_width(text, &font, size, window));
        let (mut name_width, mut url_width) = (MIN_NAME_WIDTH, MIN_URL_WIDTH);
        for remote in self.remotes.borrow().iter() {
            name_width = name_width.max(width(&remote.name));
            url_width = url_width.max(width(&remote.url));
        }
        name_width += REMOTE_PADDING + DEFAULT_HGAP;
        let rows = self.remotes.borrow().len();
        self.table.update(cx, |table, cx| {
            table.set_columns(vec![TableColumn::new("Name", name_width), TableColumn::new("URL", url_width)], cx);
            table.set_viewport_width(name_width + url_width + DEFAULT_HGAP);
            table.set_visible_row_count((rows + EXTRA_ROWS).min(MAX_VISIBLE_ROWS));
            table.set_row_count(rows, cx);
        });
    }

    /// `rebuildTable`: the remotes read again; the columns keep their widths.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        *self.remotes.borrow_mut() = load_remotes(&self.repository);
        let rows = self.remotes.borrow().len();
        self.table.update(cx, |table, cx| table.set_row_count(rows, cx));
        (self.on_changed)(cx);
        cx.notify();
    }

    pub fn preferred_size(&self, cx: &App) -> Size<f32> {
        ToolbarDecorator::preferred_size(self.table.read(cx).preferred_size(cx))
    }

    fn selected_remote(&self, cx: &App) -> Option<Remote> {
        self.table.read(cx).selected().and_then(|row| self.remotes.borrow().get(row).cloned())
    }

    /// `addRemote`: Define Remote, proposing `origin` while no remote has that name.
    fn add_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let proposed = if self.remotes.borrow().iter().any(|remote| remote.name == ORIGIN) { "" } else { ORIGIN };
        let this = cx.weak_entity();
        define_remote(&self.repository, proposed, "", window, cx, move |name, url, fetch, window, cx| {
            this.update(cx, |dialog, cx| {
                let error = format!("Cannot add remote {name} '{url}'");
                let repository = dialog.repository.clone();
                let fetch_remote = fetch.then(|| (name.clone(), url.clone()));
                dialog.run_task("Add Remote", error, fetch_remote, window, cx, move || repository.add_remote(&name, &url));
            })
            .ok();
        });
    }

    /// `removeRemotes`: after the question, `git remote remove`.
    fn remove_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote) = self.selected_remote(cx) else { return };
        let description = format!("{} '{}'", remote.name, remote.url);
        let options = jolt_ui::alert_dialog::AlertOptions {
            title: "Remove Remote".into(),
            message: format!("Remove remote {description}?").into(),
            // `Messages.showYesNoDialog`: CommonBundle's `&Yes` and `&No`.
            options: vec!["&Yes".into(), "&No".into()],
            default: 0,
            icon: jolt_ui::alert_dialog::AlertIcon::Question,
            do_not_ask: None,
            help: false,
        };
        let this = cx.weak_entity();
        let handle = window.window_handle();
        jolt_ui::alert_dialog::AlertDialog::show(
            options,
            window,
            move |choice, cx| {
                if choice != Some(0) {
                    return;
                }
                cx.update_window(handle, |_, window, cx| {
                    this.update(cx, |dialog, cx| {
                        let repository = dialog.repository.clone();
                        let name = remote.name.clone();
                        let error = format!("Cannot remove remote {description}");
                        dialog.run_task("Remove Remote", error, None, window, cx, move || repository.remove_remote(&name));
                    })
                    .ok();
                })
                .ok();
            },
            cx,
        );
    }

    /// `editRemote`: Define Remote with the remote's name and URL; a new name renames it, a new
    /// URL sets it.
    fn edit_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote) = self.selected_remote(cx) else { return };
        let this = cx.weak_entity();
        let (old_name, old_url) = (remote.name.clone(), remote.url.clone());
        define_remote(&self.repository, &old_name, &old_url, window, cx, move |name, url, fetch, window, cx| {
            if name == remote.name && url == remote.url {
                return;
            }
            this.update(cx, |dialog, cx| {
                let error = format!("Cannot change remote {} to {name} '{url}'", remote.name);
                let repository = dialog.repository.clone();
                let fetch_remote = fetch.then(|| (name.clone(), url.clone()));
                let (old_name, old_url) = (remote.name.clone(), remote.url.clone());
                dialog.run_task("Change Remote", error, fetch_remote, window, cx, move || {
                    // `changeRemote`: the URL is set on the new name.
                    if name != old_name {
                        repository.rename_remote(&old_name, &name)?;
                    }
                    if url != old_url {
                        repository.set_remote_url(&name, &url)?;
                    }
                    Ok(())
                });
            })
            .ok();
        });
    }

    /// `runInModalTask`: the operation, then the remote fetched if asked (`doFetch`, reporting
    /// a failed fetch), the table rebuilt, and an error dialog for a failed operation.
    fn run_task(
        &mut self,
        error_title: &'static str,
        error_message: String,
        fetch: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
        operation: impl FnOnce() -> jolt_git::Result<()> + Send + 'static,
    ) {
        let repository = self.repository.clone();
        let tags = jolt_git::FetchTagsMode::from_index(crate::update_process::git_options(cx).fetch_tags);
        let task = cx.background_spawn(async move {
            let result = operation();
            // `doFetch`: the remote with that name and URL, once the repository is read again.
            let fetched = fetch.and_then(|(name, url)| {
                let remotes = repository.remotes_with_urls().unwrap_or_default();
                remotes
                    .iter()
                    .any(|(remote, urls)| *remote == name && urls.contains(&url))
                    .then(|| (name.clone(), repository.fetch(&name, tags)))
            });
            (result, fetched)
        });
        let handle = window.window_handle();
        let project_window = self.project_window;
        let root = self.repository.root().to_path_buf();
        let presentable = self.repository.root().display().to_string();
        cx.spawn(async move |this, cx| {
            let (result, fetched) = task.await;
            cx.update(|cx| {
                if let Some((name, fetched)) = fetched.filter(|(_, fetched)| fetched.error.is_some()) {
                    cx.update_window(project_window, |_, window, cx| {
                        let notification = crate::git_operations::fetch_notification(&root, &[name], &[fetched], false);
                        crate::workbench::notify(window, notification, cx);
                    })
                    .ok();
                }
                this.update(cx, |dialog, cx| dialog.rebuild(cx)).ok();
                if let Err(error) = result {
                    // `remotes.operation.error.message` wrapped in HTML (`wrapInHtml`), in an error
                    // dialog: its line feed a space there, the error's lines apart.
                    let lines: Vec<String> = error.presentable_lines().into_iter().filter(|line| !line.is_empty()).collect();
                    let message = format!("{error_message} in {presentable}: {}", lines.join("\n"));
                    cx.update_window(handle, |_, window, cx| {
                        let options = jolt_ui::alert_dialog::AlertOptions {
                            title: error_title.into(),
                            message: message.into(),
                            options: vec!["OK".into()],
                            default: 0,
                            icon: jolt_ui::alert_dialog::AlertIcon::Error,
                            do_not_ask: None,
                            help: false,
                        };
                        jolt_ui::alert_dialog::AlertDialog::show(options, window, |_, _| {}, cx);
                    })
                    .ok();
                }
            })
        })
        .detach();
    }
}

impl Render for RemotesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.table.read(cx).selected().is_some();
        let (add, remove, edit) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        div().size_full().child(
            ToolbarDecorator::new("remotes", self.table.clone())
                .button(DecoratorButton::Add, true, move |_, window, cx| {
                    add.update(cx, |dialog, cx| dialog.add_remote(window, cx)).ok();
                })
                // `setRemoveActionUpdater` and `setEditActionUpdater`: a remote selected.
                .button(DecoratorButton::Remove, selected, move |_, window, cx| {
                    remove.update(cx, |dialog, cx| dialog.remove_remote(window, cx)).ok();
                })
                .button(DecoratorButton::Edit, selected, move |_, window, cx| {
                    edit.update(cx, |dialog, cx| dialog.edit_remote(window, cx)).ok();
                }),
        )
    }
}

/// Opens Define Remote over `window`; `on_ok` gets the name, URL and fetch option once git
/// reaches the URL.
fn define_remote(
    repository: &Repository,
    name: &str,
    url: &str,
    window: &mut Window,
    cx: &mut App,
    on_ok: impl FnOnce(String, String, bool, &mut Window, &mut App) + 'static,
) {
    let content = cx.new(|cx| DefineRemoteDialog::new(repository, name, url, cx));
    let content_size = content.update(cx, |dialog, cx| dialog.preferred_size(window, cx));
    let focus = content.read(cx).focus(cx);
    let (apply, loading, result) = (content.clone(), content.downgrade(), content.clone());
    let options = DialogOptions {
        content_border: true,
        south_additional: None,
        do_not_ask: None,
        left_buttons: Vec::new(),
        pack: None,
        title: "Define Remote".into(),
        content: content.into(),
        content_size,
        content_min_size: None,
        // `setLoading`: OK waits for the URL check.
        buttons: vec![
            DialogButton::new("Cancel"),
            DialogButton::default("OK").enabled_when(move |cx| loading.upgrade().is_some_and(|dialog| dialog.read(cx).ok_enabled(cx))),
        ],
        help: false,
        focus: Some(focus),
        error: None,
        before_close: Some(Rc::new(move |closed, window, cx| {
            closed != DialogResult::Button(1) || apply.update(cx, |dialog, cx| dialog.apply(window, cx))
        })),
    };
    let handle = window.window_handle();
    DialogWrapper::open(
        options,
        window,
        move |closed, cx| {
            if closed != DialogResult::Button(1) {
                return;
            }
            let (name, url, fetch) = {
                let dialog = result.read(cx);
                (dialog.remote_name(cx), dialog.remote_url(cx), dialog.fetch)
            };
            cx.update_window(handle, |_, window, cx| on_ok(name, url, fetch, window, cx)).ok();
        },
        cx,
    );
}

/// A failed check of a field (`ValidationInfo`), and whether OK stays enabled (`withOKEnabled`).
#[derive(Clone)]
struct Validation {
    message: String,
    ok_enabled: bool,
}

struct DefineRemoteDialog {
    repository: Repository,
    initial_name: String,
    remote_names: Vec<String>,
    name: Entity<TextField>,
    url: Entity<TextField>,
    fetch: bool,
    /// Each field's validation status (`DialogPanelValidator.validationStatus`): set by its
    /// checks on apply, cleared when its text changes (no checks on input). A dialog panel has no
    /// continuous validation (`continuousValidation`), so nothing else updates it.
    name_status: Option<Validation>,
    url_status: Option<Validation>,
    /// `isOKActionEnabled`: set from the statuses as they change, and by `setLoading`.
    ok_enabled: bool,
    /// `urlAccessError`: git could not reach the URL, until the URL changes.
    url_access_error: Option<String>,
    /// The URL is being checked (`setLoading`).
    loading: bool,
    /// The URL check passed, so OK closes the dialog.
    accepted: bool,
    name_origin: Rc<StdCell<Point<Pixels>>>,
    url_origin: Rc<StdCell<Point<Pixels>>>,
    name_tooltip: ValidationTooltip,
    url_tooltip: ValidationTooltip,
}

impl DefineRemoteDialog {
    fn new(repository: &Repository, name: &str, url: &str, cx: &mut Context<Self>) -> Self {
        let field = |text: &str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text(text, cx);
                field
            })
        };
        let (name_field, url_field) = (field(name, cx), field(url, cx));
        cx.subscribe(&name_field, |this, _, _: &TextFieldEvent, cx| {
            this.name_status = None;
            this.status_changed(cx);
        })
        .detach();
        // `clearUrlAccessErrorOnTextChanged`.
        cx.subscribe(&url_field, |this, _, _: &TextFieldEvent, cx| {
            this.url_access_error = None;
            this.url_status = None;
            this.status_changed(cx);
        })
        .detach();
        cx.on_release(|this, cx| {
            this.name_tooltip.close(cx);
            this.url_tooltip.close(cx);
        })
        .detach();
        Self {
            repository: repository.clone(),
            initial_name: name.to_owned(),
            remote_names: repository.remotes().unwrap_or_default(),
            name: name_field,
            url: url_field,
            fetch: true,
            name_status: None,
            url_status: None,
            ok_enabled: true,
            url_access_error: None,
            loading: false,
            accepted: false,
            name_origin: Rc::default(),
            url_origin: Rc::default(),
            name_tooltip: ValidationTooltip::default(),
            url_tooltip: ValidationTooltip::default(),
        }
    }

    fn remote_name(&self, cx: &App) -> String {
        self.name.read(cx).text().trim().to_owned()
    }

    fn remote_url(&self, cx: &App) -> String {
        self.url.read(cx).text().trim().to_owned()
    }

    /// `getPreferredFocusedComponent`: the name while it is empty, else the URL.
    fn focus(&self, cx: &App) -> FocusHandle {
        if self.name.read(cx).text().is_empty() { self.name.focus_handle(cx) } else { self.url.focus_handle(cx) }
    }

    /// The name's checks (`nameNotBlank`, `nameWellFormed`, `nameUnique`).
    fn check_name(&self, cx: &App) -> Option<Validation> {
        let name = self.remote_name(cx);
        let error = |message: String| Some(Validation { message, ok_enabled: false });
        if name.is_empty() {
            return error("Remote name cannot be empty".into());
        }
        if !ref_name::is_valid(&name) {
            return error("Remote name contains illegal characters".into());
        }
        if name != self.initial_name && self.remote_names.contains(&name) {
            return error(format!("Remote name '{name}' is already used"));
        }
        None
    }

    /// The URL's checks (`urlNotBlank`, then the access error).
    fn check_url(&self, cx: &App) -> Option<Validation> {
        if self.remote_url(cx).is_empty() {
            return Some(Validation { message: "Remote URL cannot be empty".into(), ok_enabled: false });
        }
        self.url_access_error.clone().map(|message| Validation { message, ok_enabled: true })
    }

    fn ok_enabled(&self, _: &App) -> bool {
        self.ok_enabled
    }

    /// The statuses changed (`whenValidationStatusChanged`): OK is enabled while every error
    /// allows it.
    fn status_changed(&mut self, cx: &mut Context<Self>) {
        self.ok_enabled = [&self.name_status, &self.url_status].into_iter().flatten().all(|validation| validation.ok_enabled);
        cx.notify();
    }

    /// OK was pressed (`doValidateAll`, then `doOKAction`): whether the dialog closes now. With
    /// the fields valid, the URL is checked (`checkUrlAccess`) and the dialog closes once git
    /// reaches it.
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.accepted {
            return true;
        }
        // `validateAll`: each field's checks on apply set its status.
        self.name_status = self.check_name(cx);
        self.url_status = self.check_url(cx);
        self.status_changed(cx);
        if [&self.name_status, &self.url_status].into_iter().flatten().any(|validation| !validation.ok_enabled) {
            // The first error's field takes the focus.
            let field = if self.name_status.is_some() { &self.name } else { &self.url };
            TextField::focus(field, window, cx);
            return false;
        }
        // `setLoading(true)`.
        self.loading = true;
        self.ok_enabled = false;
        let repository = self.repository.clone();
        let url = self.remote_url(cx);
        let task = cx.background_spawn(async move { repository.ls_remote(&url) });
        let handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            cx.update(|cx| {
                cx.update_window(handle, |_, window, cx| {
                    let accepted = this
                        .update(cx, |dialog, cx| {
                            // `setLoading(false)`: OK enabled again, whatever the statuses.
                            dialog.loading = false;
                            dialog.ok_enabled = true;
                            cx.notify();
                            match result {
                                Ok(()) => dialog.accepted = true,
                                // The URL takes the focus; its error shows only at the next OK, as
                                // `startTrackingValidation` does nothing in a dialog panel.
                                Err(error) => {
                                    // `getErrorOutputAsHtmlString`.
                                    dialog.url_access_error = Some(error.html());
                                    TextField::focus(&dialog.url, window, cx);
                                }
                            }
                            dialog.accepted
                        })
                        .unwrap_or(false);
                    // Closed once the dialog is no longer being updated: closing asks it again.
                    if accepted {
                        DialogWrapper::close_window(DialogResult::Button(1), window, cx);
                    }
                })
                .ok();
            })
        })
        .detach();
        false
    }

    fn field(
        &self,
        field: &Entity<TextField>,
        origin: &Rc<StdCell<Point<Pixels>>>,
        outline: Option<Outline>,
        width: f32,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let origin = origin.clone();
        div()
            .relative()
            .w(px(width))
            .h(px(jolt_ui::form::field_height(cx)))
            .child(BorderedField::new(field.clone(), width).outline(outline))
            .child(canvas(move |bounds, _, _| origin.set(bounds.origin), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
    }

    fn rows(&self, window: &Window, cx: &mut Context<Self>) -> Vec<Row> {
        let width = jolt_ui::form::field_width(FIELD_COLUMNS, window, cx);
        let outline = |validation: &Option<Validation>| validation.as_ref().map(|_| Outline::Error);
        let (name_error, url_error) = (self.name_status.clone(), self.url_status.clone());
        let this = cx.weak_entity();
        let fetch = CheckBox::new("define-remote-fetch", FETCH, self.fetch).on_toggle(move |checked, _, cx| {
            this.update(cx, |dialog, cx| {
                dialog.fetch = checked;
                cx.notify();
            })
            .ok();
        });
        vec![
            Row::labeled("Name:", vec![Cell::field(self.field(&self.name, &self.name_origin, outline(&name_error), width, cx), width)]),
            Row::labeled("URL:", vec![Cell::field(self.field(&self.url, &self.url_origin, outline(&url_error), width, cx), width)]),
            Row::new(vec![Cell::checkbox(fetch, CheckBox::width(FETCH, window, cx))]),
        ]
    }

    fn preferred_size(&mut self, window: &Window, cx: &mut Context<Self>) -> Size<f32> {
        let (_, width, height) = layout_dialog(self.rows(window, cx), window, cx);
        size(width, height)
    }
}

const FETCH: &str = "Fetch remote";

impl Render for DefineRemoteDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `setLoading`: the fields are disabled while the URL is checked.
        let enabled = !self.loading;
        self.name.update(cx, |field, cx| field.set_enabled(enabled, cx));
        self.url.update(cx, |field, cx| field.set_enabled(enabled, cx));
        let (form, _, _) = layout_dialog(self.rows(window, cx), window, cx);
        // `ComponentValidator`: each field's error shows over it while it has the focus.
        let wanted = |validation: &Option<Validation>, field: &Entity<TextField>, cx: &App| {
            validation.clone().filter(|_| field.read(cx).is_focused(window)).map(|validation| (validation.message, false))
        };
        let (name_wanted, url_wanted) = (wanted(&self.name_status, &self.name, cx), wanted(&self.url_status, &self.url, cx));
        self.name_tooltip.show(name_wanted, self.name_origin.get(), 0., window, cx);
        self.url_tooltip.show(url_wanted, self.url_origin.get(), 0., window, cx);
        div().size_full().child(form)
    }
}
