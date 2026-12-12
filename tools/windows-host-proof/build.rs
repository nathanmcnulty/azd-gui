// Compile the actual private wire types and receipt validator without pulling
// the Linux-only application dependencies into this freestanding test crate.
fn main() {
    let file = "../../src-tauri/src/application_ownership/adoption.rs";
    println!("cargo:rerun-if-changed={file}");
    let source = std::fs::read_to_string(file).unwrap();
    let mut out = String::new();
    for (start, end) in [
        ("const STATE:", "// azd-pim "),
        ("fn hash(", "pub(crate) struct Producer"),
        ("// Exact private dictionary.", "#[derive(Serialize)]"),
        ("impl Recorded {", "#[derive(Debug, PartialEq, Eq)]"),
    ] {
        let rest = &source[source.find(start).unwrap()..];
        out.push_str(&rest[..rest.find(end).unwrap()]);
    }
    let dir = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(dir.join("contract.rs"), out).unwrap();
}
