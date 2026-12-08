//! Erases a whole USB stick, every partition on it, and lays it out again
//! with a file system a player can read.
//!
//! Only macOS has an implementation (`diskutil`). Everywhere else the call
//! reports that formatting is not supported, so nothing is ever erased by a
//! code path that has not been exercised.
use std::{io, path::Path};

/// What a write or an erase says when the USB at the path isn't the one the
/// user picked (docs/plans/sync-safety.md §1a).
pub const NOT_PICKED: &str = "This isn't the USB you picked. Pick it again.";
/// What it says when the USB at the path has no id to compare.
pub const NOT_IDENTIFIED: &str = "This USB couldn't be identified. Pick it again.";

/// How the stick is laid out afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// One FAT32 partition: readable on macOS, Windows, Linux and CDJs.
    Fat32,
    /// One Mac OS Extended (Journaled) partition: readable on macOS only.
    HfsPlus,
}

/// Erases the stick mounted at `path` and formats it as `layout`, keeping the
/// name the volume has now.
///
/// `expected_volume_uuid` is the Volume UUID of the stick the user picked;
/// when it is given, the disk is erased only if the volume
/// `diskutil` reports at `path`, in the same report that names the disk to
/// erase, has that UUID (docs/plans/sync-safety.md, revised scope 1).
///
/// Every partition on the physical disk is destroyed, not only the one that
/// is mounted at `path`. A path that is not a mounted USB volume is refused,
/// as it is for [`crate::eject::eject`].
///
/// # Errors
///
/// Fails if `path` is not a connected external volume, if the volume is in use
/// (nothing is forced), or if the platform has no formatter.
pub fn format(path: &Path, layout: Layout, expected_volume_uuid: Option<&str>) -> io::Result<()> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let devices = super::devices_from(&disks);
    let Some(device) = devices.iter().find(|device| device.mount_point == path) else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "The USB volume is no longer connected.",
        ));
    };
    platform_format(path, layout, &device.name, expected_volume_uuid)
}

/// The label a FAT volume can carry: at most 11 characters, upper case, and
/// none of the characters FAT forbids. Falls back to `USB` when nothing is
/// left.
#[must_use]
pub fn fat_label(name: &str) -> String {
    let label: String = name
        .chars()
        .filter(|c| !c.is_control() && !"\"*+,./:;<=>?[\\]|".contains(*c))
        .flat_map(char::to_uppercase)
        .take(11)
        .collect();
    let label = label.trim().to_owned();
    if label.is_empty() { "USB".to_owned() } else { label }
}

/// The `diskutil` arguments that erase `disk` (such as `disk5`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn diskutil_arguments(disk: &str, layout: Layout, name: &str) -> Vec<String> {
    let device = format!("/dev/{disk}");
    let fat = fat_label(name);
    // A Mac volume name may not contain a colon, and `diskutil` reads an
    // empty one as a missing argument.
    let hfs = name.replace(':', "-");
    let hfs = if hfs.trim().is_empty() { "USB".to_owned() } else { hfs };
    match layout {
        Layout::Fat32 => ["eraseDisk", "FAT32", &fat, "MBRFormat", &device]
            .map(str::to_owned)
            .to_vec(),
        Layout::HfsPlus => ["eraseDisk", "JHFS+", &hfs, "GPT", &device]
            .map(str::to_owned)
            .to_vec(),
    }
}

/// The whole disk a `diskutil info` report says its volume is part of, when
/// that disk is an external one and, given an `expected_volume_uuid`, its
/// volume is the stick the user picked.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn external_whole_disk(info: &str, expected_volume_uuid: Option<&str>) -> Result<String, &'static str> {
    let field = |key: &str| {
        info.lines()
            .find_map(|line| line.trim().strip_prefix(key))
            .map(str::trim)
    };
    if field("Device Location:") != Some("External") {
        return Err("Only an external USB drive can be formatted.");
    }
    if let Some(expected) = expected_volume_uuid {
        match field("Volume UUID:") {
            Some(now) if now.eq_ignore_ascii_case(expected) => {}
            Some(_) => return Err(NOT_PICKED),
            None => return Err(NOT_IDENTIFIED),
        }
    }
    match field("Part of Whole:") {
        Some(disk) if disk.starts_with("disk") && disk[4..].chars().all(|c| c.is_ascii_digit()) => {
            Ok(disk.to_owned())
        }
        _ => Err("Could not identify the USB drive."),
    }
}

