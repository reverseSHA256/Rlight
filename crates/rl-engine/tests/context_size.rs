//! Every page with a script gets its own copy of the web APIs. Its size is paid three times: when it is made, in each
//! garbage collection while the page is open, and in memory. Alone in this file: it measures the heap of its isolate.
#[test] fn a_page_context_stays_small() {
    let mut iso = rl_engine::script_isolate(); let mut keep = Vec::new(); let n = 20;
    iso.low_memory_notification(); let before = iso.get_heap_statistics().used_heap_size();
    for _ in 0..n { v8::scope!(let hs, &mut iso); let c = v8::Context::new(hs, Default::default()); keep.push(v8::Global::new(hs, c)); }
    iso.low_memory_notification(); let kb = (iso.get_heap_statistics().used_heap_size() - before) / n / 1024;
    // V8 with small pointers exists ready-made only for these systems (see Cargo.toml); elsewhere every pointer takes 8 bytes.
    let limit = if cfg!(any(target_os = "macos", all(target_os = "linux", target_arch = "x86_64"))) { 480 } else { 960 };
    assert!(kb < limit, "one page context takes {kb} KB"); assert!(kb > 100, "{kb} KB: this did not measure a page context");
}
