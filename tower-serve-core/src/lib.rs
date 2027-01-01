//! Core traits and types for implementing custom listeners for `tower-serve`.

#[macro_use]
mod macros;

mod listener;

pub use listener::Listener;
