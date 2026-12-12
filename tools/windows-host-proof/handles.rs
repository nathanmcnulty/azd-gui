// Private fixture namespace. Keep each component open without delete sharing
// before descending. Do not use canonicalize(), which follows redirects.
use super::*;
use std::{
    fs::{File, OpenOptions},
    io::{self, Read as _},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{LocalFree, ERROR_SHARING_VIOLATION},
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
};

fn private(file: &File, sid: &str) -> bool {
    let mut descriptor = null_mut();
    let mut text = null_mut();
    let mut count = 0;
    let fields = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    // SAFETY: live file, separate output buffers. Both Win32 allocations
    // remain live through conversion and are released with LocalFree.
    unsafe {
        if GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            fields,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        ) != 0
        {
            return false;
        }
        let ok = ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            fields,
            &mut text,
            &mut count,
        ) != 0;
        // NTFS can mark the protected DACL auto-inherited. Still require
        // exactly one explicit full-control allow ACE and the same owner.
        let matched = ok
            && !text.is_null()
            && count > 0
            && String::from_utf16_lossy(std::slice::from_raw_parts(text, count as usize))
                .trim_end_matches('\0')
                .replace("D:PAI(", "D:P(")
                == format!("O:{sid}D:P(A;;FA;;;{sid})");
        if ok {
            LocalFree(text.cast());
        }
        LocalFree(descriptor);
        matched
    }
}

type Id = (u32, u32, u32);
fn inspect(file: &File, dir: bool, sid: Option<&str>) -> Option<Id> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: initialized output storage, file borrowed for the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != dir
        || (!dir && info.nNumberOfLinks != 1)
        || info.dwVolumeSerialNumber == 0
        || (info.nFileIndexHigh | info.nFileIndexLow) == 0
        || sid.is_some_and(|s| !private(file, s))
    {
        return None;
    }
    Some((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

fn directory(path: &Path, lock: bool) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .access_mode(
            READ_CONTROL | FILE_READ_ATTRIBUTES | if lock { FILE_LIST_DIRECTORY } else { 0 },
        )
        .share_mode(if lock {
            0
        } else {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

pub(super) fn busy(path: &Path) -> bool {
    directory(path, true).is_err_and(|e| e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32))
}

pub(super) struct Project {
    sid: String,
    chain: Vec<(PathBuf, File, Id)>,
    root: PathBuf,
}

impl Project {
    pub(super) fn acquire(root: &Path, sid: &str) -> Self {
        let azure = root.join(".azure");
        let folder = azure.join("dev");
        let mut chain = Vec::new();
        for path in folder.ancestors().collect::<Vec<_>>().into_iter().rev() {
            let handle = directory(path, path == azure).unwrap();
            let id = inspect(&handle, true, path.starts_with(root).then_some(sid)).unwrap();
            chain.push((path.to_owned(), handle, id));
        }
        Self {
            sid: sid.into(),
            chain,
            root: root.into(),
        }
    }

    pub(super) fn snapshot(&self, mode: Read) -> Option<(Option<Id>, Vec<u8>)> {
        for (path, held, id) in &self.chain {
            let sid = path.starts_with(&self.root).then_some(self.sid.as_str());
            if inspect(held, true, sid)? != *id
                || inspect(&directory(path, false).ok()?, true, sid)? != *id
            {
                return None;
            }
        }
        let path = self.root.join(".azure").join("dev").join(STATE);
        let file = match OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        {
            Ok(file) => file,
            Err(e) if e.raw_os_error() == Some(2) => return Some((None, vec![])),
            Err(_) => return None,
        };
        let id = inspect(&file, false, Some(&self.sid))?;
        let len = file.metadata().ok()?.len();
        if !mode.permitted(len) {
            return None;
        }
        let mut bytes = Vec::new();
        (&file).take(len + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() as u64 == len && inspect(&file, false, Some(&self.sid))? == id)
            .then_some((Some(id), bytes))
    }

    pub(super) fn locked(&self) -> File {
        let lock = directory(&self.root, true).unwrap();
        let (_, _, expected) = self.chain.iter().find(|(p, _, _)| *p == self.root).unwrap();
        assert_eq!(inspect(&lock, true, Some(&self.sid)), Some(*expected));
        lock
    }
}
