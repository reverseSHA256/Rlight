use std::{env, fs, path::Path};
fn main() {
    let dir = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).to_path_buf();
    let js = dir.join("src/js");
    println!("cargo:rerun-if-changed={}", js.display());
    let mut files: Vec<_> = fs::read_dir(&js).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "js")).collect()).unwrap_or_default();
    files.sort();
    let mut o = String::from("pub static JS_FILES: &[(&str, &str)] = &[\n");
    for f in &files { println!("cargo:rerun-if-changed={}", f.display()); o += &format!("({:?}, include_str!({:?})),\n", f.file_name().unwrap().to_str().unwrap(), f.to_str().unwrap()); }
    o += "];\n";
    let snap = dir.join("snapshot.bin");
    println!("cargo:rerun-if-changed={}", snap.display());
    o += &if snap.exists() { format!("static EMBEDDED: Option<&'static [u8]> = Some(include_bytes!({:?}));\n", snap.to_str().unwrap()) } else { "static EMBEDDED: Option<&'static [u8]> = None;\n".into() };
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("js_files.rs"), o).unwrap();
}
