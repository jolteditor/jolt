//! What a module of `jolt-ui` says about itself: its documentation and its public methods, read from its source, which is
//! compiled into the gallery. So the gallery can't say anything else than the code does.

/// A module of `jolt-ui`, with its source.
#[derive(Clone, Copy)]
pub struct Module {
    pub name: &'static str,
    pub source: &'static str,
}

/// Modules of `jolt-ui` by name; `folder/mod` for one in a folder.
macro_rules! modules {
    ($($name:literal),* $(,)?) => {
        &[$($crate::source::Module { name: $name, source: include_str!(concat!("../../../jolt-ui/src/", $name, ".rs")) }),*]
    };
}
pub(crate) use modules;

/// A public function, or a type's method.
#[derive(Debug, PartialEq, Eq)]
pub struct Function {
    /// The type whose method it is.
    pub of: Option<String>,
    /// From its name on, on one line.
    pub signature: String,
    /// The first sentence of its documentation.
    pub summary: String,
}

impl Module {
    /// The module's documentation (`//!`), in Markdown.
    pub fn documentation(&self) -> String {
        let lines = self.source.lines().map_while(|line| (line.is_empty() || line.starts_with("//")).then_some(line));
        let lines = lines.filter_map(|line| line.strip_prefix("//!")).map(|line| line.strip_prefix(' ').unwrap_or(line));
        plain_links(&lines.collect::<Vec<_>>().join("\n"))
    }

    pub fn functions(&self) -> Vec<Function> {
        let (mut functions, mut documentation, mut of) = (Vec::new(), Vec::new(), None);
        let mut lines = self.source.lines();
        while let Some(line) = lines.next() {
            let code = line.trim_start();
            // The tests are at the end of a file.
            if code.starts_with("mod tests") {
                break;
            }
            if let Some(text) = code.strip_prefix("///") {
                documentation.push(text.trim());
                continue;
            }
            if code.starts_with("#[") {
                continue;
            }
            let indent = line.len() - code.len();
            if indent == 0 && code.starts_with("impl") {
                of = implemented(code);
            } else if indent == 0 && !code.is_empty() && !code.starts_with('}') {
                of = None;
            }
            if let Some(function) = code.strip_prefix("pub fn ").filter(|_| indent <= 4) {
                let mut signature = function.trim_end().to_owned();
                while !signature.ends_with(['{', ';', '}']) {
                    let Some(next) = lines.next() else { break };
                    signature = format!("{signature} {}", next.trim());
                }
                functions.push(Function {
                    of: of.clone(),
                    signature: tidy(signature.trim_end_matches(['{', ';']).trim_end()),
                    summary: plain_links(&first_sentence(&documentation.join(" "))),
                });
            }
            documentation.clear();
        }
        functions
    }
}

/// The type in `impl Type {`; none for a trait's implementation, whose methods aren't the type's own.
fn implemented(code: &str) -> Option<String> {
    let mut rest = code.strip_prefix("impl")?;
    if rest.starts_with('<') {
        let mut depth = 0;
        let end = rest.char_indices().find(|(_, c)| {
            depth += match c {
                '<' => 1,
                '>' => -1,
                _ => 0,
            };
            depth == 0
        })?;
        rest = &rest[end.0 + 1..];
    }
    if rest.contains(" for ") {
        return None;
    }
    let name = rest.trim_start().split(['<', ' ', '{']).next()?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// A signature without what every one of them repeats.
fn tidy(signature: &str) -> String {
    let mut tidied = signature.replace("( ", "(").replace(", )", ")");
    for (long, short) in [
        ("window: &mut Window, cx: &mut Context<Self>", ""),
        ("window: &mut Window, cx: &mut App", ""),
        ("window: &Window, cx: &App", ""),
        ("cx: &mut Context<Self>", ""),
        ("cx: &mut App", ""),
        ("cx: &App", ""),
        ("&mut self, ", ""),
        ("&mut self", ""),
        ("&self, ", ""),
        ("&self", ""),
        ("mut self, ", ""),
        ("mut self", ""),
        ("(self, ", "("),
        ("(self)", "()"),
        ("impl Into<SharedString>", "text"),
        ("impl Into<ElementId>", "id"),
        (" -> Self", ""),
        (", )", ")"),
    ] {
        tidied = tidied.replace(long, short);
    }
    tidied.replace("id: id", "id")
}

fn first_sentence(text: &str) -> String {
    let end = text.match_indices(['.', ':']).find(|(at, _)| text[at + 1..].starts_with(' ') || at + 1 == text.len());
    end.map_or(text, |(at, _)| &text[..at]).trim().to_owned()
}

/// Without the brackets of rustdoc's links ([`Name`]), which lead nowhere here.
fn plain_links(text: &str) -> String {
    text.replace("[`", "`").replace("`]", "`")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODULE: Module = Module {
        name: "example",
        source: "// Copyright\n\n//! A thing,\n//! see [`Other`].\n\nuse x;\n\npub struct Thing;\n\nimpl Thing {\n    /// Makes one. Then rests.\n    \
                 #[inline]\n    pub fn new(\n        id: impl Into<ElementId>,\n        size: f32,\n    ) -> Self {\n        Self\n    }\n\n    \
                 fn hidden() {}\n}\n\nimpl<T: Into<X<T>>> Other<T> {\n    pub fn on(mut self, on: bool) -> Self {\n    }\n}\n\n\
                 pub fn height(cx: &App) -> f32 {\n}\n\nmod tests {\n    pub fn not_this() {\n    }\n}\n",
    };

    #[test]
    fn reads_the_documentation() {
        assert_eq!(MODULE.documentation(), "A thing,\nsee `Other`.");
    }

    #[test]
    fn reads_the_functions() {
        let function = |of: Option<&str>, signature: &str, summary: &str| Function {
            of: of.map(str::to_owned),
            signature: signature.to_owned(),
            summary: summary.to_owned(),
        };
        let expected = [
            function(Some("Thing"), "new(id, size: f32)", "Makes one"),
            function(Some("Other"), "on(on: bool)", ""),
            function(None, "height() -> f32", ""),
        ];
        assert_eq!(MODULE.functions(), expected);
    }
}
