use std::process::Command;

#[test]
fn prints_matching_lines() {
    let out = Command::new(env!("CARGO_BIN_EXE_finder")).args(["finder", "README.md", "--width", "8"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("# finder\n"), "{text}");
}
