//! Memory options shared by all commands.
use clap::Args;
use rl_engine::{BrowserConfig, GcOptions};

#[derive(Args, Clone, Default)]
#[command(next_help_heading = "Memory options")]
pub struct LimitArgs {
    /// V8 heap of each worker thread, in MB. A page that fills it fails, the others go on [default: 1024]
    #[arg(long, global = true, value_name = "MB", value_parser = clap::value_parser!(u32).range(16..=65536))]
    pub v8_max_heap_mb: Option<u32>,
    /// Heap size in MB at which V8 starts its first full garbage collection by itself; higher = more memory, less CPU [default: 4]
    #[arg(long, global = true, value_name = "MB", value_parser = clap::value_parser!(u32).range(1..=65536))]
    pub v8_gc_auto_min_mb: Option<u32>,
    /// Closed pages do not ask V8 for a garbage collection while the heap is smaller than this, in MB [default: 0]
    #[arg(long, global = true, value_name = "MB")]
    pub v8_gc_request_min_mb: Option<u32>,
    /// Set the core file limit of this process to 0, so that a crash leaves no core file
    #[arg(long, global = true)]
    pub disable_core_dump: bool,
}
impl LimitArgs {
    pub fn apply(&self, c: &mut BrowserConfig) {
        if let Some(n) = self.v8_max_heap_mb { c.heap_limit_mb = n as usize }
        c.gc = GcOptions { auto_min_mb: self.v8_gc_auto_min_mb, request_min_mb: self.v8_gc_request_min_mb.unwrap_or(0) };
    }
    /// Has to run before anything else can crash.
    pub fn apply_to_process(&self) -> std::io::Result<()> { if self.disable_core_dump { rl_engine::disable_core_dumps() } else { Ok(()) } }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    fn core_limit() -> libc::rlimit { unsafe { let mut l = std::mem::zeroed(); assert_eq!(libc::getrlimit(libc::RLIMIT_CORE, &mut l), 0); l } }
    #[test] fn core_dumps_can_be_turned_off() {
        let old = core_limit();
        let on = libc::rlimit { rlim_cur: 4096.min(old.rlim_max), ..old };
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_CORE, &on) }, 0);
        LimitArgs::default().apply_to_process().unwrap();
        assert_eq!(core_limit().rlim_cur, on.rlim_cur);
        LimitArgs { disable_core_dump: true, ..Default::default() }.apply_to_process().unwrap();
        assert_eq!((core_limit().rlim_cur, core_limit().rlim_max), (0, old.rlim_max));
        unsafe { libc::setrlimit(libc::RLIMIT_CORE, &old) };
    }
}
