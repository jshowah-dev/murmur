//! Puts a finished dictation into the app in front.

mod restore;

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::*;

pub use murmur_lib::clipboard::target_matches;

pub fn check_target(target: isize) -> anyhow::Result<()> {
    anyhow::ensure!(target_matches(target, foreground_hwnd()), "paste destination changed");
    Ok(())
}
