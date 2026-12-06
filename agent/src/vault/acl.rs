//! Refuse Vault writes when extended access rules cannot be preserved.
use anyhow::{Context, Result, ensure};
use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};

#[derive(Clone, Copy)]
enum Rules {
    All,
    Inherited,
}

pub(super) fn require_plain(file: &File, path: &Path) -> Result<()> {
    verify(file, path, Rules::All)
}

pub(super) fn verify_existing(path: &Path) -> Result<()> {
    if let Some(file) = open(path)? {
        require_plain(&file, path)?;
    }
    Ok(())
}

pub(super) fn verify_inheritance(path: &Path) -> Result<()> {
    for parent in path.ancestors().skip(1) {
        if let Some(file) = open(parent)? {
            return verify(&file, parent, Rules::Inherited);
        }
    }
    anyhow::bail!("Cannot verify ACL inheritance for {}", path.display());
}

pub(super) fn verify_change(path: &Path, writes_file: bool) -> Result<()> {
    verify_existing(path)?;
    if writes_file {
        verify_inheritance(path)?;
    }
    Ok(())
}

fn open(path: &Path) -> Result<Option<File>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    match options.open(path) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => {
            Err(error).with_context(|| format!("Cannot inspect ACL at {}", path.display()))
        }
    }
}

fn verify(file: &File, path: &Path, rules: Rules) -> Result<()> {
    let extended = platform::has_extended_acl(file, rules)
        .with_context(|| format!("Cannot verify ACL at {}", path.display()))?;
    ensure!(
        !extended,
        "{} ACL requires manual migration: {}",
        match rules {
            Rules::All => "Extended",
            Rules::Inherited => "Inheritable",
        },
        path.display()
    );
    Ok(())
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::{ffi::CStr, mem::MaybeUninit, os::fd::AsRawFd, ptr};

    pub(super) fn has_extended_acl(file: &File, rules: Rules) -> io::Result<bool> {
        let fd = file.as_raw_fd();
        verify_filesystem(fd)?;
        if matches!(rules, Rules::All) && has_attribute(fd, c"system.posix_acl_access")? {
            return Ok(true);
        }
        if file.metadata()?.is_dir() {
            return has_attribute(fd, c"system.posix_acl_default");
        }
        Ok(false)
    }

    fn has_attribute(fd: libc::c_int, name: &CStr) -> io::Result<bool> {
        // A zero-length query only checks presence. The descriptor and name are live.
        if unsafe { libc::fgetxattr(fd, name.as_ptr(), ptr::null_mut(), 0) } >= 0 {
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::ENODATA) => Ok(false),
            _ => Err(error),
        }
    }

    fn verify_filesystem(fd: libc::c_int) -> io::Result<()> {
        let mut info = MaybeUninit::<libc::statfs>::uninit();
        // fstatfs initializes the buffer on success.
        if unsafe { libc::fstatfs(fd, info.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let info = unsafe { info.assume_init() };
        const NFS: u32 = libc::NFS_SUPER_MAGIC as u32;
        const SMB: u32 = libc::SMB_SUPER_MAGIC as u32;
        const CIFS: u32 = 0xff53_4d42;
        const SMB2: u32 = 0xfe53_4d42;
        const FUSE: u32 = libc::FUSE_SUPER_MAGIC as u32;
        const V9FS: u32 = 0x0102_1997;
        if matches!(info.f_type as u32, NFS | SMB | CIFS | SMB2 | FUSE | V9FS) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "filesystem can enforce ACLs outside the local POSIX ACL interface",
            ));
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::{
        ffi::{c_int, c_void},
        mem::MaybeUninit,
        os::fd::AsRawFd,
        ptr,
    };

    const ACL_TYPE_EXTENDED: c_int = 0x100;
    const ACL_FIRST_ENTRY: c_int = 0;
    const ACL_NEXT_ENTRY: c_int = -1;
    const ACL_ENTRY_FILE_INHERIT: c_int = 1 << 5;
    const ACL_ENTRY_DIRECTORY_INHERIT: c_int = 1 << 6;

    // These Darwin APIs operate on an open descriptor, including directory ACLs.
    unsafe extern "C" {
        fn acl_get_fd_np(fd: c_int, acl_type: c_int) -> *mut c_void;
        fn acl_get_entry(acl: *mut c_void, id: c_int, entry: *mut *mut c_void) -> c_int;
        fn acl_get_flagset_np(entry: *mut c_void, flags: *mut *mut c_void) -> c_int;
        fn acl_get_flag_np(flags: *mut c_void, flag: c_int) -> c_int;
        fn acl_free(acl: *mut c_void) -> c_int;
    }

    struct Acl(*mut c_void);

    impl Drop for Acl {
        fn drop(&mut self) {
            // Only acl_get_fd_np results owned by this wrapper are freed.
            unsafe { acl_free(self.0) };
        }
    }

    impl Acl {
        fn inherited_rules(&self) -> io::Result<bool> {
            let mut index = ACL_FIRST_ENTRY;
            loop {
                let mut entry = ptr::null_mut();
                // Entry and flag pointers are borrowed from the live ACL.
                if unsafe { acl_get_entry(self.0, index, &mut entry) } != 0 {
                    let error = io::Error::last_os_error();
                    return match error.raw_os_error() {
                        // Darwin returns EINVAL when ACL_NEXT_ENTRY is past the last entry.
                        Some(libc::EINVAL) if index == ACL_NEXT_ENTRY => Ok(false),
                        _ => Err(error),
                    };
                }
                let mut flags = ptr::null_mut();
                if unsafe { acl_get_flagset_np(entry, &mut flags) } != 0 {
                    return Err(io::Error::last_os_error());
                }
                for flag in [ACL_ENTRY_FILE_INHERIT, ACL_ENTRY_DIRECTORY_INHERIT] {
                    match unsafe { acl_get_flag_np(flags, flag) } {
                        0 => (),
                        1 => return Ok(true),
                        _ => return Err(io::Error::last_os_error()),
                    }
                }
                index = ACL_NEXT_ENTRY;
            }
        }
    }

    pub(super) fn has_extended_acl(file: &File, rules: Rules) -> io::Result<bool> {
        let fd = file.as_raw_fd();
        let mut info = MaybeUninit::<libc::statfs>::uninit();
        // fstatfs initializes the buffer on success.
        if unsafe { libc::fstatfs(fd, info.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let info = unsafe { info.assume_init() };
        if info.f_flags & libc::MNT_LOCAL as u32 == 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "filesystem can enforce ACLs outside the local Darwin ACL interface",
            ));
        }
        // The descriptor stays open. Darwin returns ENOENT for a path without an ACL.
        let acl = unsafe { acl_get_fd_np(fd, ACL_TYPE_EXTENDED) };
        if acl.is_null() {
            let error = io::Error::last_os_error();
            return match error.raw_os_error() {
                Some(libc::ENOENT) => Ok(false),
                _ => Err(error),
            };
        }
        let acl = Acl(acl);
        match rules {
            Rules::All => Ok(true),
            Rules::Inherited => acl.inherited_rules(),
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    use super::*;

    pub(super) fn has_extended_acl(_file: &File, _rules: Rules) -> io::Result<bool> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Vault ACL checks require Linux or macOS",
        ))
    }
}
