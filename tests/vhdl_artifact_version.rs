//! A compiled file holds the elaborated model as this build's types, and its
//! eighth byte says which version of them. Storage for analyzed design units is
//! left to the tool (IEEE 1076-2008 §13.2). A file with VHDL units has a version
//! of its own.

/// A file with VHDL units from before the types last changed is refused by its
/// version, before its content is read as the types of today.
#[test]
fn a_file_with_vhdl_of_an_older_format_is_refused_by_its_version() {
    let path = std::env::temp_dir().join(format!("xezim_old_vhdl_{}.xez", std::process::id()));
    std::fs::write(&path, b"XEZIMBC\xfc of an older build").unwrap();
    let read = xezim_core::read_compiled(path.to_str().unwrap());
    let _ = std::fs::remove_file(&path);
    let message = read.err().expect("an old file is refused");
    assert!(
        message.contains("recompile with current xezim"),
        "{message}"
    );
}
