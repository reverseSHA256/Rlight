//! Writes a V8 heap snapshot with ten page contexts in it.   context_heap OUT [count]
use std::io::Write;
fn main() {
    let out = std::env::args().nth(1).expect("output file"); let n: usize = std::env::args().nth(2).and_then(|n| n.parse().ok()).unwrap_or(10);
    let mut iso = rl_engine::script_isolate(); let mut keep = Vec::new();
    for _ in 0..n { v8::scope!(let hs, &mut iso); let c = v8::Context::new(hs, Default::default()); keep.push(v8::Global::new(hs, c)); }
    let mut f = std::io::BufWriter::new(std::fs::File::create(out).unwrap());
    iso.take_heap_snapshot(|b| f.write_all(b).is_ok());
}
