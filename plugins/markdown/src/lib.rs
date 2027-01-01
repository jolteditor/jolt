//! The required client component. Editing still goes through the native handlers.

wit_bindgen::generate!({ world: "client-plugin", path: "../../crates/jolt-plugins/wit" });

struct Markdown;

export!(Markdown);

impl Guest for Markdown {
    fn initialize() -> String {
        "markdown".into()
    }
}
