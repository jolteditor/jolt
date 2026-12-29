//! Paths of the bundled New UI ("expui") icons, grouped like IntelliJ's `ExpUiIcons`.

macro_rules! icons {
    ($($group:ident { $($name:ident = $path:literal),* $(,)? })*) => {
        $(pub mod $group {
            $(pub const $name: &str = $path;)*
        })*

        /// Every path above, for tests and preloading.
        pub const ALL: &[&str] = &[$($($group::$name,)*)*];
    };
}

icons! {
    toolwindows {
        PROJECT = "expui/toolwindows/project@20x20.svg",
        COMMIT = "expui/toolwindows/commit@20x20.svg",
        STRUCTURE = "expui/toolwindows/structure@20x20.svg",
        BOOKMARKS = "expui/toolwindows/bookmarks@20x20.svg",
        VCS = "expui/toolwindows/vcs@20x20.svg",
        SERVICES = "expui/toolwindows/services@20x20.svg",
        RUN = "expui/toolwindows/run@20x20.svg",
        DEBUG = "expui/toolwindows/debug@20x20.svg",
        PROBLEMS = "expui/toolwindows/problems@20x20.svg",
        NOTIFICATIONS = "expui/toolwindows/notifications@20x20.svg",
        FIND = "expui/toolwindows/find@20x20.svg",
        BUILD = "expui/toolwindows/build@20x20.svg",
        TODO = "expui/toolwindows/todo@20x20.svg",
        ASK_AI = "expui/toolwindows/toolWindowAskAI@20x20.svg",
        TERMINAL = "expui/toolwindow/terminal@20x20.svg",
    }
    general {
        SEARCH = "expui/general/search.svg",
        SEARCH_20 = "expui/general/search@20x20.svg",
        LAYOUT = "expui/general/layout.svg",
        CLOSE = "expui/general/close.svg",
        SETTINGS = "expui/general/settings.svg",
        SETTINGS_20 = "expui/general/settings@20x20.svg",
        WINDOWS_MENU_20 = "expui/general/windowsMenu@20x20.svg",
        MORE_HORIZONTAL_20 = "expui/general/moreHorizontal@20x20.svg",
        VCS = "expui/general/vcs.svg",
        CHEVRON_DOWN = "expui/general/chevronDown.svg",
        CHEVRON_DOWN_LARGE = "expui/general/chevronDownLarge.svg",
        CHEVRON_RIGHT = "expui/general/chevronRight.svg",
        CHEVRON_UP = "expui/general/chevronUp.svg",
        ADD = "expui/general/add.svg",
        REMOVE = "expui/general/remove.svg",
        PIN = "expui/general/pin.svg",
        PIN_SELECTED = "expui/general/pinSelected.svg",
        DROPDOWN = "expui/general/dropdown.svg",
        MORE_VERTICAL = "expui/general/moreVertical.svg",
        MORE_HORIZONTAL = "expui/general/moreHorizontal.svg",
        DELETE = "expui/general/delete.svg",
        HIDE = "expui/general/hide.svg",
        OPEN_IN_TOOL_WINDOW = "expui/general/openInToolWindow.svg",
        LOCATE = "expui/general/locate.svg",
        EXPAND_ALL = "expui/general/expandAll.svg",
        COLLAPSE_ALL = "expui/general/collapseAll.svg",
        CLOSE_SMALL = "expui/general/closeSmall.svg",
        CLOSE_SMALL_HOVERED = "expui/general/closeSmallHovered.svg",
    }
    actions {
        // `ToolWindowMoveAction.Anchor.getIcon` (`AllIcons.Actions.MoveTo*`).
        MOVE_TO_LEFT_TOP = "expui/actions/moveToLeftTop.svg",
        MOVE_TO_LEFT_BOTTOM = "expui/actions/moveToLeftBottom.svg",
        MOVE_TO_BOTTOM_LEFT = "expui/actions/moveToBottomLeft.svg",
        MOVE_TO_BOTTOM_RIGHT = "expui/actions/moveToBottomRight.svg",
        MOVE_TO_RIGHT_BOTTOM = "expui/actions/moveToRightBottom.svg",
        MOVE_TO_RIGHT_TOP = "expui/actions/moveToRightTop.svg",
        MOVE_TO_LEFT = "expui/actions/moveToLeft.svg",
        MOVE_TO_LEFT_SIDE_BY_SIDE = "expui/actions/moveToLeftSideBySide.svg",
        MOVE_TO_RIGHT = "expui/actions/moveToRight.svg",
        MOVE_TO_RIGHT_SIDE_BY_SIDE = "expui/actions/moveToRightSideBySide.svg",
        COLORS = "actions/colors.svg",
    }
    run {
        RUN = "expui/run/run.svg",
        DEBUG = "expui/run/debug.svg",
        BUILD = "expui/run/widget/build.svg",
    }
    nodes {
        FOLDER = "expui/nodes/folder.svg",
        TAB_ALERT = "expui/nodes/tabAlert.svg",
        MODULE = "expui/nodes/module.svg",
        WORD = "expui/nodes/word.svg",
        METHOD = "expui/nodes/method.svg",
        FUNCTION = "expui/nodes/function.svg",
        CLASS = "expui/nodes/class.svg",
        FIELD = "expui/nodes/field.svg",
        VARIABLE = "expui/nodes/variable.svg",
        INTERFACE = "expui/nodes/interface.svg",
        PROPERTY = "expui/nodes/property.svg",
        ENUM = "expui/nodes/enum.svg",
        TEMPLATE = "expui/nodes/template.svg",
        CONSTANT = "expui/nodes/constant.svg",
        TYPE = "expui/nodes/type.svg",
        PACKAGE = "expui/nodes/package.svg",
        PARAMETER = "expui/nodes/parameter.svg",
        MODULE_8X8 = "expui/nodes/module8x8.svg",
        SOURCE_ROOT = "expui/nodes/sourceRoot.svg",
        EXCLUDE_ROOT = "expui/nodes/excludeRoot.svg",
        EXCLUDED_FROM_COMPILE = "nodes/excludedFromCompile.svg",
        ERROR_MARK = "nodes/errorMark.svg",
    }
    file_types {
        TEXT = "expui/fileTypes/text.svg",
        UNKNOWN = "expui/fileTypes/unknown.svg",
        JSON_OBJECT = "expui/json/object.svg",
        ANY_TYPE = "expui/fileTypes/anyType.svg",
        JSON = "expui/fileTypes/json.svg",
        TOML = "expui/fileTypes/toml.svg",
        MARKDOWN = "expui/fileTypes/markdown.svg",
        XML = "expui/fileTypes/xml.svg",
        YAML = "expui/fileTypes/yaml.svg",
        GITIGNORE = "expui/fileTypes/gitignore.svg",
        IGNORED = "expui/fileTypes/ignored.svg",
        SHELL = "expui/fileTypes/shell.svg",
        SCRATCH = "expui/fileTypes/scratch.svg",
        HTML = "expui/fileTypes/html.svg",
        CSS = "expui/fileTypes/css.svg",
        JAVASCRIPT = "expui/fileTypes/javaScript.svg",
        TYPESCRIPT = "expui/fileTypes/typeScript.svg",
        JAVA = "expui/fileTypes/java.svg",
        PROPERTIES = "expui/fileTypes/properties.svg",
        IMAGE = "expui/fileTypes/image.svg",
        ARCHIVE = "expui/fileTypes/archive.svg",
        CONFIG = "expui/fileTypes/config.svg",
        EDITOR_CONFIG = "expui/fileTypes/editorConfig.svg",
        PYTHON = "com/jetbrains/python/parser/expui/python.svg",
        C = "expui/fileTypes/c.svg",
        CPP = "expui/fileTypes/cpp.svg",
        C_SHARP = "expui/fileTypes/Csharp.svg",
        GO = "language/go.svg",
        PHP = "language/php.svg",
        RUBY = "language/ruby.svg",
        RUST = "language/rust.svg",
    }
}
