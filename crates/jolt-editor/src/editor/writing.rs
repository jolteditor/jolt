// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/editor/EditorModificationUtil.java
// - platform/platform-api/src/com/intellij/openapi/editor/actionSystem/EditorWriteActionHandler.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/DefaultRawTypedHandler.java

//! Whether a text may be changed: a viewer's never, and a write-protected file's once the user has agreed to make the file
//! writable. The change that led to the question is made after it.

use super::*;

/// EditorBundle `editing.viewer.hint`.
const VIEWER_HINT: &str = "This view is read-only";

/// Actions that say so in a viewer (`EditorWriteActionHandler.doExecute`, `CodeInsightAction.actionPerformedImpl`,
/// `CodeCompletionHandlerBase.invokeCompletion`).
const EDITS: &[&str] = &[
    "AutoIndentLines",
    "CodeCompletion",
    "SmartTypeCompletion",
    "CommentByBlockComment",
    "CommentByLineComment",
    "ConvertIndentsToSpaces",
    "ConvertIndentsToTabs",
    "$Delete",
    "EditorBackSpace",
    "EditorCompleteStatement",
    "EditorCutLineBackward",
    "EditorCutLineEnd",
    "EditorDelete",
    "EditorDeleteLine",
    "EditorDeleteToLineEnd",
    "EditorDeleteToLineStart",
    "EditorDeleteToWordEnd",
    "EditorDeleteToWordEndInDifferentHumpsMode",
    "EditorDeleteToWordStart",
    "EditorDeleteToWordStartInDifferentHumpsMode",
    "EditorDuplicate",
    "EditorDuplicateLines",
    "EditorEnter",
    "EditorHungryBackSpace",
    "EditorKillRegion",
    "EditorKillToWordEnd",
    "EditorKillToWordStart",
    "EditorReverseLines",
    "EditorSortLines",
    "EditorSplitLine",
    "EditorStartNewLine",
    "EditorStartNewLineBefore",
    "EditorToggleCase",
    "EditorTranspose",
    "EditorUniqueLines",
    "FillParagraph",
    "HippieBackwardCompletion",
    "HippieCompletion",
];

/// Actions that a viewer doesn't have (`isEnabledForCaret`, `DeleteProvider.canDeleteElement`).
const EDITS_OF_FILES: &[&str] = &[
    "$Cut",
    "$Paste",
    "EditorIndentLineOrSelection",
    "EditorIndentSelection",
    "EditorJoinLines",
    "EditorPasteFromX11",
    "EditorPasteSimple",
    "EditorTab",
    "EditorUnindentSelection",
    "ExpandLiveTemplateByTab",
    "ExpandLiveTemplateCustom",
    "ExtractMethod",
    "Generate",
    "Inline",
    "InsertLiveTemplate",
    "IntroduceConstant",
    "IntroduceField",
    "IntroduceVariable",
    "MoveElementLeft",
    "MoveElementRight",
    "MoveLineDown",
    "MoveLineUp",
    "MoveStatementDown",
    "MoveStatementUp",
    "OptimizeImports",
    "ReformatCode",
    "RenameElement",
    "ShowReformatFileDialog",
];

/// Whether an editor's file can be written, and whom to ask to make it so (`ReadonlyStatusHandler`).
pub trait WriteAccess {
    fn is_writable(&self) -> bool;
    /// Asks the user, if need be, and answers the editor by [`Editor::writing_answered`].
    fn ask(&self, editor: Entity<Editor>, window: &mut Window, cx: &mut App);
}

/// A change that waits for the answer.
type Change = Box<dyn FnOnce(&mut Editor, &mut Window, &mut Context<Editor>)>;

#[derive(Default)]
pub(super) struct Writing {
    pub(super) access: Option<Rc<dyn WriteAccess>>,
    waiting: Option<Change>,
    /// Whether the editor says why its file isn't writable after all.
    explains: bool,
}

impl Editor {
    /// Tells who knows about the file that the text is of; none for a text that is no file's.
    pub fn set_write_access(&mut self, access: Option<Rc<dyn WriteAccess>>) {
        self.writing.access = access;
    }

    /// Whether the text can't be changed before its file is made writable.
    pub(super) fn is_write_protected(&self) -> bool {
        self.writing.access.as_ref().is_some_and(|access| !access.is_writable())
    }

    /// Makes `change` if the text may be changed (`FileDocumentManager.requestWriting`): at once, or once the user has agreed
    /// to it.
    pub fn change_with_access(
        &mut self,
        change: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_writing(false, change, window, cx);
    }

    /// The same, and if it `explains` (`EditorModificationUtil.requestWriting`), the editor says why the file isn't writable.
    pub(super) fn request_writing(
        &mut self,
        explains: bool,
        change: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_write_protected() {
            self.writing.waiting = Some(Box::new(change));
            self.ask_for_access(explains, cx);
        } else {
            change(self, window, cx);
        }
    }

    /// Asks without a change to make after it.
    pub(super) fn ask_for_access(&mut self, explains: bool, cx: &mut Context<Self>) {
        let Some(access) = self.writing.access.clone() else { return };
        self.writing.explains = explains;
        let editor = cx.entity();
        // The question's window opens while nothing is updated.
        cx.defer(move |cx| {
            cx.with_window(editor.entity_id(), |window, cx| access.ask(editor.clone(), window, cx));
        });
    }

    /// The answer: makes the change that waits for it, or says why the file isn't writable.
    pub fn writing_answered(&mut self, answer: Result<(), String>, window: &mut Window, cx: &mut Context<Self>) {
        let change = self.writing.waiting.take();
        match answer {
            Ok(()) => {
                if let Some(change) = change {
                    change(self, window, cx);
                }
            }
            Err(reason) if self.writing.explains => self.information_hint(reason, cx),
            Err(_) => {}
        }
    }

