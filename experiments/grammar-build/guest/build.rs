mod grammar;
mod opt;

fn main() {
    grammar::release(
        "https://github.com/tree-sitter-grammars/tree-sitter-markdown/releases/download/v0.5.4/tree-sitter-markdown.tar.gz",
        "3c71744d49d9fb850057d59d1eb27269873eb16beb9f71bd6f3d7f6fa901660c",
        &[("markdown", "tree-sitter-markdown/src"), ("markdown_inline", "tree-sitter-markdown-inline/src")],
    );
}
