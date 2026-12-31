//! SQLite is path-based. Pin the checked directory chain without share-delete
//! and let only trusted principals access or populate the private subtree.
use super::io;
use crate::winfs::{self, DIR_ACCESS, Descriptor, check_dir, child, final_path, long_name};
use acf_core::{Result, err};
use std::{
    ffi::{OsStr, c_void},
    fs::File,
    io::{ErrorKind, Write},
    mem::offset_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    ptr::null_mut,
    slice,
};
use windows_sys::{
    Wdk::Storage::FileSystem::{
        FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF,
    },
    Win32::{
        Foundation::{ERROR_DELETE_PENDING, LocalFree},
        Globalization::lstrlenW,
        Security::{
            ACCESS_ALLOWED_ACE, ACE_HEADER,
            Authorization::{ConvertSidToStringSidW, GetSecurityInfo, SE_FILE_OBJECT},
            DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetTokenInformation, IsValidAcl,
            IsValidSid, IsWellKnownSid, OBJECT_INHERIT_ACE, OWNER_SECURITY_INFORMATION, PSID,
            TOKEN_QUERY, TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid, WinLocalSystemSid,
        },
        Storage::FileSystem::{DELETE, FILE_GENERIC_READ, READ_CONTROL},
        System::{
            SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE},
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
};

pub fn normalize(path: &Path) -> Result<PathBuf> {
    if path.parent().is_none() {
        return Err(err("invalid_root", "Use an absolute non-root storage path"));
    }
    let invalid =
        |e: std::io::Error| err("invalid_root", format!("Invalid Windows storage path: {e}"));
    let (drive, parts) = winfs::local_root(path).map_err(invalid)?;
    let mut dirs = vec![drive];
    let mut existing = 0;
    for part in &parts {
        let dir = match child(
            dirs.last().unwrap(),
            part,
            DIR_ACCESS,
            FILE_OPEN,
            FILE_DIRECTORY_FILE,
            None,
        ) {
            Ok(dir) => dir,
            Err(e) if e.kind() == ErrorKind::NotFound => break,
            Err(e) => return Err(invalid(e)),
        };
        check_dir(&dir).map_err(invalid)?;
        dirs.push(dir);
        existing += 1;
    }
    let mut canonical = final_path(dirs.last().unwrap()).map_err(invalid)?;
    canonical.extend(&parts[existing..]);
    if canonical.to_str().is_none() {
        return Err(err("invalid_root", "Non-UTF-8 storage path unsupported"));
    }
    Ok(canonical)
}

pub fn overlaps(a: &Path, b: &Path) -> bool {
    fn starts(path: &Path, prefix: &Path) -> bool {
        let mut components = path.components();
        prefix.components().all(|p| {
            components
                .next()
                .is_some_and(|q| winfs::same_name(p.as_os_str(), q.as_os_str()))
        })
    }
    starts(a, b) || starts(b, a)
}

pub struct Prepared {
    pub file: Option<File>,
    _dirs: Vec<File>,
}

fn storage_dirs(
    base: &Path,
    parent: &Path,
    create: bool,
    owner: &UserSid,
) -> Result<Option<Vec<File>>> {
    let (drive, parts) = winfs::local_root(parent).map_err(io)?;
    let suffix = parent
        .strip_prefix(base)
        .expect("database must be under its storage root");
    let private_start = parts.len() - suffix.components().count() - 1;
    let mut dirs = vec![drive];
    let sd = create.then(|| owner.private_descriptor()).transpose()?;
    for (i, part) in parts.into_iter().enumerate() {
        let access = DIR_ACCESS | if i >= private_start { READ_CONTROL } else { 0 };
        let disposition = if create { FILE_OPEN_IF } else { FILE_OPEN };
        let dir = match child(
            dirs.last().unwrap(),
            part,
            access,
            disposition,
            FILE_DIRECTORY_FILE,
            sd.as_ref(),
        ) {
            Ok(dir) => dir,
            Err(e) if !create && e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io(e)),
        };
        check_dir(&dir).map_err(io)?;
        long_name(&dir, part).map_err(io)?;
        if i >= private_start {
            check_acl(&dir, owner, true)?;
        }
        dirs.push(dir);
    }
    Ok(Some(dirs))
}

