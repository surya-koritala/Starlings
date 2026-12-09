//! Backends for the kernel's device-class resource providers.
//!
//! The kernel owns every provider and all policy; this crate holds the parts
//! that talk to the operating system and are too heavy for a default build,
//! each behind a cargo feature: the `cdp` Chromium driver for the kernel's
//! browser subsystem (`browser`), the `camofox` REST driver (`camofox`, part
//! of `browser`) and the desktop accessibility helper
//! (`desktop`). The `starlings` CLI links it with either feature.

/// Chromium driver for the kernel's browser subsystem (`browser_*` tools).
#[cfg(feature = "browser")]
pub mod cdp;

/// Camofox (REST) driver for the kernel's browser subsystem
/// (`[browser] backend = "camofox"`).
#[cfg(feature = "camofox")]
pub mod camofox;

#[cfg(feature = "camofox")]
mod browser_js;

/// Desktop accessibility backend served by `starlings-desktop-helper`
/// (`ui_*` tools). Linux AT-SPI2 is implemented; other platforms report
/// that they are not.
#[cfg(feature = "desktop")]
pub mod desktop;
