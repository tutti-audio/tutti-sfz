//! The root `README.md` is no crate's, so `cargo test` compiles no example of it. It holds the
//! same code as `crates/tutti-sfz-file/README.md`, which the doc tests compile.

/// The lines of the Rust blocks of the README at `path`, from the repository's root.
fn rust_blocks(path: &str) -> Vec<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let text = std::fs::read_to_string(root.join(path)).expect("a README");
    let mut inside = false;
    let mut lines = Vec::new();
    for line in text.lines() {
        if let Some(info) = line.strip_prefix("```") {
            inside = !inside && info.starts_with("rust");
        } else if inside {
            lines.push(line.to_owned());
        }
    }
    lines
}

#[test]
fn the_root_readme_s_example_is_the_crate_s() {
    let crates = rust_blocks("crates/tutti-sfz-file/README.md");
    assert!(!crates.is_empty());
    assert_eq!(rust_blocks("README.md"), crates);
}