pub(super) fn resource_dirs(base: &Path, dir: &Path) -> Result<Vec<File>> {
    Ok(storage_dirs(base, dir, true, &UserSid::get()?)?.expect("creation must open directory"))
}

pub(super) fn publish_resource(parent: &File, stage: &OsStr, name: &str) -> std::io::Result<()> {
    let dir = child(
        parent,
        stage,
        DIR_ACCESS | DELETE,
        FILE_OPEN,
        FILE_DIRECTORY_FILE,
        None,
    )?;
    check_dir(&dir)?;
    winfs::rename_new(&dir, name.as_ref())
}

pub fn prepare(base: &Path, path: &Path, create: bool) -> Result<Option<Prepared>> {
    let owner = UserSid::get()?;
    let Some(dirs) = storage_dirs(base, path.parent().unwrap(), create, &owner)? else {
        return Ok(None);
    };
    let parent = dirs.last().unwrap();
    let name = path.file_name().unwrap();
    let file = match child(
        parent,
        name,
        FILE_GENERIC_READ,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE,
        None,
    ) {
        Ok(file) => {
            check_file(&file, name, &owner)?;
            Some(file)
        }
        Err(e) if e.kind() == ErrorKind::NotFound && !create => return Ok(None),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(io(e)),
    };
    for suffix in ["-journal", "-wal", "-shm"] {
        let sidecar = format!("{}{suffix}", name.to_str().unwrap());
        match winfs::sidecar(parent, sidecar.as_ref()) {
            Ok(file) => check_file(&file, sidecar.as_ref(), &owner)?,
            Err(e)
                if e.kind() == ErrorKind::NotFound
                    || e.raw_os_error() == Some(ERROR_DELETE_PENDING as i32) => {}
            Err(e) => return Err(io(e)),
        }
    }
    Ok(Some(Prepared { file, _dirs: dirs }))
}

pub(super) fn read_backup(base: &Path, name: &str) -> Result<Option<File>> {
    let path = base.join("backups").join(name);
    Ok(prepare(base, &path, false)?.and_then(|p| p.file))
}

pub(super) fn write_backup(base: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let path = base.join("backups").join(name);
    let prepared = prepare(base, &path, true)?.expect("creation must return a directory");
    let collision = || err("name_conflict", "Backup already exists");
    if prepared.file.is_some() {
        return Err(collision());
    }
    let parent = prepared._dirs.last().unwrap();
    let tmp = format!(".acf-backup-{}", uuid::Uuid::new_v4());
    let mut file = winfs::backup_temp_file(parent, tmp.as_ref())
        .map_err(|e| io(format!("open backup staging file: {e}")))?;
    let result = (|| {
        // FILE_CREATE created this exact name exclusively; no existing entry,
        // alias, link or reparse point was opened. Check the inherited ACL.
        check_acl(&file, &UserSid::get()?, false)?;
        file.write_all(bytes)
            .map_err(|e| io(format!("write backup staging file: {e}")))?;
        file.sync_all()
            .map_err(|e| io(format!("sync backup staging file: {e}")))?;
        winfs::rename_new(&file, name.as_ref()).map_err(|e| {
            if e.kind() == ErrorKind::AlreadyExists {
                collision()
            } else {
                io(format!("publish backup file: {e}"))
            }
        })
    })();
    if result.is_err() {
        winfs::discard(&file);
    }
    result
}

fn check_file(file: &File, name: &OsStr, owner: &UserSid) -> Result<()> {
    let meta = winfs::info(file).map_err(io)?;
    if !winfs::is_regular(&meta) || meta.nNumberOfLinks != 1 {
        return Err(err(
            "unsafe_storage",
            "SQLite files must be regular, single-link files",
        ));
    }
    long_name(file, name).map_err(io)?;
    check_acl(file, owner, false)
}

// Own a buffer that contains both the TOKEN_USER header and its pointed-to SID.
struct UserSid(Vec<usize>);

