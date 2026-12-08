//! Android JNI surface for the aragent RPC host.
//!
//! [`bridge`] is pure Rust and host-testable; [`jni`] is the
//! `dev.aragent.core.nativebridge.AragentJni` binding compiled only for
//! Android.

pub mod bridge;
pub mod logcat;

#[cfg(target_os = "android")]
mod jni;

pub use bridge::Bridge;
