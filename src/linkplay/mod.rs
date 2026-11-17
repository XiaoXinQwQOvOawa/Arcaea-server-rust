//! Link play UDP/TCP server (linkplay_server/ port).

pub mod commands;
pub mod protocol;
pub mod server;

pub use server::spawn_server;
