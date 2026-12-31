//! What one page context costs: time to make it and V8 heap it holds, next to a context with plain JavaScript only.
//!   cargo run --profile fast --offline -p rl-engine --example context_cost
use std::time::Instant;
fn main() {
    let mut iso = rl_engine::script_isolate();
    for (name, bare) in [("plain JavaScript", true), ("page", false)] {
        let mut keep = Vec::new(); let n = 100;
        iso.low_memory_notification(); let before = iso.get_heap_statistics().used_heap_size(); let t = Instant::now();
        for _ in 0..n {
            v8::scope!(let hs, &mut iso);
            let c = if bare { rl_engine::script_context(hs).unwrap() } else { v8::Context::new(hs, Default::default()) };
            keep.push(v8::Global::new(hs, c));
        }
        let took = t.elapsed(); iso.low_memory_notification(); let after = iso.get_heap_statistics().used_heap_size();
        println!("{name}: {:.0} us, {:.0} KB", took.as_secs_f64() * 1e6 / n as f64, (after - before) as f64 / 1024.0 / n as f64);
    }
}
