#![no_std]
#![forbid(unsafe_code)]

pub mod layout;
pub mod theme;

pub mod atlas {
    include!(concat!(env!("OUT_DIR"), "/intel_one_mono_atlas.rs"));
}
