//! External media tools need real paths. The worker owns its private directory
//! and removes it when the app closes its pipe, including after SIGKILL.
use anyhow::{Context, Result};
use std::path::Path;

mod owner {
    use super::*;
    use anyhow::ensure;
    use std::{
        fs::{self, File},
        io,
        path::PathBuf,
    };

    #[cfg(not(test))]
    const ARG: &str = "--internal-scratch-owner";
    #[cfg(not(test))]
    use std::{
        io::{BufRead, Write},
        process::{Child, Command, Stdio},
    };
    const PREFIX: &str = ".subsync-";
    const MARKER: &str = ".owner";

    fn registry() -> Result<PathBuf> {
        let dirs = directories::ProjectDirs::from("com", "bhyoo", "subsync-studio")
            .context("작업 기록 폴더를 찾지 못했습니다.")?;
        Ok(dirs
            .state_dir()
            .unwrap_or(dirs.data_local_dir())
            .join("workspaces"))
    }

    fn valid_name(name: &str) -> bool {
        name.strip_prefix(PREFIX)
            .is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
    }

    fn private_file(path: &Path) -> std::io::Result<File> {
        let mut options = File::options();
        options.create_new(true).write(true).read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path)
    }

    // Persist the parent before giving the caller permission to write any files.
    // OsString's serde representation also preserves non-UTF-8 Unix paths.
    #[cfg(not(test))]
    fn register(folder: &Path, name: &str) -> Result<(File, PathBuf)> {
        let root = registry()?;
        fs::create_dir_all(&root)?;
        let record = root.join(name);
        let mut lease = private_file(&record)?;
        let result = (|| -> Result<()> {
            lease.lock_shared()?;
            serde_json::to_writer(&mut lease, folder.parent().unwrap().as_os_str())?;
            lease.sync_all()?;
            let mut marker = private_file(&folder.join(MARKER))?;
            marker.write_all(name.as_bytes())?;
            marker.sync_all()?;
            #[cfg(target_os = "linux")]
            {
                File::open(root)?.sync_all()?;
                File::open(folder)?.sync_all()?;
            }
            Ok(())
        })();
        if let Err(e) = result {
            let _ = fs::remove_file(&record);
            return Err(e);
        }
        Ok((lease, record))
    }

    fn recover_record(record: &Path, name: &str) -> Result<()> {
        let lease = File::options().read(true).write(true).open(record)?;
        if let Err(err) = lease.try_lock() {
            return match err {
                fs::TryLockError::WouldBlock => Ok(()),
                fs::TryLockError::Error(e) => Err(e.into()),
            };
        }
        let parent = PathBuf::from(serde_json::from_reader::<_, std::ffi::OsString>(&lease)?);
        ensure!(parent.is_absolute(), "invalid parent");
        let folder = parent.join(name);
        match folder.symlink_metadata() {
            Ok(meta) => {
                ensure!(
                    meta.is_dir() && folder.canonicalize()? == folder,
                    "workspace was replaced"
                );
                let marker = folder.join(MARKER);
                ensure!(
                    marker.symlink_metadata()?.is_file() && fs::read(&marker)? == name.as_bytes(),
                    "workspace identity changed"
                );
                // Never recurse through a recovered path or remove unexpected user files.
                for entry in fs::read_dir(&folder)? {
                    let entry = entry?;
                    let filename = entry.file_name();
                    if filename == MARKER {
                        continue;
                    }
                    let filename = filename.to_str().context("unexpected filename")?;
                    let scratch_file = matches!(
                        filename,
                        "reference.srt" | "fallback.srt" | "corrected.srt" | "verify.srt"
                    ) || filename
                        .strip_suffix(".mkv")
                        .unwrap_or(filename)
                        .strip_prefix(".tmp")
                        .is_some_and(|s| {
                            s.len() == 6 && s.bytes().all(|b| b.is_ascii_alphanumeric())
                        });
                    if scratch_file && entry.file_type()?.is_file() {
                        fs::remove_file(entry.path())?;
                    }
                }
                fs::remove_file(marker)?;
                match fs::remove_dir(folder) {
                    Ok(()) => (),
                    Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => (),
                    Err(e) => return Err(e.into()),
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // Keep records for disconnected drives until their parent is available.
                if !parent.is_dir() {
                    return Ok(());
                }
            }
            Err(e) => return Err(e.into()),
        }
        fs::remove_file(record)?;
        Ok(())
    }

    pub fn recover() {
        let Ok(root) = registry() else { return };
        recover_in(&root);
    }

    fn recover_in(root: &Path) {
        let Ok(records) = fs::read_dir(root) else {
            return;
        };
        for entry in records.flatten() {
            let filename = entry.file_name();
            if let Some(name) = filename.to_str()
                && valid_name(name)
                && entry.file_type().is_ok_and(|t| t.is_file())
                && let Err(e) = recover_record(&entry.path(), name)
            {
                eprintln!("Subsync Studio: skipped {name}: {e}");
            }
        }
    }

    #[cfg(not(test))]
    pub fn run_if_requested() -> bool {
        if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(ARG)) {
            return false;
        }
        if let Err(err) = own_directory() {
            eprintln!("Subsync Studio: {err:#}");
            std::process::exit(1);
        }
        true
    }

    #[cfg(not(test))]
    fn own_directory() -> Result<()> {
        let parent = std::env::args_os()
            .nth(2)
            .context("Missing scratch parent")?;
        let mut options = tempfile::Builder::new();
        options.prefix(PREFIX).rand_bytes(16);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            options.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let folder = options.tempdir_in(fs::canonicalize(parent)?)?;
        // Only send the generated ASCII basename. The parent can contain any OS bytes.
        let name = folder
            .path()
            .file_name()
            .and_then(|n| n.to_str())
            .context("Invalid scratch name")?;
        let (_lease, record) = register(folder.path(), name)?;
        let result = (|| -> io::Result<()> {
            let mut out = io::stdout().lock();
            writeln!(out, "{name}")?;
            out.flush()?;
            io::copy(&mut io::stdin().lock(), &mut io::sink())?;
            Ok(())
        })();
        folder.close()?;
        fs::remove_file(record)?;
        result?;
        Ok(())
    }

    #[cfg(not(test))]
    pub struct Workspace {
        worker: Child,
        path: PathBuf,
        lease: Option<File>,
    }
    #[cfg(not(test))]
    impl Workspace {
        pub fn new(parent: &Path) -> Result<Self> {
            let mut command = Command::new(std::env::current_exe()?);
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                command.process_group(0);
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x0800_0000);
            }
            let worker = command
                .arg(ARG)
                .arg(parent)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .context("임시 작업 폴더 관리자를 시작하지 못했습니다.")?;
            let mut workspace = Self {
                worker,
                path: parent.to_owned(),
                lease: None,
            };
            let mut name = String::new();
            io::BufReader::new(workspace.worker.stdout.take().unwrap()).read_line(&mut name)?;
            let name = name.trim_end();
            ensure!(
                valid_name(name),
                "임시 작업 폴더를 만들지 못했습니다. 저장 위치의 권한과 공간을 확인하세요."
            );
            let lease = File::open(registry()?.join(name))?;
            lease.lock_shared()?;
            workspace.lease = Some(lease);
            workspace.path.push(name);
            Ok(workspace)
        }
        pub fn path(&self) -> &Path {
            &self.path
        }
    }
    #[cfg(not(test))]
    impl Drop for Workspace {
        fn drop(&mut self) {
            drop(self.lease.take());
            drop(self.worker.stdin.take());
            let _ = self.worker.wait();
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Commands started by other tests briefly inherit open files, and their locks,
        /// between fork and exec. Recovery skips such records and gets them on a later run.
        fn recover_released(root: &Path, record: &Path) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            recover_in(root);
            while record.exists() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(10));
                recover_in(root);
            }
        }

        #[test]
        fn cleanup_waits_for_both_users_and_skips_unrelated_files() -> Result<()> {
            let root = tempfile::tempdir()?;
            let parent = root.path().join("output");
            let name = ".subsync-0123456789abcdef";
            let folder = parent.join(name);
            fs::create_dir_all(&folder)?;
            let record = root.path().join(name);
            let owner = private_file(&record)?;
            serde_json::to_writer(&owner, parent.as_os_str())?;
            owner.lock_shared()?;
            let app = File::open(&record)?;
            app.lock_shared()?;
            fs::write(folder.join(MARKER), name)?;
            let scratch = folder.join(".tmpabZ123.mkv");
            fs::write(&scratch, b"unfinished")?;
            fs::write(folder.join("corrected.srt"), b"subtitle")?;
            let other = folder.join("original.mkv");
            fs::write(&other, b"keep")?;
            recover_in(root.path());
            assert!(scratch.exists());
            drop(owner);
            recover_in(root.path());
            assert!(scratch.exists());
            drop(app);
            recover_released(root.path(), &record);
            assert!(
                !scratch.exists() && !record.exists() && !folder.join("corrected.srt").exists()
            );
            assert_eq!(fs::read(other)?, b"keep");
            Ok(())
        }

        #[test]
        fn remounted_drive_requires_matching_marker() -> Result<()> {
            let root = tempfile::tempdir()?;
            let parent = root.path().join("drive");
            let name = ".subsync-fedcba9876543210";
            let folder = parent.join(name);
            let record = root.path().join(name);
            serde_json::to_writer(private_file(&record)?, parent.as_os_str())?;
            recover_in(root.path());
            assert!(record.exists());
            fs::create_dir_all(&folder)?;
            fs::write(folder.join(MARKER), "someone else")?;
            fs::write(folder.join("reference.srt"), b"keep")?;
            recover_in(root.path());
            assert!(record.exists() && folder.join("reference.srt").exists());
            fs::write(folder.join(MARKER), name)?;
            recover_released(root.path(), &record);
            assert!(!folder.exists() && !record.exists());
            Ok(())
        }
    }
}
pub(crate) use owner::recover;
#[cfg(not(test))]
pub(crate) use owner::{Workspace, run_if_requested};

// A unit-test executable starts libtest, not the application's entry point.
#[cfg(test)]
pub(crate) struct Workspace(tempfile::TempDir);
#[cfg(test)]
impl Workspace {
    pub fn new(parent: &Path) -> Result<Self> {
        Ok(Self(
            tempfile::tempdir_in(parent).context("temporary workspace")?,
        ))
    }
    pub fn path(&self) -> &Path {
        self.0.path()
    }
}
