//! Persistent identity for new Linux Btrfs registrations only. Never infer a
//! match for old dev:ino records, or fall back from a stored fingerprint.
use acf_core::hash;
use linux_raw_sys::{btrfs, general::BTRFS_SUPER_MAGIC, ioctl};
use rustix::{fs, ioctl::Updater};
use std::{fs::File, os::unix::fs::MetadataExt};

pub(super) fn identity(dir: &File) -> Option<String> {
    if fs::fstatfs(dir).ok()?.f_type as u32 != BTRFS_SUPER_MAGIC {
        return None;
    }
    let meta = dir.metadata().ok()?;
    let birth = meta
        .created()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    // SAFETY: both Linux UAPI structs contain only integers and byte arrays.
    // Zero initializes input flags/reserved fields. Each ioctl uses its exact
    // kernel argument type and the pinned project directory, not a path lookup.
    let (info, subvol) = unsafe {
        let mut info: btrfs::btrfs_ioctl_fs_info_args = std::mem::zeroed();
        let mut subvol: btrfs::btrfs_ioctl_get_subvol_info_args = std::mem::zeroed();
        let fs_query = Updater::<{ ioctl::BTRFS_IOC_FS_INFO as _ }, _>::new(&mut info);
        let sub_query = Updater::<{ ioctl::BTRFS_IOC_GET_SUBVOL_INFO as _ }, _>::new(&mut subvol);
        rustix::ioctl::ioctl(dir, fs_query).ok()?;
        rustix::ioctl::ioctl(dir, sub_query).ok()?;
        (info, subvol)
    };
    fingerprint(
        info.fsid,
        subvol.uuid,
        subvol.treeid,
        meta.ino(),
        birth.as_nanos(),
    )
}

fn fingerprint(fs: [u8; 16], sub: [u8; 16], tree: u64, ino: u64, birth: u128) -> Option<String> {
    if fs == [0; 16] || sub == [0; 16] || tree == 0 || ino == 0 || birth == 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(64);
    bytes.extend(fs);
    bytes.extend(sub);
    bytes.extend(tree.to_le_bytes());
    bytes.extend(ino.to_le_bytes());
    bytes.extend(birth.to_le_bytes());
    Some(format!("btrfs:v1:{}", hash(&bytes)))
}

#[test]
fn binds_filesystem_subvolume_and_directory() {
    let id = |f, s, t, i, b| fingerprint([f; 16], [s; 16], t, i, b);
    let original = id(1, 2, 3, 4, 5).unwrap();
    assert!(original.starts_with("btrfs:v1:"));
    for changed in [
        id(9, 2, 3, 4, 5),
        id(1, 9, 3, 4, 5),
        id(1, 2, 9, 4, 5),
        id(1, 2, 3, 9, 5),
        id(1, 2, 3, 4, 9),
    ] {
        assert_ne!(changed.unwrap(), original);
    }
    assert_eq!(id(1, 0, 3, 4, 5), None);
}
