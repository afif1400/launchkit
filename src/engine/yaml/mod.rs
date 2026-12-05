mod decode;
mod resolve;
mod tree;

pub(crate) use decode::go_struct;
pub use decode::{Decode, Decoder, Fields, Step, TypeError};
pub use tree::{Kind, Tree};
