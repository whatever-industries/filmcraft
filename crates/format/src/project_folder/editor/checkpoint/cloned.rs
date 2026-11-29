//! A shared editor on a clone-capable local volume can pin a complete recovery
//! generation without consuming the payloads of other editors' timelines.
use super::{CheckpointWrite, FileStamp, directory, stage_record};
use crate::project_folder::{FolderDirectory, check_hash, digest, invalid, revisions, verified_bytes};
use filmcraft_project::ProjectItem;
use rustix::fs::{CloneFlags, Mode, OFlags, fclonefileat, open};
use std::{collections::BTreeSet, fs, io, os::unix::fs::MetadataExt, path::Path, time::Instant};

impl super::CheckpointStore {
    pub fn publish_shared_trim(
        &mut self,
        session: &Path,
        path: &Path,
        expected: &str,
        saved: &ProjectItem,
        working: &ProjectItem,
        mut marker: impl FnMut(&str, usize, &str) -> io::Result<usize>,
    ) -> io::Result<CheckpointWrite> {
        let folder = path.parent().ok_or_else(|| invalid("missing project directory"))?;
        if fs::metadata(folder)?.dev() == fs::metadata(session)?.dev() {
            match self.publish_cloned(session, path, expected, saved, working, &mut marker) {
                Err(e) if matches!(e.kind(), io::ErrorKind::Unsupported | io::ErrorKind::CrossesDevices) => {}
                result => return result,
            }
        }
        // Network and cross-volume storage retain the complete streaming recovery path.
        self.publish_trim(session, path, expected, (saved, working), None, |root, bytes, name| {
            let _guard = crate::project_folder::lock_source_revision(path, expected)?;
            marker(root, bytes, name)
        })
    }

    fn publish_cloned(
        &mut self,
        session: &Path,
        path: &Path,
        expected: &str,
        saved: &ProjectItem,
        working: &ProjectItem,
        marker: &mut impl FnMut(&str, usize, &str) -> io::Result<usize>,
    ) -> io::Result<CheckpointWrite> {
        let start = Instant::now();
        let folder = path.parent().ok_or_else(|| invalid("missing project directory"))?;
        let (_, mut records) = revisions::read_base(folder, expected)?;
        let dir = FolderDirectory::open(path)?;
        if dir.revision != expected || dir.is_sequence_copy(saved.id) {
            return Err(invalid("stale or unsupported shared recovery base"));
        }
        let mut remaining = dir.remaining_item_bytes;
        let key = records.items.iter_mut().find(|(id, _)| *id == saved.id.0).ok_or_else(|| invalid("missing edited sequence"))?;
        let edited = super::relink::edited_bytes(&dir, &verified_bytes(folder, &key.1, &mut remaining)?, saved, working)?;
        key.1 = digest(&edited);
        let name = dir.envelope["project"]["name"].as_str().ok_or_else(|| invalid("missing project name"))?;
        let root = directory(session, true)?;
        let blobs = super::checked_directory(root.join("cloned-records"), true)?;
        let pending = tempfile::tempdir_in(&blobs)?;
        let destination = fs::File::open(pending.path())?;
        let edited_key = key.1.clone();
        records.revision = None;
        let index = super::ClonedIndex { cloned_records: records };
        let bytes = serde_json::to_vec(&index)?;
        if bytes.len() as u64 > crate::project_folder::MANIFEST_LIMIT {
            return Err(invalid("checkpoint manifest exceeds size limit"));
        }
        let serialization = start.elapsed();
        let writing = Instant::now();
        let mut live = BTreeSet::new();
        let mut total = 0u64;
        for hash in super::hashes(&index.cloned_records) {
            check_hash(hash)?;
            let target = blobs.join(hash);
            if live.insert(hash.as_str()) {
                let prior = self.clones.get(hash);
                if prior.is_none() || FileStamp::read(&target).ok().as_ref() != prior {
                    if hash == &edited_key {
                        crate::atomic_write_no_follow(&target, &edited)?;
                    } else {
                        clone_record(&folder.join(hash), &destination, pending.path(), &target, hash)?;
                    }
                    self.clones.insert(hash.clone(), FileStamp::read(&target)?);
                }
            }
            total = total.saturating_add(self.clones.get(hash).ok_or_else(|| invalid("missing checkpoint record"))?.len);
            if total > crate::MAX_PROJECT_BYTES {
                return Err(invalid("checkpoint exceeds the project size limit"));
            }
        }
        crate::atomic::sync_directory(&blobs)?;
        let hash = digest(&bytes);
        match stage_record(&root.join(&hash), &bytes) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && super::read_member(&root.join(&hash), crate::project_folder::MANIFEST_LIMIT)? == bytes => {}
            result => result?,
        }
        crate::atomic::sync_directory(&root)?;
        let guard = crate::project_folder::lock_source_revision(path, expected)?;
        let written = bytes.len() + edited.len();
        let marker_bytes = marker(&hash, written, name)?;
        drop(guard);
        let cleanup_error = (|| -> io::Result<()> {
            crate::atomic::sync_directory(session)?;
            for entry in fs::read_dir(&blobs)? {
                let entry = entry?;
                let name = entry.file_name();
                if let Some(key) = name.to_str().filter(|key| super::is_digest(key) && !live.contains(key)) {
                    fs::remove_file(entry.path())?;
                    self.clones.remove(key);
                }
            }
            for entry in fs::read_dir(&root)? {
                let entry = entry?;
                if entry.file_name().to_str().is_some_and(|key| super::is_digest(key) && key != hash) {
                    fs::remove_file(entry.path())?;
                }
            }
            Ok(())
        })()
        .err();
        Ok(CheckpointWrite { bytes: written + marker_bytes, serialize: serialization, write: writing.elapsed(), cleanup_error })
    }
}

fn clone_record(source: &Path, destination: &fs::File, staging: &Path, target: &Path, hash: &str) -> io::Result<()> {
    let input = fs::File::from(open(source, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())?);
    let metadata = input.metadata()?;
    if !metadata.is_file() || metadata.len() > crate::MAX_PROJECT_BYTES {
        return Err(invalid("expected a bounded regular checkpoint source"));
    }
    let stamp = FileStamp::from_metadata(&metadata)?;
    fclonefileat(&input, destination, hash, CloneFlags::NOFOLLOW | CloneFlags::NOOWNERCOPY)?;
    if FileStamp::from_metadata(&input.metadata()?)? != stamp {
        return Err(invalid("source changed during checkpoint"));
    }
    let staged = staging.join(hash);
    fs::File::open(&staged)?.sync_all()?;
    fs::rename(staged, target)
}
