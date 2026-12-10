//! Windows filesystem primitives. Only a drive root is opened by path; every
//! other open is relative to a pinned parent and takes one validated name.
use std::{
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io::{self, Error, ErrorKind},
    mem::{offset_of, size_of},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::{self, null, null_mut},
};
use windows_sys::{
    Wdk::{Foundation::OBJECT_ATTRIBUTES, Storage::FileSystem::*},
    Win32::{
        Foundation::{
            HANDLE, LocalFree, NTSTATUS, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE,
            RtlNtStatusToDosError, UNICODE_STRING,
        },
        Globalization::{CSTR_EQUAL, CompareStringOrdinal},
        Security::{
            Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
            PSECURITY_DESCRIPTOR,
        },
        Storage::FileSystem::*,
        System::{IO::IO_STATUS_BLOCK, WindowsProgramming::DRIVE_FIXED},
    },
};

pub const DIR_ACCESS: u32 = FILE_READ_ATTRIBUTES | FILE_TRAVERSE;
const SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE; // no share-delete

fn status(value: NTSTATUS) -> io::Result<()> {
    if value >= 0 {
        Ok(())
    } else {
        // SAFETY: pure conversion of an NT status returned by the kernel.
        Err(Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(value) } as i32,
        ))
    }
}

pub fn component(name: &OsStr) -> io::Result<()> {
    let name = name
        .to_str()
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "Non-UTF-8 path"))?;
    let stem = name
        .split('.')
        .next()
        .unwrap()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        matches!(
            stem.strip_prefix(prefix),
            Some("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        )
    });
    if name.is_empty()
        || name.ends_with([' ', '.'])
        || name.contains(['\\', '/', ':', '"', '<', '>', '|', '?', '*'])
        || name.chars().any(char::is_control)
        || name.encode_utf16().count() > 255
        || device
    {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "Invalid Windows path component",
        ));
    }
    Ok(())
}

pub fn same_name(a: &OsStr, b: &OsStr) -> bool {
    if a == b {
        return true;
    }
    let a: Vec<_> = a.encode_wide().collect();
    let b: Vec<_> = b.encode_wide().collect();
    // SAFETY: both strings are valid buffers of the specified lengths.
    unsafe {
        CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1)
            == CSTR_EQUAL
    }
}

pub fn local_root(path: &Path) -> io::Result<(File, Vec<&OsStr>)> {
    let unsupported = || Error::new(ErrorKind::InvalidInput, "Use a local fixed NTFS drive path");
    let mut parts = path.components();
    let drive = match parts.next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive as char,
            _ => return Err(unsupported()),
        },
        _ => return Err(unsupported()),
    };
    if parts.next() != Some(Component::RootDir) {
        return Err(unsupported());
    }
    let parts = parts
        .map(|part| match part {
            Component::Normal(name) => {
                component(name)?;
                Ok(name)
            }
            _ => Err(Error::new(
                ErrorKind::InvalidInput,
                "Expected a normalized drive path",
            )),
        })
        .collect::<io::Result<Vec<_>>>()?;
    let dos_root = format!("{drive}:\\");
    let wide: Vec<_> = dos_root.encode_utf16().chain([0]).collect();
    // SAFETY: the drive root is NUL-terminated.
    if unsafe { GetDriveTypeW(wide.as_ptr()) } != DRIVE_FIXED {
        return Err(unsupported());
    }
    let root = PathBuf::from(format!(r"\\?\{dos_root}"));
    let file = OpenOptions::new()
        .access_mode(DIR_ACCESS | SYNCHRONIZE)
        .share_mode(SHARE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&root)?;
    // Exclude redirected/substituted drive roots as well as volume mount points.
    if !same_name(final_path(&file)?.as_os_str(), root.as_os_str()) {
        return Err(unsupported());
    }
    let mut fs = [0u16; 32];
    // SAFETY: file is live and fs is a writable buffer of the specified size.
    if unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            fs.as_mut_ptr(),
            fs.len() as u32,
        )
    } == 0
    {
        return Err(Error::last_os_error());
    }
    if fs[..5] != [b'N' as u16, b'T' as u16, b'F' as u16, b'S' as u16, 0] {
        return Err(unsupported());
    }
    check_dir(&file)?;
    Ok((file, parts))
}

pub struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    pub fn from_sddl(sddl: &str) -> io::Result<Self> {
        let text: Vec<_> = sddl.encode_utf16().chain([0]).collect();
        let mut data = null_mut();
        // SAFETY: the input is NUL-terminated and data receives an allocation.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                1,
                &mut data,
                null_mut(),
            )
        } == 0
        {
            return Err(Error::last_os_error());
        }
        Ok(Self(data))
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: this is the allocation returned by the descriptor API.
        unsafe {
            LocalFree(self.0);
        }
    }
}

pub fn child(
    parent: &File,
    name: &OsStr,
    access: u32,
    disposition: NTCREATEFILE_CREATE_DISPOSITION,
    options: NTCREATEFILE_CREATE_OPTIONS,
    security: Option<&Descriptor>,
) -> io::Result<File> {
    open_child(parent, name, access, disposition, options, security, SHARE)
}

pub fn temp_file(parent: &File, name: &OsStr) -> io::Result<File> {
    open_child(
        parent,
        name,
        FILE_GENERIC_WRITE | DELETE,
        FILE_CREATE,
        FILE_NON_DIRECTORY_FILE,
        None,
        0,
    )
}

// Backup staging also checks file metadata and its ACL before writing data.
pub fn backup_temp_file(parent: &File, name: &OsStr) -> io::Result<File> {
    open_child(
        parent,
        name,
        FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | READ_CONTROL | DELETE,
        FILE_CREATE,
        FILE_NON_DIRECTORY_FILE,
        None,
        0,
    )
}

