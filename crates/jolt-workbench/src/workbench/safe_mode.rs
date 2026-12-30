//! A project in safe mode, which the user doesn't trust (yet): what its tool windows say instead of what they can't show, and when
//! the user is asked.

use gpui::{
    AnyElement, AppContext as _, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, Window, div,
};
use jolt_protocol::{GitOrigin, ReadGitOrigin};
use jolt_settings::trusted_projects;
use jolt_ui::ActiveTheme as _;
use jolt_ui::current_theme::window as window_theme;
use jolt_ui::status_text::{StatusLine, status_lines};
use jolt_ui::wrapped_text::{self, Run};

use super::{VCS_TOOL_WINDOW, Workbench, layout};
use crate::main_toolbar::{self, ToolbarWidget};
use crate::project_sidebar;
use crate::trusted_projects::{Closed, TrustPopup};
use crate::workers;

impl Workbench {
    /// What the tool window says in safe mode if it has nothing to show there.
    pub(super) fn off_in_safe_mode(&self, id: &str) -> Option<&'static str> {
        let text = match id {
            "Commit" => "Commit is not available in safe mode",
            VCS_TOOL_WINDOW => "Git is not available in safe mode",
            layout::PROBLEMS => "Language servers are disabled in safe mode",
            _ => return None,
        };
        (!self.trusted).then_some(text)
    }

    /// `text` in the tool window `id`, with a link that asks whether the project is trusted.
    pub(super) fn render_off(&self, id: &str, text: &'static str, cx: &Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let link = if self.is_worktree { "Trust Worktree\u{2026}" } else { "Trust Project\u{2026}" };
        let content = jolt_ui::size_aware(move |size, window, cx| {
            let theme = cx.theme();
            let run = Run::new(text, jolt_ui::fonts::ui_font(&theme.ui_font_family), window_theme::info_foreground(theme));
            // Unlike IntelliJ's it goes on in the next line where there is no room.
            let width = f32::from(size.width) - 2. * jolt_ui::status_text::preferred_width("", window, cx);
            let wrapped = wrapped_text::layout(&[run], width, theme.ui_font_size, false, window, cx);
            let line =
                |line: &wrapped_text::Line| line.pieces.iter().map(|piece| piece.text.as_ref()).collect::<String>().trim().to_owned();
            let mut lines: Vec<_> = wrapped.iter().map(|shown| StatusLine::text(line(shown), cx)).collect();
            let this = this.clone();
            let ask =
                move |window: &mut Window, cx: &mut gpui::App| _ = this.update(cx, |this, cx| this.ask_whether_trusted(false, window, cx));
            lines.push(StatusLine::link(link, ask, cx));
            status_lines(lines, size.map(f32::from), true, window, cx)
        });
        let panel = div().relative().size_full().overflow_hidden().font_weight(FontWeight::NORMAL);
        let panel = match self.focus_handles.get(id) {
            Some(handle) => panel.track_focus(handle),
            None => panel,
        };
        panel.child(content).into_any_element()
    }

    pub(crate) fn is_trusted(&self) -> bool {
        self.trusted
    }

    /// Whether the user hasn't been asked yet.
    pub(super) fn is_new(&self) -> bool {
        !self.trusted && trusted_projects::is_new(&self.root)
    }

    /// Asks whether the project is trusted when the user looks at it for the first time.
    pub(super) fn ask_once(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let can_ask = |this: &Self, window: &Window, cx: &Context<Self>| {
            this.is_new() && this.is_in_front(cx) && window.is_window_active() && !jolt_ui::dialog::has_modal(cx)
        };
        if !can_ask(self, window, cx) {
            return;
        }
        // The popup is under "Safe Mode", which has its place once it is painted. A window that nobody sees paints nothing, and the
        // project can be closed in the meantime.
        let this = cx.weak_entity();
        window.on_next_frame(move |window, cx| {
            let painted = this.clone();
            window.on_next_frame(move |window, cx| {
                let ask = |this: &mut Self, cx: &mut Context<Self>| {
                    if can_ask(this, window, cx) {
                        trusted_projects::set_asked(&this.root, cx);
                        this.ask_whether_trusted(true, window, cx);
                    }
                };
                painted.update(cx, ask).ok();
            });
            this.update(cx, |_, cx| cx.notify()).ok();
        });
    }

    /// Asks whether the project is trusted, under "Safe Mode" in the toolbar if that shows. The popup opens `by_itself` only the first
    /// time.
    pub(crate) fn ask_whether_trusted(&mut self, by_itself: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.trusted || self.trust_popup.is_some() {
            return;
        }
        // From a floating tool window: the popup is the frame's.
        if window.window_handle() != self.main_window {
            let (this, frame) = (cx.weak_entity(), self.main_window);
            return cx.defer(move |cx| {
                let ask = frame.update(cx, |_, window, cx| {
                    window.activate_window();
                    this.update(cx, |this, cx| this.ask_whether_trusted(by_itself, window, cx)).ok();
                });
                if let Err(error) = ask {
                    log::error!("cannot ask whether the project is trusted: {error}");
                }
            });
        }
        let origin = workers::ask(&self.root, |folder| ReadGitOrigin { folder }, cx);
        match workers::in_time(origin, cx) {
            Ok(origin) => self.open_trust_popup(origin.unwrap_or_default(), by_itself, window, cx),
            Err(origin) => cx
                .spawn_in(window, async move |this, cx| {
                    let origin = origin.await.unwrap_or_default();
                    this.update_in(cx, |this, window, cx| this.open_trust_popup(origin, by_itself, window, cx)).ok();
                })
                .detach(),
        }
    }

    fn open_trust_popup(&mut self, origin: GitOrigin, by_itself: bool, window: &mut Window, cx: &mut Context<Self>) {
        // It may have taken a while to read.
        if self.trusted || self.trust_popup.is_some() {
            return;
        }
        let popup = cx.new(|cx| TrustPopup::new(self.root.clone(), origin, by_itself, cx));
        cx.subscribe_in(&popup, window, move |this, _, _: &Closed, window, cx| {
            this.trust_popup = None;
            this.toolbar.popup.take_if(|widget| *widget == ToolbarWidget::Vcs);
            // It has waited for the answer.
            if by_itself && this.is_in_front(cx) {
                project_sidebar::show_hint(window, cx);
            }
            cx.notify();
        })
        .detach();
        let widget = self.toolbar.branch_place.get();
        let place = widget.map(|widget| gpui::point(widget.left() + main_toolbar::popup_x_offset(cx.theme()), widget.bottom()));
        TrustPopup::open(&popup, place, window, cx);
        self.toolbar.popup = place.and(Some(ToolbarWidget::Vcs));
        self.trust_popup = Some(popup);
        cx.notify();
    }

    pub(super) fn close_trust_popup(&mut self, cx: &mut Context<Self>) {
        if let Some(popup) = self.trust_popup.take() {
            popup.update(cx, |_, cx| cx.emit(Closed));
        }
    }
}
