pub mod events;
pub mod api;
pub mod browser;
mod csp;
mod csp_frame;
mod dialogs;
pub mod downloads;
mod dump;
mod field_check;
mod frames;
pub mod identity;
mod css_imports;
mod input;
mod integrity;
mod stop_script;
mod modules;
mod ops;
mod page;
mod action_proof;
pub mod runtime;
mod js_text;
mod webmcp;
mod worker;
mod timezone;
pub use runtime::{init_v8, script_context, script_isolate, syntax_error};
pub use timezone::check as check_timezone;
pub use api::*;
pub use field_check::{FieldCheck, FieldValue};
pub use rl_net::{HttpVersion, Overrides, ResourceKind};
pub use identity::{IdentityOptions, Profile, profiles};
pub use browser::{Browser, Context, Page};
pub use action_proof::Outcome;
pub use timezone::Place;
pub use page::NoMatch;
pub use browser::on_new_page;
use std::sync::OnceLock;
/// Sets the soft core file limit of this process to 0, so that a crash leaves no core file with page data on disk.
pub fn disable_core_dumps() -> std::io::Result<()> {
    #[cfg(unix)] unsafe {
        let mut l: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_CORE, &mut l) != 0 { return Err(std::io::Error::last_os_error()) }
        l.rlim_cur = 0;
        if libc::setrlimit(libc::RLIMIT_CORE, &l) != 0 { return Err(std::io::Error::last_os_error()) }
    }
    #[cfg(not(unix))] return Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "core dumps are not controlled per process on this system"));
    #[cfg(unix)] Ok(())
}
static LAYOUT: OnceLock<Box<dyn LayoutProvider>> = OnceLock::new();
pub fn set_layout_provider(p: Box<dyn LayoutProvider>) { let _ = LAYOUT.set(p); }
pub fn layout_provider() -> Option<&'static dyn LayoutProvider> { LAYOUT.get().map(|b| b.as_ref()) }
pub use rl_net::check_header;
