//! What can be seen of the contained process tree from outside.

pub mod own;
pub mod sockets;
pub mod sound;
pub mod windows_of;

pub use sp_web::win::{Owned, job, processes, room, token};
