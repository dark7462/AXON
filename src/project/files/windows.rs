//! Windows operations that must resolve relative to an open directory and
//! never follow a reparse point.
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read},
    mem,
    os::windows::ffi::OsStrExt,
    os::windows::io::FromRawHandle,
    path::{Component, Path, PathBuf},
    ptr,
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT,
            FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
        },
    },
    Win32::{
        Foundation::{
            CloseHandle, HANDLE, INVALID_HANDLE_VALUE, OBJ_CASE_INSENSITIVE, UNICODE_STRING,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_DEVICE,
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, FILE_TYPE_DISK,
            GetFileInformationByHandle, GetFileType, MoveFileExW, OPEN_EXISTING, SYNCHRONIZE,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

struct Handle(HANDLE);

impl Handle {
    fn into_raw(self) -> HANDLE {
        let raw = self.0;
        mem::forget(self);
        raw
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn file_information(handle: &Handle) -> Option<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    (unsafe { GetFileInformationByHandle(handle.0, &mut info) } != 0).then_some(info)
}

fn open_relative(parent: &Handle, name: &OsStr, access: u32, options: u32) -> Option<Handle> {
    let name = name.encode_wide().collect::<Vec<_>>();
    if name.is_empty()
        || name.len() > u16::MAX as usize / 2
        || name.contains(&0)
        || name.contains(&(b':' as u16))
    {
        return None;
    }
    let unicode = UNICODE_STRING {
        Length: (name.len() * 2) as u16,
        MaximumLength: (name.len() * 2) as u16,
        Buffer: name.as_ptr() as *mut u16,
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.0,
        ObjectName: &unicode,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: ptr::null(),
        SecurityQualityOfService: ptr::null(),
    };
    let mut io = IO_STATUS_BLOCK::default();
    let mut raw = ptr::null_mut();
    let status = unsafe {
        NtCreateFile(
            &mut raw,
            access,
            &attributes,
            &mut io,
            ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN,
            options,
            ptr::null(),
            0,
        )
    };
    (status >= 0).then_some(Handle(raw))
}

pub(super) fn preview_bytes(root: &Path, relative: &Path, max: u64) -> Option<Vec<u8>> {
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(name) => parts.push(name),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::Prefix(_) | Component::RootDir => return None,
        }
    }
    if parts.is_empty() {
        return None;
    }
    let root = extended_path(root).ok()?;
    let raw = unsafe {
        CreateFileW(
            root.as_ptr(),
            FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut parent = Handle(raw);
    for (index, name) in parts.iter().enumerate() {
        if index + 1 < parts.len() {
            let next = open_relative(
                &parent,
                name,
                FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            )?;
            let info = file_information(&next)?;
            if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
                || info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
            {
                return None;
            }
            parent = next;
        } else {
            let file = open_relative(
                &parent,
                name,
                FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            )?;
            let info = file_information(&file)?;
            if info.dwFileAttributes
                & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_DEVICE)
                != 0
                || unsafe { GetFileType(file.0) } != FILE_TYPE_DISK
            {
                return None;
            }
            let size = ((info.nFileSizeHigh as u64) << 32) | info.nFileSizeLow as u64;
            if size > max {
                return None;
            }
            let mut file = unsafe { fs::File::from_raw_handle(file.into_raw()) };
            let mut data = Vec::new();
            file.by_ref().take(max + 1).read_to_end(&mut data).ok()?;
            return (data.len() as u64 <= max).then_some(data);
        }
    }
    None
}

fn extended_path(path: &Path) -> io::Result<Vec<u16>> {
    let absolute = std::path::absolute(path)?;
    let wide = absolute.as_os_str().encode_wide().collect::<Vec<_>>();
    let slash = b'\\' as u16;
    if wide.starts_with(&[slash, slash]) {
        if wide.len() >= 4 && (wide[2] == b'?' as u16 || wide[2] == b'.' as u16) && wide[3] == slash
        {
            return Ok(wide.into_iter().chain(Some(0)).collect());
        }
        return Ok(r"\\?\UNC\"
            .encode_utf16()
            .chain(wide[2..].iter().copied())
            .chain(Some(0))
            .collect());
    }
    if wide.len() >= 3
        && matches!(wide[0], 0x41..=0x5A | 0x61..=0x7A)
        && wide[1] == b':' as u16
        && wide[2] == slash
    {
        return Ok(r"\\?\".encode_utf16().chain(wide).chain(Some(0)).collect());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "Cannot convert path to extended-length form",
    ))
}

// Native pickers return drive paths. Explorer and search use verbatim roots.
// Match those keys without following links or changing special filenames.
pub(crate) fn document_path(path: PathBuf, roots: &[PathBuf]) -> io::Result<PathBuf> {
    let path = expand_short_path(path)?;
    for root in roots {
        if let Ok(relative) = path.strip_prefix(dunce::simplified(root)) {
            let candidate = root.join(relative);
            if dunce::simplified(&candidate) == path {
                return Ok(candidate);
            }
        }
    }
    Ok(path)
}

fn expand_short_path(path: PathBuf) -> io::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;

    if !path.as_os_str().as_encoded_bytes().contains(&b'~') {
        return Ok(path);
    }
    let input = extended_path(&path)?;
    let mut output = vec![0u16; 32768];
    // SAFETY: extended_path NUL-terminates the input. The buffer size is in UTF-16 units.
    let len = unsafe { GetLongPathNameW(input.as_ptr(), output.as_mut_ptr(), output.len() as u32) }
        as usize;
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    if len >= output.len() {
        return Err(io::Error::other("Expanded Windows path is too long"));
    }
    Ok(std::ffi::OsString::from_wide(&output[..len]).into())
}

pub(super) fn relocate(from: &Path, to: &Path) -> anyhow::Result<()> {
    use anyhow::Context as _;
    let from = extended_path(from)?;
    let to = extended_path(to)?;
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error())
            .context("Cannot move item without replacing a destination");
    }
    Ok(())
}
