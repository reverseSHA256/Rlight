//! Writes the V8 start-up snapshot which build.rs embeds into the program. Run by tools/build.sh.
fn main() { let p = std::env::args().nth(1).expect("output path"); std::fs::write(&p, rl_engine::runtime::snapshot_file()).expect("write snapshot"); }