pub fn open_text_exclusive(parent: &File, name: &OsStr, delete: bool) -> io::Result<File> {
    open_child(
        parent,
        name,
        FILE_GENERIC_READ | FILE_GENERIC_WRITE | if delete { DELETE } else { 0 },
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE,
        None,
        0,
    )
}

// Keep the node declaration readable but deny writes and deletes during commit.
pub fn read_locked(parent: &File, name: &OsStr) -> io::Result<File> {
    open_child(
        parent,
        name,
        FILE_GENERIC_READ,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE,
        None,
        FILE_SHARE_READ,
    )
}

// A rollback journal may legitimately disappear while its ACL is inspected.
pub fn sidecar(parent: &File, name: &OsStr) -> io::Result<File> {
    open_child(
        parent,
        name,
        FILE_READ_ATTRIBUTES | READ_CONTROL,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE,
        None,
        SHARE | FILE_SHARE_DELETE,
    )
}

fn open_child(
    parent: &File,
    name: &OsStr,
    access: u32,
    disposition: NTCREATEFILE_CREATE_DISPOSITION,
    options: NTCREATEFILE_CREATE_OPTIONS,
    security: Option<&Descriptor>,
    share: u32,
) -> io::Result<File> {
    component(name)?;
    let mut wide: Vec<_> = name.encode_wide().collect();
    let bytes = (wide.len() * size_of::<u16>()) as u16;
    let name = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: wide.as_mut_ptr(),
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: security.map_or(null(), |d| d.0.cast()),
        SecurityQualityOfService: null(),
    };
    let mut handle: HANDLE = null_mut();
    let mut ios = IO_STATUS_BLOCK::default();
    // SAFETY: the handles, descriptor (if any), counted name and output buffers
    // remain valid for the synchronous call. Never follow a reparse point.
    status(unsafe {
        NtCreateFile(
            &mut handle,
            access | SYNCHRONIZE,
            &attrs,
            &mut ios,
            null(),
            FILE_ATTRIBUTE_NORMAL,
            share,
            disposition,
            options | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
            null(),
            0,
        )
    })?;
    // SAFETY: a successful NtCreateFile returned a new owned file handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}

pub fn info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is live and info is a suitable output buffer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(Error::last_os_error());
    }
    Ok(info)
}

pub fn is_reparse(info: &BY_HANDLE_FILE_INFORMATION) -> bool {
    info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

pub fn is_regular(info: &BY_HANDLE_FILE_INFORMATION) -> bool {
    !is_reparse(info)
        && info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_DEVICE) == 0
}

pub fn check_dir(file: &File) -> io::Result<()> {
    let meta = info(file)?;
    if is_reparse(&meta) || meta.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "Expected a directory without reparse points",
        ));
    }
    let mut data = FILE_CASE_SENSITIVE_INFORMATION::default();
    let mut ios = IO_STATUS_BLOCK::default();
    // SAFETY: the file is synchronous and both output buffers match the API.
    status(unsafe {
        NtQueryInformationFile(
            file.as_raw_handle(),
            &mut ios,
            ptr::from_mut(&mut data).cast(),
            size_of::<FILE_CASE_SENSITIVE_INFORMATION>() as u32,
            FileCaseSensitiveInformation,
        )
    })?;
    if data.Flags != 0 {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "Case-sensitive Windows directories are unsupported",
        ));
    }
    Ok(())
}

pub fn final_path(file: &File) -> io::Result<PathBuf> {
    let mut path = vec![0u16; 260];
    loop {
        // SAFETY: the handle and output buffer are valid for the Win32 call.
        let n = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                path.as_mut_ptr(),
                path.len() as u32,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        } as usize;
        if n == 0 {
            return Err(Error::last_os_error());
        }
        if n < path.len() {
            return Ok(PathBuf::from(OsString::from_wide(&path[..n])));
        }
        path.resize(n + 1, 0);
    }
}

pub fn long_name(file: &File, requested: &OsStr) -> io::Result<OsString> {
    let path = final_path(file)?;
    let name = path
        .file_name()
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "Missing long name"))?;
    component(name)?;
    if !same_name(name, requested) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "8.3 short names are unsupported here",
        ));
    }
    Ok(name.to_owned())
}

pub fn rename_new(file: &File, name: &OsStr) -> io::Result<()> {
    component(name)?;
    let wide: Vec<_> = name.encode_wide().collect();
    let bytes = wide.len() * size_of::<u16>();
    let offset = offset_of!(FILE_RENAME_INFORMATION, FileName);
    let len = (offset + bytes).max(size_of::<FILE_RENAME_INFORMATION>());
    // Allocate aligned storage for the fixed header and inline UTF-16 tail.
    let mut storage = vec![0usize; len.div_ceil(size_of::<usize>())];
    let data = storage.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
    let mut ios = IO_STATUS_BLOCK::default();
    // SAFETY: the allocation fits the header and inline name. A null
    // RootDirectory with a single name renames within the file's directory;
    // ReplaceIfExists stays zero so the operation cannot replace a target.
    status(unsafe {
        (*data).FileNameLength = bytes as u32;
        ptr::copy_nonoverlapping(
            wide.as_ptr(),
            data.cast::<u8>().add(offset).cast(),
            wide.len(),
        );
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut ios,
            data.cast(),
            len as u32,
            FileRenameInformation,
        )
    })
}

pub fn discard(file: &File) {
    let _ = delete_file(file);
}

pub fn delete_file(file: &File) -> io::Result<()> {
    let data = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: file is live and data matches the information class.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            ptr::from_ref(&data).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        Err(Error::last_os_error())
    } else {
        Ok(())
    }
}
