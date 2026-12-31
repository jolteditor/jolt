// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/toolwindow/impl/TerminalToolWindowTabsManagerImpl.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/toolwindow/impl/TerminalTabCloseListenerImpl.kt

//! The Terminal tool window. Its terminals run in processes of the project's worker, and keep running when Jolt or the project
//! is closed.

pub(crate) mod closing;
mod keys;
pub(crate) mod links;
mod palette;
mod rows;
mod scrolling;
mod search;
mod selection;
mod view;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Window, div,
};
use jolt_protocol::{ListTerminals, StopTerminal};
use jolt_ui::popup_menu::ActionTexts;
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

pub use keys::{ACTIONS, KEY_CONTEXT, is_allowed};
pub(crate) use view::{TerminalEvent, TerminalView};

use crate::contents::{Content, ContentManager, Contents};
use crate::workers::{self, NewSession};
use view::Source;

pub(crate) enum TerminalViewsEvent {
    /// Give the focus to the selected tab.
    Focus,
    /// A tab was closed, and another one is selected.
    Closed,
    /// The last tab was closed.
    Hide,
    /// Ask whether to close a tab whose shell runs a program.
    AskToClose(Entity<TerminalView>),
    ContextMenu(Entity<TerminalView>, gpui::Point<gpui::Pixels>),
    /// A link to a file or a folder was opened.
    Open(links::Target),
    /// Ask for a new name of a tab.
    Rename(usize),
    FocusEditor,
}

pub(crate) struct TerminalViews {
    root: MachinePathBuf,
    contents: Contents<TerminalView>,
    /// Whether the terminals that were running when the project was opened have their tabs.
    is_restored: bool,
    /// The tool window was shown before that.
    is_shown: bool,
}

impl EventEmitter<TerminalViewsEvent> for TerminalViews {}

impl TerminalViews {
    pub fn new(root: &MachinePath, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self { root: root.to_path_buf(), contents: Contents::new(cx), is_restored: false, is_shown: false };
        this.restore(window, cx);
        cx.observe_global_in::<NewSession>(window, |this, window, cx| {
            if !this.is_restored && NewSession::concerns(&this.root, cx) {
                this.restore(window, cx);
            }
        })
        .detach();
        this
    }

