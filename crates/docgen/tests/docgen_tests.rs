use std::path::Path;

fn root() -> std::path::PathBuf {
    p429_docgen::workspace_root_from(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap()
}

#[test]
fn test_generated_doc_in_sync() {
    let root = root();
    let (zh, en) = p429_docgen::load(&root.join("assets/console-doc")).unwrap();
    let want = p429_docgen::render_rust(&zh, &en);
    let raw = std::fs::read_to_string(root.join("crates/logview/src/doc_generated.rs")).unwrap();
    assert_eq!(raw.replace("\r\n", "\n"), want);

    let doc_zh = std::fs::read(root.join("assets/console/doc_zh.html")).unwrap();
    let doc_en = std::fs::read(root.join("assets/console/doc_en.html")).unwrap();
    assert_eq!(zh.as_bytes(), &doc_zh[..], "doc_zh fragment must equal embedded doc_zh.html");
    assert_eq!(en.as_bytes(), &doc_en[..], "doc_en fragment must equal embedded doc_en.html");

    let go_src = p429_docgen::render(&zh, &en);
    let (z2, e2) = p429_docgen::doc_zh_en_from_go_doc_src(&go_src).unwrap();
    assert_eq!(z2, zh);
    assert_eq!(e2, en);
}

#[test]
fn fragment_validation_and_normalization() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let valid = "<section class=\"docSec\" id=\"a\" data-group=\"g\">x</section>\n\n";

    std::fs::write(dir.join("doc-zh.html"), format!("\u{feff}{valid}\r\n").as_bytes()).unwrap();
    std::fs::write(dir.join("doc-en.html"), valid.as_bytes()).unwrap();
    let (zh, _en) = p429_docgen::load(dir).unwrap();
    assert_eq!(zh, "<section class=\"docSec\" id=\"a\" data-group=\"g\">x</section>");

    std::fs::write(dir.join("doc-zh.html"), format!("<section class=\"docSec\">a\rb</section>").as_bytes()).unwrap();
    let err = p429_docgen::load(dir).unwrap_err().to_string();
    assert!(err.contains("lone CR left after normalising CRLF"), "got: {err}");
    assert!(err.contains("doc-zh.html"), "error should name path: {err}");

    std::fs::write(dir.join("doc-zh.html"), format!("<section class=\"docSec\">`x`</section>").as_bytes()).unwrap();
    let err = p429_docgen::load(dir).unwrap_err().to_string();
    assert!(err.contains("backtick cannot be embedded in a Go raw string"), "got: {err}");

    std::fs::write(dir.join("doc-zh.html"), b"<div>no sections</div>").unwrap();
    let err = p429_docgen::load(dir).unwrap_err().to_string();
    assert!(err.contains("fragment contains no docSec sections"), "got: {err}");

    std::fs::remove_file(dir.join("doc-zh.html")).unwrap();
    assert!(p429_docgen::load(dir).is_err());
}

#[test]
fn raw_string_hash_delimiter_avoids_collision() {
    let s = "x \"#### inner";
    let rendered = p429_docgen::render_rust(s, s);
    assert!(rendered.contains("r#####\""));
    assert!(rendered.contains("\"#####;"));
    assert!(p429_docgen::doc_zh_en_from_go_doc_src("nothing").is_none());
    assert_eq!(workspace_root_from_exists(), root());
}

fn workspace_root_from_exists() -> std::path::PathBuf {
    p429_docgen::workspace_root_from(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").as_path()).unwrap()
}
