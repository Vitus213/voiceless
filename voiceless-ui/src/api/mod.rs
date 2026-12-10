//! The daemon's control surface as the desktop window uses it: the loopback
//! console HTTP API for everything the console can do, and D-Bus for the
//! quick actions that have to work without the console.

pub mod client;
pub mod control;
pub mod events;
pub mod stats;

#[cfg(test)]
pub(crate) mod fake;
