use tree_sitter::{Parser, WasmStore, wasmtime::Engine};
fn main() {
    let out = std::path::PathBuf::from(std::env::args().nth(1).unwrap());
    let mut store = WasmStore::new(&Engine::default()).unwrap();
    for (name, native) in [("markdown", tree_sitter_md::LANGUAGE), ("markdown_inline", tree_sitter_md::INLINE_LANGUAGE)] {
        let lang = store.load_language(name, &std::fs::read(out.join(format!("{name}.wasm"))).unwrap()).unwrap();
        let mut a = Parser::new();
        a.set_language(&native.into()).unwrap();
        let mut b = Parser::new();
        b.set_wasm_store(store).unwrap();
        b.set_language(&lang).unwrap();
        for input in [
            "# Hi\n\n- **bold**\n",
            "[Link](url) and *em* 🦀",
            "~~~rust\nfn main(){}\n~~~",
            "| A | B |\n|---|---|\n| x | y |\n",
            "> quote\n\n---",
            "",
        ] {
            let x = a.parse(input, None).unwrap();
            let y = b.parse(input, None).unwrap();
            assert_eq!(x.root_node().to_sexp(), y.root_node().to_sexp());
        }
        println!("{name} passed");
        store = b.take_wasm_store().unwrap();
    }
}