    /// Whether the text may not be changed now. Where it may be once the user agrees, asks for that.
    pub(super) fn refuses_edit(&mut self, cx: &mut Context<Self>) -> bool {
        if self.programmatic {
            return false;
        }
        // A viewer takes its owner's edits only.
        if self.viewer {
            return true;
        }
        // Whoever changes the text asks first; this is for what doesn't.
        let is_protected = self.is_write_protected();
        if is_protected {
            self.ask_for_access(true, cx);
        }
        is_protected
    }

    /// `checkModificationAllowed`: a viewer says that it is one.
    pub(super) fn refuses_as_viewer(&mut self, cx: &mut Context<Self>) -> bool {
        let refuses = self.viewer && !self.one_line && !self.renderer_mode;
        if refuses {
            self.information_hint(VIEWER_HINT, cx);
        }
        refuses
    }

    /// Whether an action waits for an answer, or is refused.
    pub(super) fn action_waits(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let id = action.id.as_ref();
        let edits = EDITS.contains(&id);
        if edits && self.refuses_as_viewer(cx) {
            return true;
        }
        // `UndoRedo`, `CodeCompletionHandlerBase`.
        let explains = !matches!(id, "$Undo" | "$Redo" | "CodeCompletion" | "SmartTypeCompletion");
        let changes = edits
            // `PasteHandler`: there has to be something to paste.
            || EDITS_OF_FILES.contains(&id) && (!paste_text::pastes(id) || paste_text::text_to_paste(id, cx).is_some())
            // `UndoRedo.execute` asks if there is something to undo.
            || id == "$Undo" && !self.undo.is_empty() && self.last_command(false).is_none()
            || id == "$Redo" && !self.redo.is_empty() && self.last_command(true).is_none();
        if self.viewer || !changes || !self.is_write_protected() {
            return false;
        }
        let action = PerformAction { id: action.id.clone() };
        self.request_writing(explains, move |this, window, cx| this.perform(&action, window, cx), window, cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// A file that is made writable when asked, or not.
    struct File {
        writable: Cell<bool>,
        agrees: bool,
        asked: Cell<usize>,
    }

    impl WriteAccess for File {
        fn is_writable(&self) -> bool {
            self.writable.get()
        }

        fn ask(&self, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
            self.asked.set(self.asked.get() + 1);
            self.writable.set(self.agrees);
            let answer = if self.agrees { Ok(()) } else { Err("no".to_owned()) };
            editor.update(cx, |editor, cx| editor.writing_answered(answer, window, cx));
        }
    }

    /// The scheme's colors for the gutter and for files that can't be written, if it has them.
    #[gpui::test]
    fn a_protected_file_has_its_own_background(cx: &mut gpui::TestAppContext) {
        use jolt_theme::{Color, OwnColor};
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let file = Rc::new(File { writable: Cell::new(false), agrees: true, asked: Cell::new(0) });
        let window = cx.add_window(|window, cx| Editor::new(Arc::new(Document::from_text("ab")), window, cx));
        let (gutter, protected) = (Color::from_hex("102030").unwrap(), Color::from_hex("302010").unwrap());
        let mut backgrounds = |colored: bool, access: Option<Rc<dyn WriteAccess>>| {
            window
                .update(cx, |editor, window, cx| {
                    let mut scheme = (**cx.theme().editor_scheme()).clone();
                    if colored {
                        scheme.set_color("EDITOR_GUTTER_BACKGROUND", OwnColor::Defined(gutter));
                        scheme.set_color("READONLY_BACKGROUND", OwnColor::Defined(protected));
                    }
                    editor.set_scheme(Arc::new(scheme), cx);
                    editor.set_write_access(access);
                    (editor.background(cx), editor.frame(window, cx).colors.gutter_background)
                })
                .unwrap()
        };
        let plain = backgrounds(false, Some(file.clone()));
        assert_eq!(plain.0, plain.1);
        assert_eq!(backgrounds(true, None), (plain.0, hsla(gutter)));
        assert_eq!(backgrounds(true, Some(file.clone())), (hsla(protected), hsla(gutter)));
        file.writable.set(true);
        assert_eq!(backgrounds(true, Some(file)), (plain.0, hsla(gutter)));
    }

    fn typed(agrees: bool, cx: &mut gpui::TestAppContext) -> (String, usize) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let file = Rc::new(File { writable: Cell::new(false), agrees, asked: Cell::new(0) });
        let access = file.clone();
        let window = cx.add_window(|window, cx| {
            let mut editor = Editor::new(Arc::new(Document::from_text("ab")), window, cx);
            editor.set_write_access(Some(access));
            editor
        });
        for text in ["x", "y"] {
            window.update(cx, |editor, window, cx| editor.type_text(text, window, cx)).unwrap();
            cx.run_until_parked_with_frame();
        }
        let undo = PerformAction { id: "EditorDelete".into() };
        window.update(cx, |editor, window, cx| editor.perform(&undo, window, cx)).unwrap();
        cx.run_until_parked_with_frame();
        (window.update(cx, |editor, _, _| editor.document().contents()).unwrap(), file.asked.get())
    }

    #[gpui::test]
    fn a_change_is_made_once_the_file_is_writable(cx: &mut gpui::TestAppContext) {
        assert_eq!(typed(true, cx), ("xyb".into(), 1));
    }

    #[gpui::test]
    fn a_protected_file_keeps_its_text(cx: &mut gpui::TestAppContext) {
        assert_eq!(typed(false, cx), ("ab".into(), 3));
    }
}
