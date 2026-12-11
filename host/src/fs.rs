//! Filesystem access, as the emulated program sees it.
//!
//! Natively this is a thin wrapper over `std::fs`. In the browser there is no
//! filesystem at all, so the wasm build serves an in-memory tree that the page
//! fills in before starting the program (see [`mount`]).

use std::{
    io::{Read, Result, Seek, Write},
    path::{Path, PathBuf},
};

/// How to open a file, mirroring the subset of `std::fs::OpenOptions` that
/// CreateFile needs.
#[derive(Default, Clone, Copy)]
pub struct OpenOptions {
    pub read: bool,
    pub write: bool,
    pub create: bool,
    /// Fail if the file already exists.
    pub create_new: bool,
    pub truncate: bool,
}

impl OpenOptions {
    pub fn new() -> Self {
        Default::default()
    }

    pub fn read(&mut self, read: bool) -> &mut Self {
        self.read = read;
        self
    }
    pub fn write(&mut self, write: bool) -> &mut Self {
        self.write = write;
        self
    }
    pub fn create(&mut self, create: bool) -> &mut Self {
        self.create = create;
        self
    }
    pub fn create_new(&mut self, create_new: bool) -> &mut Self {
        self.create_new = create_new;
        self
    }
    pub fn truncate(&mut self, truncate: bool) -> &mut Self {
        self.truncate = truncate;
        self
    }

    pub fn open(&self, path: impl AsRef<Path>) -> Result<File> {
        open(path.as_ref(), *self)
    }
}

/// File information that can be queried without changing the open handle's offset.
pub struct FileInfo {
    pub length: u64,
    pub created: Option<std::time::SystemTime>,
    pub accessed: Option<std::time::SystemTime>,
    pub modified: Option<std::time::SystemTime>,
    pub is_directory: bool,
    pub read_only: bool,
    pub volume: u32,
    pub links: u32,
    pub file_index: u64,
}

/// One entry of a directory listing.
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub len: u64,
}

pub fn read(path: impl AsRef<Path>) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    OpenOptions::new()
        .read(true)
        .open(path)?
        .read_to_end(&mut buf)?;
    Ok(buf)
}

#[cfg(not(target_family = "wasm"))]
mod imp {
    use super::*;

    pub struct File(std::fs::File);

    impl File {
        pub fn info(&self) -> Result<FileInfo> {
            let metadata = self.0.metadata()?;
            #[cfg(unix)]
            let (volume, links, file_index) = {
                use std::os::unix::fs::MetadataExt;
                (
                    metadata.dev() as u32,
                    metadata.nlink() as u32,
                    metadata.ino(),
                )
            };
            #[cfg(not(unix))]
            let (volume, links, file_index) = (0, 1, 0);
            Ok(FileInfo {
                length: metadata.len(),
                created: metadata.created().ok(),
                accessed: metadata.accessed().ok(),
                modified: metadata.modified().ok(),
                is_directory: metadata.is_dir(),
                read_only: metadata.permissions().readonly(),
                volume,
                links,
                file_index,
            })
        }

        pub fn set_len(&mut self, len: u64) -> Result<()> {
            self.0.set_len(len)
        }
    }

    impl Read for File {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for File {
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            self.0.write(buf)
        }
        fn flush(&mut self) -> Result<()> {
            self.0.flush()
        }
    }

    impl Seek for File {
        fn seek(&mut self, pos: std::io::SeekFrom) -> Result<u64> {
            self.0.seek(pos)
        }
    }

    /// With `THESEUS_OVERLAY` set, the program's writes go to that directory
    /// instead of the one it runs in (the root of its C: drive), and it reads
    /// its own writes back from there: the root stays as it was. Files it
    /// deletes from the root are listed in `<overlay>.deleted` instead.
    struct Overlay {
        root: PathBuf,
        upper: PathBuf,
        /// Paths, relative to the root, deleted from it.
        deleted: std::sync::Mutex<std::collections::BTreeSet<PathBuf>>,
    }

