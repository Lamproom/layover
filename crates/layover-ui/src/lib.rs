//! Shared UI and auth state primitives for `layover-lock` and `layover-greeter`.
//!
//! Zero GPU and zero GTK dependencies: rendering uses Cairo/Pango into CPU
//! `wl_shm` buffers so both the in-session lock screen and pre-login greeter
//! share identical visuals and fail safely even if Vulkan is unavailable.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod prompt;
pub mod telemetry;
pub mod theme;

#[cfg(target_os = "linux")]
pub mod plate;
#[cfg(target_os = "linux")]
pub mod power;
#[cfg(target_os = "linux")]
pub mod render;
