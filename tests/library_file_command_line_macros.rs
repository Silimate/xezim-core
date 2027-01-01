//! §22.5, §33.3: a `-v` library file starts from the macros of the command
//! line, which keep their values over its own `` `define ``. Under
//! `--carry-src-macros` it starts from the macros the source files left: one
//! the source took from the command line (`` `undef ``, `` `define ``) is the
//! source's own, and the library file can define it again. One test, since the
//! library list is process-wide.

use std::path::Path;

fn leaf_width(dir: &Path, source: &str, carry: xezim_core::LibraryMacroCarry) -> Option<i64> {
    xezim_core::set_library_cli(xezim_core::LibraryCli {
        lib_files: vec![dir.join("leaf.v").display().to_string()],
        macro_carry: carry,
        ..Default::default()
    });
    let top = format!("{source}module top;\n  leaf u();\nendmodule\n");
    let (_, m) = xezim_core::parse_and_elaborate_multi(
        &[top],
        Some("top"),
        &[],
        &[dir.join("top.v").display().to_string()],
        &[("W".to_string(), Some("5".to_string()))],
    )
    .expect("a design with a library file");
    m.parameters.get("u.X").and_then(|v| v.to_i64())
}

#[test]
fn library_file_defines_do_not_replace_the_command_line() {
    use xezim_core::LibraryMacroCarry::{Library, None, Source};
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("library_file_command_line_macros");
    std::fs::create_dir_all(&dir).unwrap();
    let leaf = "`define W 6\nmodule leaf;\n  localparam X = `W;\nendmodule\n";
    std::fs::write(dir.join("leaf.v"), leaf).unwrap();
    for carry in [None, Source, Library] {
        assert_eq!(leaf_width(&dir, "", carry), Some(5), "{carry:?}");
        assert_eq!(
            leaf_width(&dir, "`define W 7\n", carry),
            Some(5),
            "{carry:?}"
        );
    }
    let taken = "`undef W\n`define W 7\n";
    assert_eq!(leaf_width(&dir, taken, None), Some(5));
    assert_eq!(leaf_width(&dir, taken, Source), Some(6));
    assert_eq!(leaf_width(&dir, taken, Library), Some(6));
}
