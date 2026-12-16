use crate::report::{Comparison, Report};
use rustix::fs::{AtFlags, FlockOperation, Mode, OFlags, linkat, openat, unlinkat};
use std::{
    fs::{File, Metadata},
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

const LIMIT: u64 = 32 * 1024;
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub struct Scope {
    directory: File,
    path: PathBuf,
}

fn leaf(name: &str) -> io::Result<&str> {
    let mut parts = Path::new(name).components();
    if name.is_empty()
        || name.len() > 128
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        || !matches!(parts.next(), Some(Component::Normal(_)))
        || parts.next().is_some()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a simple file name",
        ));
    }
    Ok(name)
}

impl Scope {
    fn identity(&self) -> io::Result<(u64, u64)> {
        let opened = self.directory.metadata()?;
        let current = std::fs::symlink_metadata(&self.path)?;
        let identity = (opened.dev(), opened.ino());
        if !current.is_dir() || (current.dev(), current.ino()) != identity {
            return Err(io::Error::other("approved directory moved or changed"));
        }
        Ok(identity)
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let path = path.canonicalize()?;
        let fd = rustix::fs::open(
            &path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        Ok(Self {
            directory: fd.into(),
            path,
        })
    }

    fn read(&self, name: &str) -> io::Result<String> {
        self.read_snapshot(name).map(|(text, _)| text)
    }

    fn read_snapshot(&self, name: &str) -> io::Result<(String, FileStamp)> {
        self.identity()?;
        let fd = openat(
            &self.directory,
            leaf(name)?,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let file = File::from(fd);
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a regular file",
            ));
        }
        let mut text = String::new();
        (&file).take(LIMIT + 1).read_to_string(&mut text)?;
        if text.len() as u64 > LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "file exceeds the report limit",
            ));
        }
        let stamp = FileStamp::from(metadata);
        if FileStamp::from(file.metadata()?) != stamp {
            return Err(io::Error::other("file changed while being read"));
        }
        Ok((text, stamp))
    }

    fn locked<T>(&self, action: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        rustix::fs::flock(&self.directory, FlockOperation::NonBlockingLockExclusive)?;
        let result = action();
        let _ = rustix::fs::flock(&self.directory, FlockOperation::Unlock);
        result
    }

    pub fn compare(&self, names: &[&str]) -> io::Result<Comparison> {
        if !(2..=24).contains(&names.len()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "choose 2–24 report files",
            ));
        }
        let mut reports = Vec::new();
        for &name in names {
            reports.push(Report::parse(name.into(), &self.read(name)?)?);
        }
        Comparison::latest(reports)
    }

    pub fn prepare(&self, source: &Scope, comparison: Comparison) -> io::Result<Draft> {
        let source_id = source.identity()?;
        let output_id = self.identity()?;
        let body = comparison.render_with_sources(&source.path);
        let previous = match self.read("summary.md") {
            Ok(value) => Some(value),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let first = if previous.is_some() { 2 } else { 1 };
        for revision in first..=128 {
            let name = if revision == 1 {
                "summary.md".into()
            } else {
                format!("summary-r{revision}.md")
            };
            match rustix::fs::statat(&self.directory, name.as_str(), AtFlags::SYMLINK_NOFOLLOW) {
                Ok(_) => continue,
                Err(rustix::io::Errno::NOENT) => {
                    return Ok(Draft {
                        name,
                        comparison,
                        body,
                        previous,
                        source_id,
                        output_id,
                        used: false,
                    });
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(io::Error::other("no free draft revision"))
    }
}

pub struct Draft {
    name: String,
    comparison: Comparison,
    body: String,
    previous: Option<String>,
    source_id: (u64, u64),
    output_id: (u64, u64),
    used: bool,
}

#[derive(Debug)]
pub struct Receipt {
    pub path: PathBuf,
    pub bytes: usize,
    undo: Option<Undo>,
}

#[derive(Debug, PartialEq, Eq)]
struct FileStamp {
    device: u64,
    inode: u64,
    length: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl From<Metadata> for FileStamp {
    fn from(meta: Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            length: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

#[derive(Debug)]
struct Undo {
    output_id: (u64, u64),
    name: String,
    text: String,
    stamp: FileStamp,
}

impl Receipt {
    pub fn undo(&mut self, output: &Scope) -> io::Result<()> {
        let undo = self
            .undo
            .as_ref()
            .ok_or_else(|| io::Error::other("undo already used"))?;
        output.locked(|| {
            if output.identity()? != undo.output_id {
                return Err(io::Error::other("original output directory is unavailable"));
            }
            let (text, stamp) = output.read_snapshot(&undo.name)?;
            if stamp != undo.stamp || text != undo.text {
                return Err(io::Error::other("draft changed; leaving it untouched"));
            }
            unlinkat(&output.directory, undo.name.as_str(), AtFlags::empty())?;
            match rustix::fs::statat(
                &output.directory,
                undo.name.as_str(),
                AtFlags::SYMLINK_NOFOLLOW,
            ) {
                Err(rustix::io::Errno::NOENT) => Ok(()),
                _ => Err(io::Error::other("could not verify draft removal")),
            }
        })?;
        self.undo = None;
        Ok(())
    }
}

impl Draft {
    pub fn destination(&self, output: &Scope) -> PathBuf {
        output.path.join(&self.name)
    }
    pub fn content(&self) -> &str {
        &self.body
    }
    pub fn diff(&self) -> String {
        let old = self
            .previous
            .iter()
            .flat_map(|text| text.lines())
            .map(|line| format!("- {line}\n"));
        let new = self.body.lines().map(|line| format!("+ {line}\n"));
        old.chain(new).collect()
    }

    pub fn publish(
        &mut self,
        source: &Scope,
        output: &Scope,
        stopped: &AtomicBool,
    ) -> io::Result<Receipt> {
        let check = || {
            if stopped.load(Ordering::Acquire) {
                Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "stopped before writing",
                ))
            } else {
                Ok(())
            }
        };
        check()?;
        if std::mem::replace(&mut self.used, true) {
            return Err(io::Error::other("draft approval already used"));
        }
        if source.identity()? != self.source_id || output.identity()? != self.output_id {
            return Err(io::Error::other("approved source or output scope changed"));
        }
        output.locked(|| {
            check()?;
            let stage = format!(
                ".piplo-{}-{}",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            );
            let fd = openat(
                &output.directory,
                stage.as_str(),
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )?;
            let mut file = File::from(fd);
            let mut staged = true;
            let result = (|| {
                file.write_all(self.body.as_bytes())?;
                file.sync_all()?;
                let names: Vec<_> = self
                    .comparison
                    .candidates
                    .iter()
                    .map(String::as_str)
                    .collect();
                let fresh = source.compare(&names)?;
                if fresh.previous != self.comparison.previous
                    || fresh.latest != self.comparison.latest
                {
                    return Err(io::Error::other(
                        "selected reports changed; prepare a fresh draft",
                    ));
                }
                let current = match output.read("summary.md") {
                    Ok(value) => Some(value),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                    Err(error) => return Err(error),
                };
                if current != self.previous {
                    return Err(io::Error::other(
                        "existing draft changed; review a fresh diff",
                    ));
                }
                check()?;
                output.identity()?;
                linkat(
                    &output.directory,
                    stage.as_str(),
                    &output.directory,
                    self.name.as_str(),
                    AtFlags::empty(),
                )?;
                unlinkat(&output.directory, stage.as_str(), AtFlags::empty())?;
                staged = false;
                let (text, stamp) = output.read_snapshot(&self.name)?;
                if text != self.body || stamp != FileStamp::from(file.metadata()?) {
                    return Err(io::Error::other("draft readback differed"));
                }
                Ok(Receipt {
                    path: self.destination(output),
                    bytes: text.len(),
                    undo: Some(Undo {
                        output_id: self.output_id,
                        name: self.name.clone(),
                        text,
                        stamp,
                    }),
                })
            })();
            if staged {
                let _ = unlinkat(&output.directory, stage.as_str(), AtFlags::empty());
            }
            result
        })
    }
}

pub fn bundled_reports() -> io::Result<Scope> {
    if let Ok(executable) = std::env::current_exe()
        && let Some(macos) = executable.parent()
        && macos.ends_with("Contents/MacOS")
        && let Some(contents) = macos.parent()
    {
        return Scope::open(&contents.join("Resources/reports"));
    }
    Scope::open(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures")
            .as_path(),
    )
}

pub fn fixture() -> io::Result<tempfile::TempDir> {
    let temp = tempfile::tempdir()?;
    std::fs::create_dir(temp.path().join("drafts"))?;
    for (name, content) in [
        (
            "r-dec.txt",
            include_bytes!("../fixtures/r-dec.txt").as_slice(),
        ),
        (
            "r-nov.txt",
            include_bytes!("../fixtures/r-nov.txt").as_slice(),
        ),
        (
            "r-oct.txt",
            include_bytes!("../fixtures/r-oct.txt").as_slice(),
        ),
    ] {
        std::fs::write(temp.path().join(name), content)?;
    }
    Ok(temp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    const NAMES: &[&str] = &["r-dec.txt", "r-oct.txt", "r-nov.txt"];

    #[test]
    fn verifies_exact_cells_and_keeps_existing_edits_and_one_shot_approval() {
        let root = fixture().unwrap();
        let source = Scope::open(root.path()).unwrap();
        let output = Scope::open(&root.path().join("drafts")).unwrap();
        let mut comparison = source.compare(NAMES).unwrap();
        assert_eq!(
            comparison,
            source
                .compare(&["r-nov.txt", "r-dec.txt", "r-oct.txt"])
                .unwrap()
        );
        comparison.focus_metrics();
        comparison.make_table();
        std::fs::write(output.path.join("summary.md"), "User edits\n").unwrap();
        let mut draft = output.prepare(&source, comparison).unwrap();
        assert!(draft.diff().starts_with("- User edits\n"));
        assert!(draft.content().contains("r-nov.txt"));
        let cells = draft.content().rsplit("\n\n").next().unwrap();
        assert_eq!(
            cells,
            "| Metric | 2026-11-01 | 2026-12-01 |\n| --- | --- | --- |\n| latency | 135 ms | 0.12 s |\n| accuracy | Missing | 98.7 % |\n"
        );
        let stop = AtomicBool::new(false);
        let receipt = draft.publish(&source, &output, &stop).unwrap();
        assert_eq!(receipt.path.file_name().unwrap(), "summary-r2.md");
        assert_eq!(
            std::fs::read_to_string(&receipt.path).unwrap(),
            draft.content()
        );
        assert_eq!(output.read("summary.md").unwrap(), "User edits\n");
        assert!(draft.publish(&source, &output, &stop).is_err());
        assert_eq!(std::fs::read_dir(&output.path).unwrap().count(), 2);
    }

    #[test]
    fn refuses_duplicate_dates_traversal_and_symlinks() {
        let root = fixture().unwrap();
        let source = Scope::open(root.path()).unwrap();
        assert!(source.compare(&["r-dec.txt", "r-dec.txt"]).is_err());
        assert!(source.compare(&["../r-oct.txt", "r-dec.txt"]).is_err());
        symlink(root.path().join("r-oct.txt"), root.path().join("alias.txt")).unwrap();
        assert!(source.compare(&["alias.txt", "r-dec.txt"]).is_err());
        let output = Scope::open(&root.path().join("drafts")).unwrap();
        symlink(
            root.path().join("r-oct.txt"),
            output.path.join("summary.md"),
        )
        .unwrap();
        assert!(
            output
                .prepare(&source, source.compare(NAMES).unwrap())
                .is_err()
        );
    }

    #[test]
    fn cancellation_lock_and_newly_occupied_destination_leave_no_extra_drafts() {
        let root = fixture().unwrap();
        let source = Scope::open(root.path()).unwrap();
        let output = Scope::open(&root.path().join("drafts")).unwrap();
        let make = || {
            output
                .prepare(&source, source.compare(NAMES).unwrap())
                .unwrap()
        };
        assert_eq!(
            make()
                .publish(&source, &output, &AtomicBool::new(true))
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
        let lock = Scope::open(&output.path).unwrap();
        rustix::fs::flock(&lock.directory, FlockOperation::NonBlockingLockExclusive).unwrap();
        assert!(
            make()
                .publish(&source, &output, &AtomicBool::new(false))
                .is_err()
        );
        assert_eq!(std::fs::read_dir(&output.path).unwrap().count(), 0);
        drop(lock);
        let mut approved = make();
        std::fs::write(output.path.join("summary.md"), "new user draft").unwrap();
        assert!(
            approved
                .publish(&source, &output, &AtomicBool::new(false))
                .is_err()
        );
        assert_eq!(output.read("summary.md").unwrap(), "new user draft");
        assert_eq!(std::fs::read_dir(&output.path).unwrap().count(), 1);
    }

    #[test]
    fn reobserves_all_candidate_dates_and_the_reviewed_revision_base() {
        let root = fixture().unwrap();
        let source = Scope::open(root.path()).unwrap();
        let output = Scope::open(&root.path().join("drafts")).unwrap();
        let stop = AtomicBool::new(false);
        let mut draft = output
            .prepare(&source, source.compare(NAMES).unwrap())
            .unwrap();
        std::fs::write(root.path().join("r-oct.txt"), "date: 2027-01-01\n").unwrap();
        assert!(draft.publish(&source, &output, &stop).is_err());
        assert_eq!(std::fs::read_dir(&output.path).unwrap().count(), 0);

        std::fs::write(output.path.join("summary.md"), "original").unwrap();
        let mut draft = output
            .prepare(&source, source.compare(NAMES).unwrap())
            .unwrap();
        std::fs::write(output.path.join("summary.md"), "new user edits").unwrap();
        assert!(draft.publish(&source, &output, &stop).is_err());
        assert_eq!(output.read("summary.md").unwrap(), "new user edits");
        assert_eq!(std::fs::read_dir(&output.path).unwrap().count(), 1);
    }

    #[test]
    fn undo_removes_only_its_verified_unedited_revision() {
        let root = fixture().unwrap();
        let source = Scope::open(root.path()).unwrap();
        let output = Scope::open(&root.path().join("drafts")).unwrap();
        let stop = AtomicBool::new(false);
        let base = output.path.join("summary.md");
        std::fs::write(&base, "keep original").unwrap();
        let publish = || {
            output
                .prepare(&source, source.compare(NAMES).unwrap())
                .unwrap()
                .publish(&source, &output, &stop)
                .unwrap()
        };
        let mut first = publish();
        first.undo(&output).unwrap();
        assert!(!first.path.exists());
        assert!(first.undo(&output).is_err());
        let mut edited = publish();
        std::fs::write(&edited.path, "user edited revision").unwrap();
        assert!(edited.undo(&output).is_err());
        assert_eq!(
            std::fs::read_to_string(&edited.path).unwrap(),
            "user edited revision"
        );
        let mut replaced = publish();
        let same_text = std::fs::read_to_string(&replaced.path).unwrap();
        std::fs::rename(&replaced.path, output.path.join("moved.md")).unwrap();
        std::fs::write(&replaced.path, &same_text).unwrap();
        assert!(replaced.undo(&output).is_err());
        assert_eq!(std::fs::read_to_string(&replaced.path).unwrap(), same_text);
        assert_eq!(std::fs::read_to_string(base).unwrap(), "keep original");
    }
}
