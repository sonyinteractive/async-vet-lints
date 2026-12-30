//! Record types and configuration discovery, compiled from the lint's own `src/protocol.rs` so
//! both sides read the same definitions.
#![allow(dead_code)]

include!(concat!(env!("OUT_DIR"), "/protocol.rs"));