    /// Adds tabs for the project's running terminals.
    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = workers::ask(&self.root, |project| ListTerminals { project: Some(project) }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(mut terminals) = answer.await else { return };
            terminals.sort_by_key(|terminal| terminal.started_at);
            this.update_in(cx, |this, window, cx| {
                if std::mem::replace(&mut this.is_restored, true) {
                    return;
                }
                for terminal in terminals {
                    this.add(Source::Running(terminal.id), Some(terminal.name).filter(|name| !name.is_empty()), window, cx);
                }
                this.contents.selected = 0;
                if this.is_shown {
                    this.shown(window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `TerminalToolWindowInitializer`: when the tool window is shown without tabs, a terminal is started.
    pub fn shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_shown = true;
        if self.is_restored && self.contents.tabs.is_empty() {
            self.new_tab(None, window, cx);
        }
    }

    /// `createNewTab`. The shell starts in `folder` or the folder of that file, or else in the project's.
    pub fn new_tab(&mut self, folder: Option<MachinePathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.add(Source::New(folder.unwrap_or_else(|| self.root.clone())), None, window, cx);
        cx.emit(TerminalViewsEvent::Focus);
    }

    fn add(&mut self, source: Source, name: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let default_name = self.unique_name(cx);
        let view = cx.new(|cx| TerminalView::new(&root, source, default_name.clone(), window, cx));
        let events = cx.subscribe_in(&view, window, Self::view_event);
        let title = name.map_or(default_name, SharedString::from);
        self.contents.push(Content { view, title, pinned: false, _events: events });
        cx.notify();
    }

    /// `createDefaultTabName`, and `UniqueNameGenerator`: "Local", then "Local (2)". On a server, it is the server's name.
    fn unique_name(&self, cx: &Context<Self>) -> SharedString {
        let default = default_name(&self.root.machine(), cx);
        let is_free = |name: &SharedString| self.contents.tabs.iter().all(|tab| tab.title != *name);
        let numbered = (2..).map(|number| SharedString::from(format!("{default} ({number})")));
        std::iter::once(default.clone()).chain(numbered).find(is_free).expect("a free number")
    }

    /// Whether there is surely no terminal of the project.
    fn has_none(&self) -> bool {
        self.is_restored && self.contents.tabs.is_empty()
    }

    fn title_of(&self, id: &str, cx: &App) -> Option<SharedString> {
        self.contents.tabs.iter().find(|tab| tab.view.read(cx).id() == Some(id)).map(|tab| tab.title.clone())
    }

    fn view_event(&mut self, view: &Entity<TerminalView>, event: &TerminalEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.contents.position(view) else { return };
        match event {
            TerminalEvent::Exited => self.close_now(index, cx),
            TerminalEvent::NewTab => self.new_tab(None, window, cx),
            TerminalEvent::Renamed => {
                self.contents.tabs[index].title = view.read(cx).title().clone();
                cx.notify();
            }
            TerminalEvent::Perform("move-left") => self.move_tab(index, index.checked_sub(1), cx),
            TerminalEvent::Perform("move-right") => self.move_tab(index, Some(index + 1), cx),
            TerminalEvent::Perform("rename") => cx.emit(TerminalViewsEvent::Rename(index)),
            TerminalEvent::Perform(_) => cx.emit(TerminalViewsEvent::FocusEditor),
            TerminalEvent::Close => self.close(index, cx),
            TerminalEvent::Open(target) => cx.emit(TerminalViewsEvent::Open(target.clone())),
            TerminalEvent::ContextMenu(position) => cx.emit(TerminalViewsEvent::ContextMenu(view.clone(), *position)),
        }
    }

    /// `MoveTerminalToolwindowTabLeftRightAction`: a tab changes places with the one beside it.
    fn move_tab(&mut self, from: usize, to: Option<usize>, cx: &mut Context<Self>) {
        let Some(to) = to.filter(|to| *to < self.contents.tabs.len()) else { return };
        self.contents.tabs.swap(from, to);
        if self.contents.selected == from {
            self.contents.selected = to;
        } else if self.contents.selected == to {
            self.contents.selected = from;
        }
        cx.notify();
    }

    pub fn rename(&mut self, view: &Entity<TerminalView>, name: String, cx: &mut Context<Self>) {
        let Some(index) = self.contents.position(view) else { return };
        self.contents.tabs[index].title = name.clone().into();
        view.update(cx, |view, _| view.rename(name));
        cx.notify();
    }

    /// Closes a tab and ends its programs.
    pub fn close_view(&mut self, view: &Entity<TerminalView>, cx: &mut Context<Self>) {
        if let Some(index) = self.contents.position(view) {
            self.close_now(index, cx);
        }
    }
}

fn default_name(machine: &Machine, cx: &App) -> SharedString {
    match machine {
        Machine::Server(name) => SharedString::from(name.to_string()),
        Machine::Local => {
            ActionTexts::message("messages.TerminalBundle", "local.terminal.default.name", &[], cx).unwrap_or_else(|| "Local".into())
        }
    }
}

impl ContentManager for TerminalViews {
    type View = TerminalView;

    fn contents(&self) -> &Contents<TerminalView> {
        &self.contents
    }

    fn contents_mut(&mut self) -> &mut Contents<TerminalView> {
        &mut self.contents
    }

    fn closed(&mut self, tab: Content<TerminalView>, cx: &mut Context<Self>) {
        if let Some(id) = tab.view.read(cx).id().map(str::to_owned) {
            // Without an effect if the shell has exited.
            drop(workers::change(&self.root, |_| StopTerminal { id }, &Default::default(), cx));
        }
        cx.emit(TerminalViewsEvent::Closed);
    }

    fn emptied(&mut self, cx: &mut Context<Self>) {
        cx.emit(TerminalViewsEvent::Hide);
    }

    fn has_pins(&self) -> bool {
        false
    }

    /// `TerminalTabCloseListenerImpl.shouldConfirmClosing`.
    fn close(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.contents.tabs.get(index) else { return };
        if tab.view.read(cx).runs_program() {
            cx.emit(TerminalViewsEvent::AskToClose(tab.view.clone()));
        } else {
            self.close_now(index, cx);
        }
    }
}

impl Render for TerminalViews {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(self.contents.selected().map(|tab| tab.view.clone()))
    }
}
