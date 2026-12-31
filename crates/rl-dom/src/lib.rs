//! DOM arena. One `Document` per page; nodes are indices; everything is freed together.
pub mod node;
pub mod output;
pub mod parser;
pub mod select;
pub mod serialize;
pub use node::*;
pub use parser::*;
pub use select::*;
