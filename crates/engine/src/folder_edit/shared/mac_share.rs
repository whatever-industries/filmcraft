//! Apple SMB and local APFS clients can both acquire an exclusive lock on the
//! same file. Require the serving Mac to join through SMB as well.
use super::{Result, fail};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Deserialize)]
struct Share {
    path: PathBuf,
    smb_shared: u8,
}

fn exported(directory: &Path, shares: BTreeMap<String, Share>) -> io::Result<bool> {
    let directory = directory.canonicalize()?;
    let mut ancestors = Vec::new();
    for path in directory.ancestors() {
        let entry = path.metadata()?;
        ancestors.push((entry.dev(), entry.ino()));
    }
    for share in shares.into_values().filter(|share| share.smb_shared != 0) {
        match share.path.metadata() {
            Ok(entry) if ancestors.contains(&(entry.dev(), entry.ino())) => return Ok(true),
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

pub(super) fn check_route(directory: &Path) -> Result<()> {
    let output = Command::new("/usr/sbin/sharing").args(["-l", "-f", "json"]).output().map_err(fail)?;
    if !output.status.success() {
        return Err(fail("unable to check SMB shares before joining the shared bin trial"));
    }
    let shares = serde_json::from_slice(&output.stdout).map_err(fail)?;
    if exported(directory, shares).map_err(fail)? {
        return Err(fail("open the project through its SMB share on this Mac so all editors use the same file locks"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_descendants_of_an_active_export_require_the_smb_route() {
        let root = tempfile::tempdir().unwrap();
        let share = root.path().join("Cuts");
        let project = share.join("project");
        let sibling = root.path().join("Cuts2");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir(&sibling).unwrap();
        let alias = root.path().join("alias");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        let shares = |smb_shared| BTreeMap::from([("trial".into(), Share { path: share.clone(), smb_shared })]);
        assert!(exported(&alias, shares(1)).unwrap());
        assert!(!exported(&sibling, shares(1)).unwrap());
        assert!(!exported(&project, shares(0)).unwrap());
    }
}