    fn overlay() -> Option<&'static Overlay> {
        static OVERLAY: std::sync::OnceLock<Option<Overlay>> = std::sync::OnceLock::new();
        OVERLAY
            .get_or_init(|| {
                let upper = PathBuf::from(std::env::var_os("THESEUS_OVERLAY")?);
                std::fs::create_dir_all(&upper).ok()?;
                let upper = upper.canonicalize().ok()?;
                let deleted =
                    std::fs::read_to_string(upper.with_extension("deleted")).unwrap_or_default();
                Some(Overlay {
                    root: std::env::current_dir().ok()?,
                    upper,
                    deleted: std::sync::Mutex::new(deleted.lines().map(PathBuf::from).collect()),
                })
            })
            .as_ref()
    }

    impl Overlay {
        /// The path relative to the root, if it is under the root (or under
        /// the overlay, which stands in for it).
        fn relative(&self, path: &Path) -> Option<PathBuf> {
            let path = std::env::current_dir().ok()?.join(path);
            let rel = path
                .strip_prefix(&self.upper)
                .or_else(|_| path.strip_prefix(&self.root))
                .ok()?;
            Some(rel.to_path_buf())
        }

        /// Where to read `path` from: the overlay's copy if there is one, and
        /// nowhere that exists if the program deleted it.
        fn read(&self, path: &Path) -> PathBuf {
            match self.relative(path) {
                Some(rel)
                    if self.upper.join(&rel).symlink_metadata().is_ok()
                        || self.is_deleted(&rel) =>
                {
                    self.upper.join(rel)
                }
                Some(rel) => self.root.join(rel),
                None => path.to_path_buf(),
            }
        }

        fn is_deleted(&self, rel: &Path) -> bool {
            self.deleted.lock().unwrap().contains(rel)
        }

        fn set_deleted(&self, rel: &Path, deleted: bool) {
            let mut list = self.deleted.lock().unwrap();
            let changed = if deleted {
                list.insert(rel.to_path_buf())
            } else {
                list.remove(rel)
            };
            if changed {
                let text: String = list.iter().map(|p| format!("{}\n", p.display())).collect();
                if let Err(err) = std::fs::write(self.upper.with_extension("deleted"), text) {
                    log::error!("overlay: keeping the list of deleted files: {err}");
                }
            }
        }

        /// Delete `path`: the overlay's copy, and the root's by listing it.
        fn remove(&self, path: &Path) -> Result<()> {
            let Some(rel) = self.relative(path) else {
                return std::fs::remove_file(path);
            };
            let upper = self.upper.join(&rel);
            let in_upper = upper.symlink_metadata().is_ok();
            let in_root = !self.is_deleted(&rel) && self.root.join(&rel).is_file();
            if !in_upper && !in_root {
                return Err(std::io::ErrorKind::NotFound.into());
            }
            if in_upper {
                std::fs::remove_file(&upper)?;
            }
            if in_root {
                self.set_deleted(&rel, true);
            }
            Ok(())
        }

        /// Where to write `path`: in the overlay, with the root's contents
        /// copied up first when `keep` says they are still wanted.
        fn write(&self, path: &Path, keep: bool) -> Result<PathBuf> {
            let Some(rel) = self.relative(path) else {
                return Ok(path.to_path_buf());
            };
            let (upper, lower) = (self.upper.join(&rel), self.root.join(&rel));
            if upper.symlink_metadata().is_err() {
                if let Some(parent) = upper.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                if keep && !self.is_deleted(&rel) && lower.is_file() {
                    std::fs::copy(&lower, &upper)?;
                }
            }
            self.set_deleted(&rel, false);
            Ok(upper)
        }
    }

    fn read_path(path: &Path) -> PathBuf {
        overlay().map_or_else(|| path.to_path_buf(), |o| o.read(path))
    }

    pub fn open(path: &Path, options: OpenOptions) -> Result<File> {
        let mut opts = std::fs::OpenOptions::new();
        opts.read(options.read)
            .write(options.write)
            .create(options.create)
            .create_new(options.create_new)
            .truncate(options.truncate);
        let path = match overlay() {
            Some(o) if options.write || options.create || options.create_new => {
                if options.create_new && o.read(path).symlink_metadata().is_ok() {
                    return Err(std::io::ErrorKind::AlreadyExists.into());
                }
                o.write(path, !options.truncate)?
            }
            Some(o) => o.read(path),
            None => path.to_path_buf(),
        };
        opts.open(path).map(File)
    }

    fn list(path: &Path, entries: &mut Vec<DirEntry>) -> Result<()> {
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if entries.iter().any(|e| e.name == name) {
                continue;
            }
            let meta = entry.metadata().ok();
            entries.push(DirEntry {
                name,
                is_dir: meta.as_ref().map(|m| m.is_dir()).unwrap_or(false),
                len: meta.as_ref().map(|m| m.len()).unwrap_or(0),
            });
        }
        Ok(())
    }

    pub fn read_dir(path: &Path) -> Result<Vec<DirEntry>> {
        let mut entries = Vec::new();
        let Some((o, rel)) = overlay().and_then(|o| Some((o, o.relative(path)?))) else {
            list(path, &mut entries)?;
            return Ok(entries);
        };
        // The overlay's entries hide the root's of the same name.
        let upper = list(&o.upper.join(&rel), &mut entries);
        let from_upper = entries.len();
        let lower = list(&o.root.join(&rel), &mut entries);
        upper.or(lower)?;
        let mut index = 0;
        entries.retain(|entry| {
            index += 1;
            index <= from_upper || !o.is_deleted(&rel.join(&entry.name))
        });
        Ok(entries)
    }

    pub fn remove_file(path: &Path) -> Result<()> {
        match overlay() {
            Some(o) => o.remove(path),
            None => std::fs::remove_file(path),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn rename(source: &Path, dest: &Path) -> Result<()> {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};

        let (source, dest) = match overlay() {
            Some(o) => {
                if o.read(dest).symlink_metadata().is_ok() {
                    return Err(std::io::ErrorKind::AlreadyExists.into());
                }
                let moved = (o.write(source, true)?, o.write(dest, false)?);
                // The root's copy, if any, went up to the overlay and moves on
                // from there; listing it deleted is all that is left to do.
                if let Some(rel) = o.relative(source) {
                    if o.root.join(&rel).is_file() {
                        o.set_deleted(&rel, true);
                    }
                }
                moved
            }
            None => (source.to_path_buf(), dest.to_path_buf()),
        };
        let source = CString::new(source.as_os_str().as_bytes())?;
        let dest = CString::new(dest.as_os_str().as_bytes())?;
        // Both path buffers are NUL-terminated and live through the call.
        #[cfg(target_os = "macos")]
        let status = unsafe { libc::renamex_np(source.as_ptr(), dest.as_ptr(), libc::RENAME_EXCL) };
        #[cfg(target_os = "linux")]
        let status = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                source.as_ptr(),
                libc::AT_FDCWD,
                dest.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if status != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub fn rename(source: &Path, dest: &Path) -> Result<()> {
        if read_path(dest).symlink_metadata().is_ok() {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        let (source, dest) = match overlay() {
            Some(o) => {
                let moved = (o.write(source, true)?, o.write(dest, false)?);
                if let Some(rel) = o.relative(source) {
                    if o.root.join(&rel).is_file() {
                        o.set_deleted(&rel, true);
                    }
                }
                moved
            }
            None => (source.to_path_buf(), dest.to_path_buf()),
        };
        std::fs::rename(source, dest)
    }

    pub fn create_dir(path: &Path) -> Result<()> {
        match overlay() {
            Some(o) => {
                if o.read(path).exists() {
                    return Err(std::io::ErrorKind::AlreadyExists.into());
                }
                std::fs::create_dir(o.write(path, false)?)
            }
            None => std::fs::create_dir(path),
        }
    }

    pub fn exists(path: &Path) -> bool {
        read_path(path).exists()
    }

    pub fn is_dir(path: &Path) -> bool {
        read_path(path).is_dir()
    }

    /// Under an overlay, a directory only it has is still reported where the
    /// program thinks it is: under the root.
    pub fn current_dir() -> Result<PathBuf> {
        let cwd = std::env::current_dir()?;
        Ok(match overlay() {
            Some(o) => match cwd.strip_prefix(&o.upper) {
                Ok(rel) => o.root.join(rel),
                Err(_) => cwd,
            },
            None => cwd,
        })
    }

    pub fn set_current_dir(path: &Path) -> Result<()> {
        std::env::set_current_dir(read_path(path))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn overlay_leaves_the_root_alone() {
            let base = std::env::temp_dir().join(format!("theseus-overlay-{}", std::process::id()));
            let (root, upper) = (base.join("root"), base.join("upper"));
            std::fs::create_dir_all(&root).unwrap();
            std::fs::create_dir_all(&upper).unwrap();
            std::fs::write(root.join("a.txt"), "root").unwrap();
            let o = Overlay {
                root: root.clone(),
                upper: upper.clone(),
                deleted: Default::default(),
            };
            let a = root.join("a.txt");

            // Writing keeps the root's contents but changes only the overlay.
            let w = o.write(&a, true).unwrap();
            std::fs::write(&w, "changed").unwrap();
            assert_eq!(std::fs::read_to_string(o.read(&a)).unwrap(), "changed");
            assert_eq!(std::fs::read_to_string(&a).unwrap(), "root");

            // Deleting hides the root's file without touching it.
            o.remove(&a).unwrap();
            assert!(!o.read(&a).exists());
            assert!(a.exists());
            assert!(o.remove(&a).is_err());
            assert!(
                std::fs::read_to_string(upper.with_extension("deleted"))
                    .unwrap()
                    .contains("a.txt")
            );

            // Opening it to write again does not bring back the root's copy.
            let w = o.write(&a, true).unwrap();
            assert!(!w.exists());
            assert!(!o.is_deleted(Path::new("a.txt")));

            std::fs::remove_dir_all(&base).unwrap();
        }
    }
}

#[cfg(target_family = "wasm")]
mod imp {
    use std::{
        collections::{BTreeMap, BTreeSet},
        sync::{Mutex, MutexGuard},
    };

    use super::*;

    /// An in-memory filesystem, keyed by absolute '/'-separated path.
    /// Mounted files imply their parent directories.
    #[derive(Default)]
    struct MemFs {
        files: BTreeMap<String, Vec<u8>>,
        directories: BTreeSet<String>,
        cwd: String,
    }

    impl MemFs {
        fn is_dir(&self, path: &str) -> bool {
            let prefix = dir_prefix(path);
            path == "/"
                || self.directories.contains(path)
                || self
                    .files
                    .range(prefix.clone()..)
                    .next()
                    .is_some_and(|(name, _)| name.starts_with(&prefix))
        }
    }

    static FS: Mutex<Option<MemFs>> = Mutex::new(None);

    fn fs() -> MutexGuard<'static, Option<MemFs>> {
        let mut fs = FS.lock().unwrap();
        if fs.is_none() {
            *fs = Some(MemFs {
                files: Default::default(),
                directories: Default::default(),
                cwd: "/".into(),
            });
        }
        fs
    }

    fn normalize(path: &Path) -> String {
        let path = path.to_string_lossy().replace('\\', "/");
        let mut parts: Vec<String> = Vec::new();
        if !path.starts_with('/') {
            let cwd = fs().as_ref().unwrap().cwd.clone();
            parts.extend(cwd.split('/').filter(|p| !p.is_empty()).map(String::from));
        }
        for part in path.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                part => parts.push(part.to_string()),
            }
        }
        format!("/{}", parts.join("/"))
    }

    fn not_found() -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::NotFound, "no such file")
    }

    /// Add a file to the in-memory filesystem. The page calls this for each
    /// file of the program's data before starting it.
    pub fn mount(path: &str, data: Vec<u8>) {
        let path = normalize(Path::new(path));
        fs().as_mut().unwrap().files.insert(path, data);
    }

    pub struct File {
        path: String,
        data: Vec<u8>,
        pos: u64,
        writable: bool,
        dirty: bool,
    }

    impl File {
        pub fn info(&self) -> Result<FileInfo> {
            Ok(FileInfo {
                length: self.data.len() as u64,
                created: None,
                accessed: None,
                modified: None,
                is_directory: false,
                read_only: false,
                volume: 0,
                links: 1,
                file_index: 0,
            })
        }

        pub fn set_len(&mut self, len: u64) -> Result<()> {
            self.data.resize(len as usize, 0);
            self.dirty = true;
            Ok(())
        }

        fn store(&mut self) {
            if !self.dirty {
                return;
            }
            self.dirty = false;
            fs().as_mut()
                .unwrap()
                .files
                .insert(self.path.clone(), self.data.clone());
            crate::host().persist_file(&self.path, &self.data);
        }
    }

    impl Drop for File {
        fn drop(&mut self) {
            self.store();
        }
    }

    impl Read for File {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            let start = (self.pos as usize).min(self.data.len());
            let n = buf.len().min(self.data.len() - start);
            buf[..n].copy_from_slice(&self.data[start..start + n]);
            self.pos += n as u64;
            Ok(n)
        }
    }

    impl Write for File {
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            if !self.writable {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "file not open for writing",
                ));
            }
            let start = self.pos as usize;
            if self.data.len() < start + buf.len() {
                self.data.resize(start + buf.len(), 0);
            }
            self.data[start..start + buf.len()].copy_from_slice(buf);
            self.pos += buf.len() as u64;
            self.dirty = true;
            Ok(buf.len())
        }

        fn flush(&mut self) -> Result<()> {
            self.store();
            Ok(())
        }
    }

    impl Seek for File {
        fn seek(&mut self, pos: std::io::SeekFrom) -> Result<u64> {
            use std::io::SeekFrom::*;
            let base = match pos {
                Start(n) => n as i64,
                Current(n) => self.pos as i64 + n,
                End(n) => self.data.len() as i64 + n,
            };
            if base < 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "seek before start",
                ));
            }
            self.pos = base as u64;
            Ok(self.pos)
        }
    }

    pub fn open(path: &Path, options: OpenOptions) -> Result<File> {
        let path = normalize(path);
        let state = fs();
        let state = state.as_ref().unwrap();
        if state.is_dir(&path) {
            return Err(std::io::ErrorKind::IsADirectory.into());
        }
        let existing = state.files.get(&path).cloned();
        if existing.is_some() && options.create_new {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "file exists",
            ));
        }
        let data = match existing {
            Some(data) if !options.truncate => data,
            Some(_) => Vec::new(),
            None if options.create || options.create_new => Vec::new(),
            None => return Err(not_found()),
        };
        Ok(File {
            path,
            data,
            pos: 0,
            writable: options.write,
            // A newly created file exists even if nothing is written to it.
            dirty: options.create || options.create_new || options.truncate,
        })
    }

    pub fn read_dir(path: &Path) -> Result<Vec<DirEntry>> {
        let dir = normalize(path);
        let prefix = dir_prefix(&dir);
        let state = fs();
        let state = state.as_ref().unwrap();
        if !state.is_dir(&dir) {
            return Err(not_found());
        }
        let mut entries: BTreeMap<String, DirEntry> = BTreeMap::new();
        for path in &state.directories {
            if let Some(name) = path
                .strip_prefix(&prefix)
                .filter(|name| !name.contains('/'))
            {
                entries.insert(
                    name.to_string(),
                    DirEntry {
                        name: name.to_string(),
                        is_dir: true,
                        len: 0,
                    },
                );
            }
        }
        for (path, data) in &state.files {
            let Some(rest) = path.strip_prefix(&prefix) else {
                continue;
            };
            match rest.split_once('/') {
                // A file directly in this directory.
                None => {
                    entries.insert(
                        rest.to_string(),
                        DirEntry {
                            name: rest.to_string(),
                            is_dir: false,
                            len: data.len() as u64,
                        },
                    );
                }
                // Something deeper: the first component is a subdirectory.
                Some((name, _)) => {
                    entries.entry(name.to_string()).or_insert_with(|| DirEntry {
                        name: name.to_string(),
                        is_dir: true,
                        len: 0,
                    });
                }
            }
        }
        Ok(entries.into_values().collect())
    }

    pub fn remove_file(path: &Path) -> Result<()> {
        let path = normalize(path);
        match fs().as_mut().unwrap().files.remove(&path) {
            Some(_) => Ok(()),
            None => Err(not_found()),
        }
    }

    pub fn create_dir(path: &Path) -> Result<()> {
        let path = normalize(path);
        let mut state = fs();
        let state = state.as_mut().unwrap();
        if state.files.contains_key(&path) || state.is_dir(&path) {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        let (parent, _) = path.rsplit_once('/').unwrap();
        if !state.is_dir(if parent.is_empty() { "/" } else { parent }) {
            return Err(not_found());
        }
        state.directories.insert(path);
        Ok(())
    }

    pub fn rename(source: &Path, dest: &Path) -> Result<()> {
        let source = normalize(source);
        let dest = normalize(dest);
        let data = {
            let mut state = fs();
            let state = state.as_mut().unwrap();
            if state.files.contains_key(&dest) || state.is_dir(&dest) {
                return Err(std::io::ErrorKind::AlreadyExists.into());
            }
            let (parent, _) = dest.rsplit_once('/').unwrap();
            if !state.is_dir(if parent.is_empty() { "/" } else { parent }) {
                return Err(not_found());
            }
            let data = state.files.remove(&source).ok_or_else(not_found)?;
            state.files.insert(dest.clone(), data.clone());
            data
        };
        crate::host().persist_file(&dest, &data);
        Ok(())
    }

    /// The prefix every path inside `dir` starts with, without doubling the
    /// slash at the root.
    fn dir_prefix(dir: &str) -> String {
        if dir.ends_with('/') {
            dir.to_string()
        } else {
            format!("{dir}/")
        }
    }

    pub fn exists(path: &Path) -> bool {
        let path = normalize(path);
        let state = fs();
        let state = state.as_ref().unwrap();
        state.files.contains_key(&path) || state.is_dir(&path)
    }

    pub fn is_dir(path: &Path) -> bool {
        let path = normalize(path);
        fs().as_ref().unwrap().is_dir(&path)
    }

    pub fn current_dir() -> Result<PathBuf> {
        Ok(PathBuf::from(&fs().as_ref().unwrap().cwd))
    }

    pub fn set_current_dir(path: &Path) -> Result<()> {
        let path = normalize(path);
        if !exists(Path::new(&path)) {
            return Err(not_found());
        }
        fs().as_mut().unwrap().cwd = path;
        Ok(())
    }
}

#[cfg(target_family = "wasm")]
pub use imp::mount;
pub use imp::{
    File, create_dir, current_dir, exists, is_dir, open, read_dir, remove_file, rename,
    set_current_dir,
};
