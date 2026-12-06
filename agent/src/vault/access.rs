//! Access metadata for existing paths replaced by Vault lifecycle operations.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, Metadata},
    path::Path,
};

#[cfg(unix)]
use anyhow::{Context, ensure};
#[cfg(unix)]
use std::{
    fs::Permissions,
    os::unix::fs::{MetadataExt, PermissionsExt, fchown},
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Access {
    #[cfg(unix)]
    mode: u32,
    #[cfg(unix)]
    uid: u32,
    #[cfg(unix)]
    gid: u32,
    #[cfg(not(unix))]
    readonly: bool,
}

impl Access {
    pub fn capture(metadata: &Metadata) -> Self {
        #[cfg(unix)]
        {
            Self {
                mode: metadata.mode() & 0o7777,
                uid: metadata.uid(),
                gid: metadata.gid(),
            }
        }
        #[cfg(not(unix))]
        Self {
            readonly: metadata.permissions().readonly(),
        }
    }

    pub fn prepare_directory(self, path: &Path) -> Result<()> {
        #[cfg(unix)]
        {
            let staged = File::open(path)?;
            let staged_access = Self::capture(&staged.metadata()?);
            Self {
                mode: 0o700 | (self.mode & 0o2000),
                gid: self.gid,
                ..staged_access
            }
            .apply(&staged)?;
        }
        #[cfg(not(unix))]
        let _ = path;
        Ok(())
    }

    pub fn apply_directory(self, path: &Path) -> Result<()> {
        #[cfg(unix)]
        {
            let staged = File::open(path)?;
            self.apply(&staged)?;
            staged.sync_all()?;
        }
        #[cfg(not(unix))]
        {
            let mut permissions = std::fs::metadata(path)?.permissions();
            permissions.set_readonly(self.readonly);
            std::fs::set_permissions(path, permissions)?;
        }
        Ok(())
    }

    pub fn apply(self, staged: &File) -> Result<()> {
        #[cfg(unix)]
        {
            let original = Self::capture(&staged.metadata()?);
            let uid = (self.uid != original.uid).then_some(self.uid);
            let gid = (self.gid != original.gid).then_some(self.gid);
            if uid.is_some() || gid.is_some() {
                fchown(staged, uid, gid)
                    .context("Cannot preserve the existing Unix owner and group")?;
            }
            // Ownership changes can clear special mode bits, so set the mode last.
            staged.set_permissions(Permissions::from_mode(self.mode))?;
            ensure!(
                Self::capture(&staged.metadata()?) == self,
                "The filesystem could not preserve the existing Unix mode and ownership"
            );
        }
        #[cfg(not(unix))]
        {
            let mut permissions = staged.metadata()?.permissions();
            permissions.set_readonly(self.readonly);
            staged.set_permissions(permissions)?;
        }
        Ok(())
    }
}
