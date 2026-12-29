//! Phase-A Strangler-Fig foundation crate peeled out of `nvf-play`.
//!
//! Houses zero-coupling foundation types, probes, platform shims, and leaf plugins
//! re-exported transparently by `nvf-play` so `nvf-play` edits stay off these modules
//! and future Phase-B vertical crate splits share a clean base layer.

#[doc(hidden)]
#[inline(never)]
pub(crate) fn __nvf_log(level: bevy::log::Level, args: std::fmt::Arguments<'_>) {
    match level {
        bevy::log::Level::ERROR => bevy::log::error!("{args}"),
        bevy::log::Level::WARN => bevy::log::warn!("{args}"),
        bevy::log::Level::INFO => bevy::log::info!("{args}"),
        bevy::log::Level::DEBUG => bevy::log::debug!("{args}"),
        bevy::log::Level::TRACE => bevy::log::trace!("{args}"),
    }
}

macro_rules! __nvf_fast_log_info {
    ($($arg:tt)+) => {
        $crate::__nvf_log(::bevy::log::Level::INFO, ::core::format_args!($($arg)+))
    };
}
macro_rules! __nvf_fast_log_warn {
    ($($arg:tt)+) => {
        $crate::__nvf_log(::bevy::log::Level::WARN, ::core::format_args!($($arg)+))
    };
}
#[allow(unused_macros)]
macro_rules! __nvf_fast_log_debug {
    ($($arg:tt)+) => {
        $crate::__nvf_log(::bevy::log::Level::DEBUG, ::core::format_args!($($arg)+))
    };
}
#[allow(unused_macros)]
macro_rules! __nvf_fast_log_error {
    ($($arg:tt)+) => {
        $crate::__nvf_log(::bevy::log::Level::ERROR, ::core::format_args!($($arg)+))
    };
}
#[allow(unused_imports)]
pub(crate) use {__nvf_fast_log_debug, __nvf_fast_log_error, __nvf_fast_log_info, __nvf_fast_log_warn};

pub mod audio_probe;
pub mod camera_path;
pub mod clipboard;
pub mod codemod_p2b1;
pub mod codemod_p3_1_assets;
pub mod codemod_p3a;
pub mod codemod_p3c;
pub mod codemod_p3e;
pub mod codemod_p3f;
pub mod codemod_p3g;
pub mod file_bytes;
pub mod game_files;
pub mod hud_probe;
pub mod mem_status;
pub mod mod_log;
pub mod os_key_layout;
pub mod perf_probe;
pub mod space;
pub mod start_read;
pub mod touch_safe_area;
pub mod touch_ui_options;
