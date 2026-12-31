//! Chrome DevTools Protocol server.
mod auth;
pub mod bidi;
pub mod cdp;
mod accept;
mod files;
mod params;
mod header_check;
pub mod http;
mod known_nodes;
pub use http::{ServeOptions, serve};
