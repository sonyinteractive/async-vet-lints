//! The lint source this frontend builds, embedded by `build.rs`.

include!(concat!(env!("OUT_DIR"), "/bundle.rs"));

/// The bundle's name in cache paths and version output.
pub fn short_hash() -> &'static str {
    &HASH[..12]
}
