use std::time::Instant;
use tree_sitter::{InputEdit, Parser, Point, Tree, WasmStore, wasmtime::Engine};
fn compare(a: &Tree, b: &Tree) {
    let mut x = a.walk();
    let mut y = b.walk();
    loop {
        let (n, m) = (x.node(), y.node());
        assert_eq!(
            (n.kind_id(), n.range(), n.is_missing(), x.field_id()),
            (m.kind_id(), m.range(), m.is_missing(), y.field_id()),
            "{n:?} vs {m:?}"
        );
        let f = x.goto_first_child();
        assert_eq!(f, y.goto_first_child());
        if f {
            continue;
        }
        loop {
            let s = x.goto_next_sibling();
            assert_eq!(s, y.goto_next_sibling());
            if s {
                break;
            }
            let u = x.goto_parent();
            assert_eq!(u, y.goto_parent());
            if !u {
                return;
            }
        }
    }
}

fn run(label: &str, ps: &mut [Parser], doc: &str, edit: bool, n: usize) {
    let base: Vec<_> = ps.iter_mut().map(|p| p.parse(doc, None).unwrap()).collect();
    for tree in &base[1..] {
        compare(&base[0], tree);
    }
    let mut times = vec![vec![]; ps.len()];
    for i in 0..n + 5 {
        let mut text = doc.to_owned();
        let at = doc.floor_char_boundary(doc.len() * (2 * (i % n) + 1) / (2 * n));
        let prefix = &doc[..at];
        let old = Point::new(prefix.matches('\n').count(), prefix.rsplit('\n').next().unwrap().len());
        let change = InputEdit {
            start_byte: at,
            old_end_byte: at,
            new_end_byte: at + 1,
            start_position: old,
            old_end_position: old,
            new_end_position: Point::new(old.row, old.column + 1),
        };
        if edit {
            text.insert(at, 'x');
        }
        let mut trees = vec![];
        for j in 0..ps.len() {
            let k = (i + j) % ps.len();
            let start = Instant::now();
            let prev = edit.then(|| {
                let mut t = base[k].clone();
                t.edit(&change);
                t
            });
            let tree = ps[k].parse(&text, prev.as_ref()).unwrap();
            drop(prev);
            let ns = start.elapsed().as_nanos();
            if i >= 5 {
                times[k].push(ns);
            }
            trees.push(tree);
        }
        for t in &trees[1..] {
            compare(&trees[0], t);
        }
    }
    print!("{label}");
    for mut v in times {
        v.sort_unstable();
        print!(",{:.3}", v[n / 2] as f64 / 1000.);
    }
    println!();
}

fn main() {
    let out = std::path::PathBuf::from(std::env::args().nth(1).unwrap());
    let engine = Engine::default();
    println!("median_us,{}", MODES.join(","));
    for (name, native) in [("markdown", tree_sitter_md::LANGUAGE), ("markdown_inline", tree_sitter_md::INLINE_LANGUAGE)] {
        let mut ps = MODES.map(|mode| {
            let mut p = Parser::new();
            if mode == "native" {
                p.set_language(&native.into()).unwrap();
            } else {
                let mut store = WasmStore::new(&engine).unwrap();
                let lang = store.load_language(name, &std::fs::read(out.join(mode).join(format!("{name}.wasm"))).unwrap()).unwrap();
                p.set_wasm_store(store).unwrap();
                p.set_language(&lang).unwrap();
            }
            p
        });
        check_boundaries(&mut ps);
        for input in [
            "# Hi\n\n- **bold**\n",
            "[Link](url) and *em* 🦀",
            "~~~rust\nfn main(){}\n~~~",
            "| A | B |\n|---|---|\n| x | y |\n",
            "> quote\n\n---",
            "",
            "a\0b\r\n**é**\0",
        ] {
            let trees = ps.each_mut().map(|p| p.parse(input, None).unwrap());
            for t in &trees[1..] {
                compare(&trees[0], t);
            }
        }
        if name == "markdown" {
            let doc = std::fs::read_to_string("../../docs/architecture.md").unwrap();
            run("architecture", &mut ps, &doc, false, 25);
            run("long-line", &mut ps, &"a".repeat(256000), false, 25);
            for f in ["README", "docs/architecture", "docs/features", "docs/plugin-syntax", "docs/markdown-plugin"] {
                let doc = std::fs::read_to_string(format!("../../{f}.md")).unwrap();
                run(&format!("edit-{f}"), &mut ps, &doc, true, 80);
            }
        } else {
            run("inline", &mut ps, &"**hello** [foo](url) ~a~ ".repeat(400), false, 25);
        }
    }
}
fn check_boundaries(ps: &mut [Parser]) {
    use tree_sitter::Range;
    for length in [1, 62, 63, 64, 65, 127, 128, 129] {
        let text = format!("**{}é**\t🦀\0\r\n> {}\n", "a".repeat(length), "b".repeat(length));
        let expected = ps[0].parse(&text, None).unwrap();
        for size in [1, 3, 17, 64, 65] {
            for p in ps.iter_mut() {
                let tree = p
                    .parse_with_options(
                        &mut |at: usize, _: Point| {
                            let bytes = text.as_bytes().get(at..).unwrap_or_default();
                            &bytes[..size.min(bytes.len())]
                        },
                        None,
                        None,
                    )
                    .unwrap();
                compare(&expected, &tree);
            }
        }

        let text = format!("**{}IGNORE{}**", "a".repeat(length), "b".repeat(length));
        let range =
            |start, end| Range { start_byte: start, end_byte: end, start_point: Point::new(0, start), end_point: Point::new(0, end) };
        let ranges = [range(0, length + 2), range(length + 8, text.len())];
        let expected = ps[0].parse(&text.replace("IGNORE", ""), None).unwrap();
        let mut trees = vec![];
        for p in ps.iter_mut() {
            p.set_included_ranges(&ranges).unwrap();
            trees.push(p.parse(&text, None).unwrap());
            p.set_included_ranges(&[]).unwrap();
        }
        assert_eq!(trees[0].root_node().to_sexp(), expected.root_node().to_sexp());
        for tree in &trees[1..] {
            compare(&trees[0], tree);
        }
    }
}
