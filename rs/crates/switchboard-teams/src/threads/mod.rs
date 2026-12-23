//! Threads: posting into them, what people write there, and the index agents list.

mod delivery;
mod index;
mod posting;

pub use delivery::{Delivered, Notice, PersonMessage};
pub use index::topic_of;