#[cfg(target_os = "macos")]
fn platform_format(path: &Path, layout: Layout, name: &str, expected_volume_uuid: Option<&str>) -> io::Result<()> {
    let info = std::process::Command::new("/usr/sbin/diskutil")
        .arg("info")
        .arg(path)
        .output()?;
    if !info.status.success() {
        return Err(io::Error::other("Could not identify the USB drive."));
    }
    let disk = external_whole_disk(&String::from_utf8_lossy(&info.stdout), expected_volume_uuid)
        .map_err(io::Error::other)?;
    let output = std::process::Command::new("/usr/sbin/diskutil")
        .args(diskutil_arguments(&disk, layout, name))
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr);
    let detail = detail.trim();
    Err(io::Error::other(if detail.is_empty() {
        "The system could not format the device. It may be in use.".to_owned()
    } else {
        detail.to_owned()
    }))
}

#[cfg(not(target_os = "macos"))]
fn platform_format(_: &Path, _: Layout, _: &str, _: Option<&str>) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Formatting is only supported on macOS.",
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_is_never_treated_as_a_volume_to_format() {
        let directory = tempfile::tempdir().unwrap();
        let error = format(directory.path(), Layout::Fat32, None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(directory.path().is_dir());
    }

    #[test]
    fn a_fat_label_is_upper_case_short_and_legal() {
        assert_eq!(fat_label("DJ Stick"), "DJ STICK");
        assert_eq!(fat_label("A very long stick name"), "A VERY LONG");
        assert_eq!(fat_label("a:b/c"), "ABC");
        assert_eq!(fat_label("***"), "USB");
        assert_eq!(fat_label(""), "USB");
    }

    #[test]
    fn one_fat32_partition_is_a_single_erase_of_the_whole_disk() {
        assert_eq!(
            diskutil_arguments("disk5", Layout::Fat32, "USB B"),
            ["eraseDisk", "FAT32", "USB B", "MBRFormat", "/dev/disk5"],
        );
    }

    #[test]
    fn hfs_plus_takes_the_whole_disk_under_the_same_name() {
        assert_eq!(
            diskutil_arguments("disk5", Layout::HfsPlus, "DJ: Stick"),
            ["eraseDisk", "JHFS+", "DJ- Stick", "GPT", "/dev/disk5"],
        );
    }

    #[test]
    fn only_an_external_disk_is_erased() {
        let external = "   Part of Whole:             disk5\n   Device Location:           External\n";
        assert_eq!(external_whole_disk(external, None), Ok("disk5".to_owned()));
        let internal = "   Part of Whole:             disk3\n   Device Location:           Internal\n";
        assert!(external_whole_disk(internal, None).is_err());
        assert!(external_whole_disk("", None).is_err());
        let odd = "   Part of Whole:             ../x\n   Device Location:           External\n";
        assert!(external_whole_disk(odd, None).is_err());
    }

    /// The disk is erased only when the volume `diskutil` found at the path
    /// is the stick the user picked, read in the same report that names the
    /// disk (sync-safety.md, revised scope 1).
    #[test]
    fn only_the_picked_stick_is_erased() {
        let picked = "   Volume UUID:               1BE0E3E4-556F-3419-850D-D273F388A206\n   Part of Whole:             disk5\n   Device Location:           External\n";
        assert_eq!(external_whole_disk(picked, Some("1BE0E3E4-556F-3419-850D-D273F388A206")), Ok("disk5".to_owned()));
        assert_eq!(external_whole_disk(picked, Some("1be0e3e4-556f-3419-850d-d273f388a206")), Ok("disk5".to_owned()));
        let other = external_whole_disk(picked, Some("1A789634-2976-34FC-BBEE-CAFE9F796E97")).unwrap_err();
        assert!(other.contains("isn't the USB you picked"), "{other}");
        let unnamed = "   Part of Whole:             disk5\n   Device Location:           External\n";
        let unnamed = external_whole_disk(unnamed, Some("1BE0E3E4-556F-3419-850D-D273F388A206")).unwrap_err();
        assert!(unnamed.contains("couldn't be identified"), "no Volume UUID to compare: {unnamed}");
    }
}