impl UserSid {
    fn get() -> Result<Self> {
        let mut token = null_mut();
        // SAFETY: token is a writable output parameter.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io(std::io::Error::last_os_error()));
        }
        // SAFETY: OpenProcessToken returned an owned handle.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut len = 0;
        // SAFETY: zero-sized query returns the required length, not token data.
        unsafe {
            GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut len);
        }
        if (len as usize) < size_of::<TOKEN_USER>() {
            return Err(io(std::io::Error::last_os_error()));
        }
        let mut data = vec![0usize; (len as usize).div_ceil(size_of::<usize>())];
        // SAFETY: the aligned buffer accommodates the complete TokenUser data.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                data.as_mut_ptr().cast(),
                len,
                &mut len,
            )
        } == 0
        {
            return Err(io(std::io::Error::last_os_error()));
        }
        Ok(Self(data))
    }

    fn as_ptr(&self) -> PSID {
        // SAFETY: the buffer was initialized by GetTokenInformation(TokenUser).
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    fn allows(&self, sid: PSID) -> bool {
        // SAFETY: callers pass a live SID from the Windows security descriptor.
        !sid.is_null()
            && unsafe {
                IsValidSid(sid) != 0
                    && (EqualSid(self.as_ptr(), sid) != 0
                        || IsWellKnownSid(sid, WinLocalSystemSid) != 0
                        || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0)
            }
    }

    fn private_descriptor(&self) -> Result<Descriptor> {
        let mut text = null_mut();
        // SAFETY: SID is live and text is a writable output parameter.
        if unsafe { ConvertSidToStringSidW(self.as_ptr(), &mut text) } == 0 {
            return Err(io(std::io::Error::last_os_error()));
        }
        let _text = LocalAllocation(text.cast());
        // SAFETY: the API returned an allocated NUL-terminated UTF-16 string.
        let user = unsafe {
            String::from_utf16_lossy(slice::from_raw_parts(text, lstrlenW(text) as usize))
        };
        Descriptor::from_sddl(&format!(
            "D:P(A;OICI;FA;;;{user})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
        ))
        .map_err(io)
    }
}

struct LocalAllocation(*mut c_void);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        // SAFETY: this is the LocalAlloc memory returned by a security API.
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn check_acl(file: &File, user: &UserSid, directory: bool) -> Result<()> {
    let unsafe_acl = || {
        err(
            "unsafe_storage",
            "ACF storage ACL must be private to the current user, SYSTEM and Administrators",
        )
    };
    let mut owner = null_mut();
    let mut acl = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: file is live; owner and ACL will point into the returned descriptor.
    let code = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        )
    };
    if code != 0 {
        return Err(io(std::io::Error::from_raw_os_error(code as i32)));
    }
    let _descriptor = LocalAllocation(descriptor);
    // SAFETY: the ACL pointer, if present, is valid for this check.
    if !user.allows(owner) || acl.is_null() || unsafe { IsValidAcl(acl) } == 0 {
        return Err(unsafe_acl());
    }
    let mut inherits_to_files = false;
    // SAFETY: the validated ACL is kept alive by _descriptor.
    for i in 0..u32::from(unsafe { (*acl).AceCount }) {
        let mut ace = null_mut();
        // SAFETY: index is within the ACE count and the output is writable.
        if unsafe { GetAce(acl, i, &mut ace) } == 0 {
            return Err(io(std::io::Error::last_os_error()));
        }
        // SAFETY: GetAce returned an initialized ACE with at least a header.
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        match u32::from(header.AceType) {
            ACCESS_DENIED_ACE_TYPE => (), // deny entries cannot broaden access
            ACCESS_ALLOWED_ACE_TYPE => {
                let offset = offset_of!(ACCESS_ALLOWED_ACE, SidStart);
                let length = usize::from(header.AceSize);
                if length < offset + 8 {
                    return Err(unsafe_acl());
                }
                // SAFETY: at least the fixed SID header is inside this ACE.
                let (sid, subauthorities) = unsafe {
                    let sid = ace.cast::<u8>().add(offset);
                    (sid, usize::from(*sid.add(1)))
                };
                if length < offset + 8 + 4 * subauthorities || !user.allows(sid.cast()) {
                    return Err(unsafe_acl());
                }
                inherits_to_files |= u32::from(header.AceFlags) & OBJECT_INHERIT_ACE != 0;
            }
            _ => return Err(unsafe_acl()),
        }
    }
    // SQLite creates files by path without supplying a descriptor. Do not let
    // them fall back to the process token's default DACL instead of inheriting.
    if directory && !inherits_to_files {
        return Err(unsafe_acl());
    }
    Ok(())
}
