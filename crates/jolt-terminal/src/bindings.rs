//! The part of libghostty-vt's C interface that Jolt uses (`include/ghostty/vt`). A test compares it with what the library says about
//! its types.

use std::ffi::{c_char, c_int, c_void};

/// Something of the library that is only passed back to it.
pub type Handle = *mut c_void;

pub type WritePty = extern "C" fn(Handle, *mut c_void, *const u8, usize);
pub type Bell = extern "C" fn(Handle, *mut c_void);
pub type Name = extern "C" fn(Handle, *mut c_void) -> Text;
pub type AskSize = extern "C" fn(Handle, *mut c_void, *mut SizeReport) -> bool;
pub type AskScheme = extern "C" fn(Handle, *mut c_void, *mut c_int) -> bool;
pub type ReportProgress = extern "C" fn(Handle, *mut c_void, *const ProgressReport);
pub type WriteClipboard = extern "C" fn(Handle, *mut c_void, *const ClipboardWrite);

/// `GhosttyString`: borrowed bytes.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Text {
    pub start: *const u8,
    pub len: usize,
}

impl Text {
    pub const NONE: Self = Self { start: std::ptr::null(), len: 0 };

    /// # Safety
    ///
    /// The library's value has to be valid still.
    pub unsafe fn bytes<'a>(self) -> &'a [u8] {
        if self.start.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(self.start, self.len) } }
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self { start: text.as_ptr(), len: text.len() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Point {
    pub tag: c_int,
    pub value: PointValue,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union PointValue {
    pub coordinate: Coordinate,
    pub size: [u64; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Coordinate {
    pub x: u16,
    pub y: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GridRef {
    pub node: *mut c_void,
    pub x: u16,
    pub y: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Style {
    pub foreground: StyleColor,
    pub background: StyleColor,
    pub underline: StyleColor,
    pub flags: u16,
    pub reserved: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct StyleColor {
    pub tag: u8,
    /// The number of a colour of the palette, or red, green and blue.
    pub value: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Mode {
    /// The number of a DEC private mode.
    pub mode: u16,
    pub value: bool,
}

#[repr(C)]
pub struct SizeReport {
    pub rows: u16,
    pub columns: u16,
    pub cell_width: u32,
    pub cell_height: u32,
}

#[repr(C)]
pub struct ProgressReport {
    pub state: c_int,
    /// -1 if the program named none.
    pub progress: i8,
}

#[repr(C)]
pub struct ClipboardWrite {
    pub location: c_int,
    pub contents: *const ClipboardContent,
    pub contents_len: usize,
    pub name: Text,
    pub granted: bool,
    pub can_remember: bool,
    pub ctx: *mut c_void,
    pub reply: extern "C" fn(*const ClipboardWrite, *const ClipboardReply),
}

#[repr(C)]
pub struct ClipboardContent {
    pub mime: Text,
    pub data: Text,
}

#[repr(C)]
pub struct ClipboardReply {
    pub size: usize,
    pub result: c_int,
    pub remember: bool,
}

#[repr(C)]
pub struct MouseSize {
    pub size: usize,
    pub screen_width: u32,
    pub screen_height: u32,
    pub cell_width: u32,
    pub cell_height: u32,
    pub padding: [u32; 4],
}

#[repr(C)]
pub struct MousePosition {
    pub x: f32,
    pub y: f32,
}

macro_rules! values {
    ($($module:ident of $name:literal { $($value:ident = $number:literal),* $(,)? })*) => {
        $(pub mod $module { $(pub const $value: std::ffi::c_int = $number;)* })*

        #[cfg(test)]
        const VALUES: &[(&str, &str, i64)] = &[$($(($name, stringify!($value), $number)),*),*];
    };
}

values! {
    result of "GhosttyResult" { SUCCESS = 0, OUT_OF_SPACE = -3 }
    option of "GhosttyTerminalOption" {
        USERDATA = 1, WRITE_PTY = 2, BELL = 3, XTVERSION = 5, SIZE = 7, COLOR_SCHEME = 8, COLOR_FOREGROUND = 12, COLOR_BACKGROUND = 13,
        COLOR_PALETTE = 15, KITTY_IMAGE_STORAGE_LIMIT = 16, DEFAULT_CURSOR_STYLE = 23, DEFAULT_CURSOR_BLINK = 24, GLYPH_PROTOCOL = 25,
        CLIPBOARD_WRITE = 27, SCROLLBACK_MAX_BYTES = 28, PROGRESS_REPORT = 31, TERMINFO_NAME = 38, CLIPBOARD_WRITE_MAX_BYTES = 40,
        RESIZE_PULL_SCROLLBACK = 41,
    }
    data of "GhosttyTerminalData" {
        COLS = 1, ROWS = 2, CURSOR_X = 3, CURSOR_Y = 4, ACTIVE_SCREEN = 6, CURSOR_VISIBLE = 7, TITLE = 12, SCROLLBACK_ROWS = 15,
        COLOR_PALETTE = 21, COLOR_PALETTE_DEFAULT = 25, MODE = 37,
    }
    point of "GhosttyPointTag" { ACTIVE = 0, SCREEN = 2, HISTORY = 3 }
    cell of "GhosttyCellData" {
        CODEPOINT = 1, CONTENT_TAG = 2, WIDE = 3, STYLE_ID = 6, HAS_HYPERLINK = 7, COLOR_PALETTE = 10, COLOR_RGB = 11,
    }
    content of "GhosttyCellContentTag" { CODEPOINT_GRAPHEME = 1, BG_COLOR_PALETTE = 2, BG_COLOR_RGB = 3 }
    wide of "GhosttyCellWide" { WIDE = 1, SPACER_TAIL = 2 }
    row of "GhosttyRowData" { WRAP = 1 }
    color of "GhosttyStyleColorTag" { PALETTE = 1, RGB = 2 }
    state of "GhosttyRenderStateData" { DIRTY = 3, ROW_ITERATOR = 4, CURSOR_VISUAL_STYLE = 10, CURSOR_BLINKING = 12 }
    state_option of "GhosttyRenderStateOption" { DIRTY = 1 }
    dirty of "GhosttyRenderStateDirty" { FALSE = 0, FULL = 2 }
    state_row of "GhosttyRenderStateRowData" { DIRTY = 1 }
    state_row_option of "GhosttyRenderStateRowOption" { DIRTY = 1 }
    cursor of "GhosttyCursorStyle" { BAR = 0, BLOCK = 1, UNDERLINE = 2 }
    scheme of "GhosttyColorScheme" { LIGHT = 0, DARK = 1 }
    progress of "GhosttyTerminalProgressState" { REMOVE = 0, SET = 1, ERROR = 2, INDETERMINATE = 3, PAUSE = 4 }
    clipboard of "GhosttyClipboardLocation" { STANDARD = 0, SELECTION = 1, PRIMARY = 2 }
    clipboard_result of "GhosttyClipboardWriteResult" { SUCCESS = 0, DENIED = 1, UNSUPPORTED = 2, INVALID_DATA = 4 }
    key_option of "GhosttyKeyEncoderOption" { MACOS_OPTION_AS_ALT = 7 }
    option_as_alt of "GhosttyOptionAsAlt" { FALSE = 0, TRUE = 1 }
    mouse_option of "GhosttyMouseEncoderOption" { SIZE = 3, ANY_BUTTON_PRESSED = 4 }
}

/// Modes that programs set, by their numbers (`modes.h`).
pub mod mode {
    pub const MOUSE_X10: u16 = 9;
    pub const MOUSE_NORMAL: u16 = 1000;
    pub const MOUSE_BUTTON: u16 = 1002;
    pub const MOUSE_ANY: u16 = 1003;
    pub const FOCUS: u16 = 1004;
    pub const ALTERNATE_SCROLL: u16 = 1007;
    pub const BRACKETED_PASTE: u16 = 2004;
    pub const SYNCHRONIZED_OUTPUT: u16 = 2026;
    pub const REPORT_COLOR_SCHEME: u16 = 2031;
}

/// `GhosttyStyleFlags`.
pub mod flag {
    pub const BOLD: u16 = 1;
    pub const ITALIC: u16 = 1 << 1;
    pub const FAINT: u16 = 1 << 2;
    pub const BLINK: u16 = 1 << 3;
    pub const INVERSE: u16 = 1 << 4;
    pub const INVISIBLE: u16 = 1 << 5;
    pub const STRIKETHROUGH: u16 = 1 << 6;
    pub const OVERLINE: u16 = 1 << 7;
    pub const UNDERLINE_SHIFT: u16 = 8;
    pub const UNDERLINE_MASK: u16 = 0b111;
}

unsafe extern "C" {
    pub fn ghostty_terminal_new(allocator: *const c_void, terminal: *mut Handle, columns: u16, rows: u16) -> c_int;
    pub fn ghostty_terminal_free(terminal: Handle);
    pub fn ghostty_terminal_resize(terminal: Handle, columns: u16, rows: u16, cell_width: u32, cell_height: u32) -> c_int;
    pub fn ghostty_terminal_set(terminal: Handle, option: c_int, value: *const c_void) -> c_int;
    pub fn ghostty_terminal_get(terminal: Handle, data: c_int, out: *mut c_void) -> c_int;
    pub fn ghostty_terminal_vt_write(terminal: Handle, bytes: *const u8, len: usize);
    pub fn ghostty_terminal_grid_ref(terminal: Handle, point: Point, out: *mut GridRef) -> c_int;
    pub fn ghostty_terminal_grid_ref_track(terminal: Handle, point: Point, out: *mut Handle) -> c_int;
    pub fn ghostty_tracked_grid_ref_free(tracked: Handle);
    pub fn ghostty_tracked_grid_ref_set(tracked: Handle, terminal: Handle, point: Point) -> c_int;
    pub fn ghostty_tracked_grid_ref_point(tracked: Handle, tag: c_int, out: *mut Coordinate) -> c_int;

    pub fn ghostty_grid_ref_cell(at: *const GridRef, out: *mut u64) -> c_int;
    pub fn ghostty_grid_ref_row(at: *const GridRef, out: *mut u64) -> c_int;
    pub fn ghostty_grid_ref_style(at: *const GridRef, out: *mut Style) -> c_int;
    pub fn ghostty_grid_ref_graphemes(at: *const GridRef, buffer: *mut u32, len: usize, written: *mut usize) -> c_int;
    pub fn ghostty_grid_ref_hyperlink_uri(at: *const GridRef, buffer: *mut u8, len: usize, written: *mut usize) -> c_int;
    pub fn ghostty_cell_get(cell: u64, data: c_int, out: *mut c_void) -> c_int;
    pub fn ghostty_row_get(row: u64, data: c_int, out: *mut c_void) -> c_int;

    pub fn ghostty_render_state_new(allocator: *const c_void, state: *mut Handle) -> c_int;
    pub fn ghostty_render_state_free(state: Handle);
    pub fn ghostty_render_state_update(state: Handle, terminal: Handle) -> c_int;
    pub fn ghostty_render_state_get(state: Handle, data: c_int, out: *mut c_void) -> c_int;
    pub fn ghostty_render_state_set(state: Handle, option: c_int, value: *const c_void) -> c_int;
    pub fn ghostty_render_state_row_iterator_new(allocator: *const c_void, rows: *mut Handle) -> c_int;
    pub fn ghostty_render_state_row_iterator_free(rows: Handle);
    pub fn ghostty_render_state_row_iterator_next(rows: Handle) -> bool;
    pub fn ghostty_render_state_row_get(rows: Handle, data: c_int, out: *mut c_void) -> c_int;
    pub fn ghostty_render_state_row_set(rows: Handle, option: c_int, value: *const c_void) -> c_int;

    pub fn ghostty_key_encoder_new(allocator: *const c_void, encoder: *mut Handle) -> c_int;
    pub fn ghostty_key_encoder_free(encoder: Handle);
    pub fn ghostty_key_encoder_set(encoder: Handle, option: c_int, value: *const c_void) -> c_int;
    pub fn ghostty_key_encoder_set_from_terminal(encoder: Handle, terminal: Handle) -> c_int;
    pub fn ghostty_key_encoder_encode(encoder: Handle, event: Handle, buffer: *mut u8, len: usize, written: *mut usize) -> c_int;
    pub fn ghostty_key_event_new(allocator: *const c_void, event: *mut Handle) -> c_int;
    pub fn ghostty_key_event_free(event: Handle);
    pub fn ghostty_key_event_set_action(event: Handle, action: c_int) -> c_int;
    pub fn ghostty_key_event_set_key(event: Handle, key: c_int) -> c_int;
    pub fn ghostty_key_event_set_mods(event: Handle, modifiers: u16) -> c_int;
    pub fn ghostty_key_event_set_consumed_mods(event: Handle, modifiers: u16) -> c_int;
    pub fn ghostty_key_event_set_composing(event: Handle, composing: bool) -> c_int;
    pub fn ghostty_key_event_set_utf8(event: Handle, text: Text) -> c_int;
    pub fn ghostty_key_event_set_unshifted_codepoint(event: Handle, codepoint: u32) -> c_int;

    pub fn ghostty_mouse_encoder_new(allocator: *const c_void, encoder: *mut Handle) -> c_int;
    pub fn ghostty_mouse_encoder_free(encoder: Handle);
    pub fn ghostty_mouse_encoder_set(encoder: Handle, option: c_int, value: *const c_void) -> c_int;
    pub fn ghostty_mouse_encoder_set_from_terminal(encoder: Handle, terminal: Handle) -> c_int;
    pub fn ghostty_mouse_encoder_encode(encoder: Handle, event: Handle, buffer: *mut u8, len: usize, written: *mut usize) -> c_int;
    pub fn ghostty_mouse_event_new(allocator: *const c_void, event: *mut Handle) -> c_int;
    pub fn ghostty_mouse_event_free(event: Handle);
    pub fn ghostty_mouse_event_set_action(event: Handle, action: c_int) -> c_int;
    pub fn ghostty_mouse_event_set_button(event: Handle, button: c_int) -> c_int;
    pub fn ghostty_mouse_event_clear_button(event: Handle) -> c_int;
    pub fn ghostty_mouse_event_set_mods(event: Handle, modifiers: u16) -> c_int;
    pub fn ghostty_mouse_event_set_position(event: Handle, position: MousePosition) -> c_int;

    pub fn ghostty_color_scheme_report_encode(scheme: c_int, buffer: *mut u8, len: usize, written: *mut usize) -> c_int;
    #[allow(dead_code, reason = "for the test")]
    pub fn ghostty_type_json() -> *const c_char;
}

#[cfg(test)]
mod tests {
    use std::ffi::CStr;
    use std::mem::offset_of;

    use serde_json::Value;

    use super::*;
    use crate::input::{Key, KeyAction, MouseAction, MouseButton};

    fn types() -> Value {
        let text = unsafe { CStr::from_ptr(ghostty_type_json()) };
        let mut all: Value = serde_json::from_slice(text.to_bytes()).expect("JSON");
        all["types"].take()
    }

    #[test]
    fn values_are_those_of_the_library() {
        let types = types();
        for (name, value, number) in VALUES {
            assert_eq!(types[name]["values"][value], *number, "{name} {value}");
        }
        let of = |name: &str, value: &str| types[name]["values"][value].as_i64();
        for (action, name) in [(KeyAction::Press, "PRESS"), (KeyAction::Release, "RELEASE"), (KeyAction::Repeat, "REPEAT")] {
            assert_eq!(of("GhosttyKeyAction", name), Some(action as i64), "{name}");
        }
        for (action, name) in [(MouseAction::Press, "PRESS"), (MouseAction::Release, "RELEASE"), (MouseAction::Motion, "MOTION")] {
            assert_eq!(of("GhosttyMouseAction", name), Some(action as i64), "{name}");
        }
        let buttons = [
            (MouseButton::Left, "LEFT"),
            (MouseButton::Right, "RIGHT"),
            (MouseButton::Middle, "MIDDLE"),
            (MouseButton::WheelUp, "FOUR"),
            (MouseButton::WheelDown, "FIVE"),
        ];
        for (button, name) in buttons {
            assert_eq!(of("GhosttyMouseButton", name), Some(button as i64), "{name}");
        }
        let keys = types["GhosttyKey"]["values"].as_object().expect("the keys");
        let same = |name: &str| name.replace('_', "").to_lowercase();
        for key in Key::ALL {
            let name = format!("{key:?}").to_lowercase();
            let found = keys.iter().find(|(other, _)| same(other) == name);
            assert_eq!(found.and_then(|(_, number)| number.as_i64()), Some(*key as i64), "{key:?}");
        }
    }

    #[test]
    fn bits_are_those_of_the_library() {
        let types = types();
        let bit = |name: &str, bit: &str| types[name]["bits"][bit]["lsb"].as_u64().map(|bit| 1u16 << bit);
        let flags = [
            ("bold", flag::BOLD),
            ("italic", flag::ITALIC),
            ("faint", flag::FAINT),
            ("blink", flag::BLINK),
            ("inverse", flag::INVERSE),
            ("invisible", flag::INVISIBLE),
            ("strikethrough", flag::STRIKETHROUGH),
            ("overline", flag::OVERLINE),
            ("underline", 1 << flag::UNDERLINE_SHIFT),
        ];
        for (name, value) in flags {
            assert_eq!(bit("GhosttyStyleFlags", name), Some(value), "{name}");
        }
        assert_eq!(types["GhosttyStyleFlags"]["bits"]["underline"]["width"], flag::UNDERLINE_MASK.count_ones());
    }

    #[test]
    fn structs_are_those_of_the_library() {
        let types = types();
        macro_rules! check {
            ($type:ty as $name:literal: $($field:ident as $other:literal),*) => {
                assert_eq!(types[$name]["size"], size_of::<$type>(), $name);
                $(assert_eq!(types[$name]["fields"][$other]["offset"], offset_of!($type, $field), "{} {}", $name, $other);)*
            };
        }
        check!(Text as "GhosttyString": start as "ptr", len as "len");
        check!(Point as "GhosttyPoint": tag as "tag", value as "value");
        check!(Coordinate as "GhosttyPointCoordinate": x as "x", y as "y");
        check!(GridRef as "GhosttyGridRef": node as "node", x as "x", y as "y");
        check!(Style as "GhosttyStyle": foreground as "fg_color", background as "bg_color", underline as "underline_color", flags as "flags");
        check!(StyleColor as "GhosttyStyleColor": tag as "tag", value as "value");
        check!(Mode as "GhosttyTerminalModeConfig": mode as "mode", value as "value");
        check!(SizeReport as "GhosttySizeReportSize": rows as "rows", columns as "columns", cell_width as "cell_width", cell_height as "cell_height");
        check!(ProgressReport as "GhosttyTerminalProgressReport": state as "state", progress as "progress");
        check!(ClipboardWrite as "GhosttyClipboardWrite": location as "location", contents as "contents", contents_len as "contents_len", reply as "reply");
        check!(ClipboardContent as "GhosttyClipboardContent": mime as "mime", data as "data");
        check!(ClipboardReply as "GhosttyClipboardWriteReply": size as "size", result as "result", remember as "remember");
        check!(MouseSize as "GhosttyMouseEncoderSize": size as "size", screen_width as "screen_width", cell_width as "cell_width", padding as "padding_top");
        check!(MousePosition as "GhosttyMousePosition": x as "x", y as "y");
    }
}
