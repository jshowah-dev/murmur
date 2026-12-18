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

pub fn target_matches(expected: isize, current: isize) -> bool {
    expected != 0 && current == expected
}

pub fn check_target(target: isize) -> anyhow::Result<()> {
    anyhow::ensure!(target_matches(target, foreground_hwnd()), "paste destination changed");
    Ok(())
}

#[test]
fn unknown_or_changed_targets_block_paste() {
    assert!(!target_matches(0, 0));
    assert!(!target_matches(1, 2));
    assert!(target_matches(2, 2));
}
