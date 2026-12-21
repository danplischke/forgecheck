//! The two copies of the working tree on disk: the lock of the run,
//! putting an interrupted run's copies right, bringing both copies up to
//! date, and the renames between building and testing. Phase plan E0,
//! 6.10, "Two trees". This file is process glue: what is decided is
//! decided in [`super::copies`] and [`super::prepare`], which have unit
//! tests; it is on the committed list of what is not mutated and is
//! covered by `tests/mutants_tree.rs`.

use super::build::{self, Loop, Outcome, Removal};
use super::cache::{self, CACHE, Row};
use super::copies::{self, MARKER, PLAIN, REWRITTEN, TREE};
use super::drive::{TRACKED_AND_UNTRACKED, WORK};
use super::exclude::{EXCLUDE_FILE, Exclusions};
use super::metadata::{self, Package};
use super::prepare::{self, Prepared};
use super::schema::Rewrite;
use crate::error::XtaskError::{self, Environment};
use crate::repo::git_text;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The directory of the build of the rewritten copy below the work
/// directory: used for nothing else, so its flags never discard the
/// ordinary build.
pub const BUILD: &str = "build";

/// The flags of that build: a mutant may leave code unreachable or a
/// variable unused, and lints never decide viability.
const FLAGS: &str = "--cap-lints=warn";

/// The jobs of that build (CLAUDE.md, "The development machine").
const JOBS: &str = "4";

/// The source of the rewriter, part of the key of the cache.
const SOURCE: &str = "tools/xtask/src/mutants";

/// The packages of the workspace at `root`, from `cargo metadata`.
///
/// # Errors
///
/// `cargo metadata` cannot be run, fails, or prints what
/// [`metadata::packages`] refuses.
pub fn packages(root: &Path, cargo: &Path) -> Result<Vec<Package>, XtaskError> {
    let output = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
            "--locked",
        ])
        .current_dir(root)
        .output()
        .map_err(|error| Environment(format!("cargo metadata: {error}")))?;
    if !output.status.success() {
        return Err(Environment(format!(
            "cargo metadata: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    metadata::packages(&output.stdout).map_err(Environment)
}

/// The rustc that `cargo` runs: the one beside it, as rustup lays a
/// toolchain out, else the one on the path.
pub fn rustc(cargo: &Path) -> PathBuf {
    let beside = cargo.with_file_name("rustc");
    if beside.is_file() {
        beside
    } else {
        PathBuf::from("rustc")
    }
}

/// The error of the file system on `path` as an error of the run.
fn failed(path: &Path) -> impl FnOnce(std::io::Error) -> XtaskError + '_ {
    move |error| Environment(format!("{}: {error}", path.display()))
}

/// The copies after the build loop: the rewritten copy builds.
#[derive(Debug)]
pub struct Viable {
    /// The copies of the files reached, without the mutants removed.
    pub prepared: Vec<Prepared>,
    /// The mutants found unviable alone, by an error in their own text or
    /// by a search, by path and local number; those named by the cache
    /// included.
    pub unviable: Vec<(String, u32)>,
    /// How many of `unviable` the cache named.
    pub cached: usize,
    /// The number of mutants removed with their site.
    pub site: usize,
    /// The number of mutants removed by a search, those named by the
    /// cache included.
    pub searched: usize,
    /// How each mutant removed was removed, by path and local number; the
    /// cache's rows count as removed by their own text or by a search.
    pub removals: BTreeMap<(String, u32), Removal>,
    /// The copies of the files reached with every mutant, as first
    /// written.
    pub all: Vec<Prepared>,
    /// The packages of the workspace.
    pub packages: Vec<Package>,
    /// The last build, of the whole workspace, which succeeded.
    pub outcome: Outcome,
}

/// A run that holds the lock of `target/mutants/` of a working tree.
#[derive(Debug)]
pub struct Run {
    root: PathBuf,
    work: PathBuf,
    lock: PathBuf,
    file: File,
}

/// The locks the runs of this process hold. A lock is held by an open
/// file, and a process that another thread starts holds a copy of each
/// open file until its `exec`: when the lock is refused, this tells our
/// own live run from such a copy of an ended one.
static HELD: std::sync::Mutex<BTreeSet<PathBuf>> = std::sync::Mutex::new(BTreeSet::new());

impl Drop for Run {
    fn drop(&mut self) {
        if let Ok(mut held) = HELD.lock() {
            held.remove(&self.lock);
        }
    }
}

impl Run {
    /// Takes the lock of the run of the working tree `root` and gives
    /// each copy an earlier run left its own name again.
    ///
    /// # Errors
    ///
    /// The lock is held, naming the holder; a copy that cannot be put
    /// right; what the file system refuses.
    pub fn start(root: &Path) -> Result<Run, XtaskError> {
        let work = root.join(WORK);
        std::fs::create_dir_all(&work).map_err(failed(&work))?;
        let path = work.join("lock");
        let mut lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(failed(&path))?;
        let mut held = HELD
            .lock()
            .map_err(|_| Environment("the list of held locks is poisoned".to_string()))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                let mut holder = String::new();
                lock.read_to_string(&mut holder).map_err(failed(&path))?;
                let ours = format!("process {} ", std::process::id());
                if held.contains(&path) || !holder.starts_with(&ours) {
                    return Err(Environment(format!(
                        "{WORK}/lock is held by another run: {}",
                        holder.trim()
                    )));
                }
                // Our own run has ended; the copy that a process another
                // thread is starting holds until its `exec` closes it is
                // the only holder left, and that wait is short.
                lock.lock().map_err(failed(&path))?;
            }
            Err(TryLockError::Error(error)) => return Err(failed(&path)(error)),
        }
        held.insert(path.clone());
        drop(held);
        // From here on, dropping the run gives the lock back.
        let run = Run {
            root: root.to_path_buf(),
            work,
            lock: path,
            file: lock,
        };
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let mut file = &run.file;
        // The refusal above may have read the file to its end.
        file.set_len(0)
            .and_then(|()| file.seek(SeekFrom::Start(0)))
            .and_then(|_| {
                writeln!(
                    file,
                    "process {} started {started} s after the Unix epoch",
                    std::process::id()
                )
            })
            .map_err(failed(&run.lock))?;
        run.settle()?;
        Ok(run)
    }

    /// The directory `name` of the run: a copy, `tree` or `build`.
    pub fn dir(&self, name: &str) -> PathBuf {
        self.work.join(name)
    }

    /// Brings both copies up to date with the working tree, rewriting
    /// what the targets that `cargo metadata` names reach, and gives the
    /// copies of the files reached; `removed` gives, by path, the local
    /// numbers of the mutants written back.
    ///
    /// # Errors
    ///
    /// What git, cargo, the rewriting or the file system refuse.
    pub fn sync(
        &self,
        cargo: &Path,
        removed: &BTreeMap<String, BTreeSet<u32>>,
    ) -> Result<Vec<Prepared>, XtaskError> {
        self.write_copies(cargo, removed)
            .map(|(_, prepared)| prepared)
    }

    /// As [`Run::sync`], giving the packages of the workspace too.
    fn write_copies(
        &self,
        cargo: &Path,
        removed: &BTreeMap<String, BTreeSet<u32>>,
    ) -> Result<(Vec<Package>, Vec<Prepared>), XtaskError> {
        let listed: Vec<String> = git_text(&self.root, &TRACKED_AND_UNTRACKED)?
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_string)
            .collect();
        let mut originals: BTreeMap<&str, Vec<u8>> = BTreeMap::new();
        for path in copies::wanted(&listed).map_err(Environment)? {
            // A tracked file deleted in the working tree is not copied.
            if let Some(bytes) = optional(&self.root.join(path))? {
                originals.insert(path, bytes);
            }
        }
        let packages = packages(&self.root, cargo)?;
        let exclude = self.root.join(EXCLUDE_FILE);
        // No list is an empty one, as for the scope (`drive.rs`).
        let exclusions = match std::fs::read_to_string(&exclude) {
            Ok(text) => Exclusions::parse(&text).map_err(Environment)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Exclusions::default(),
            Err(error) => return Err(failed(&exclude)(error)),
        };
        let read = |path: &str| {
            originals
                .get(path)
                .and_then(|bytes| String::from_utf8(bytes.clone()).ok())
        };
        let prepared =
            prepare::prepare(&packages, &read, &exclusions, removed).map_err(Environment)?;
        let rewritten: BTreeMap<&str, &[u8]> = prepared
            .iter()
            .map(|file| (file.path.as_str(), file.copy.text.as_bytes()))
            .collect();
        let wanted: BTreeSet<&str> = originals.keys().copied().collect();
        for copy in [PLAIN, REWRITTEN] {
            let dir = self.dir(copy);
            write_if_changed(&dir.join(MARKER), copy.as_bytes(), None)?;
            link(&dir.join(copies::LINKED), &self.root.join(copies::LINKED))?;
            let present = present(&dir)?;
            for stale in copies::stale(&present, &wanted) {
                let path = dir.join(stale);
                std::fs::remove_file(&path).map_err(failed(&path))?;
            }
            for (path, bytes) in &originals {
                let text = match rewritten.get(path) {
                    Some(text) if copy == REWRITTEN => text,
                    _ => bytes.as_slice(),
                };
                write_if_changed(&dir.join(path), text, Some(&self.root.join(path)))?;
            }
        }
        Ok((packages, prepared))
    }

    /// Builds the rewritten copy until it compiles, removing the mutants
    /// that do not (phase plan E0, 6.10, "The build loop").
    ///
    /// # Errors
    ///
    /// As [`Run::sync`]; an error of the build that no mutant explains.
    pub fn viable(&self, cargo: &Path) -> Result<Viable, XtaskError> {
        let (packages, all) = self.write_copies(cargo, &BTreeMap::new())?;
        let plain = self.dir(PLAIN);
        let read = |path: &str| std::fs::read(plain.join(path)).ok();
        let hashes = cache::hashes(&packages, &all, &read, &self.common(cargo)?);
        let path = self.work.join(CACHE);
        let old = cache::parse(&String::from_utf8_lossy(
            &optional(&path)?.unwrap_or_default(),
        ));
        let hits = cache::hits(&old, &hashes, &all);
        let mut cached: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();
        for row in &hits {
            cached
                .entry(row.file.clone())
                .or_default()
                .insert(row.local);
        }
        let tree = self.dir(TREE);
        let workspace = tree
            .to_str()
            .ok_or_else(|| Environment(format!("{}: not UTF-8", tree.display())))?;
        let mut state = Loop::default();
        loop {
            let mut back = state.written_back();
            for (file, locals) in &cached {
                back.entry(file.clone()).or_default().extend(locals);
            }
            let prepared = self.sync(cargo, &back)?;
            let roots: BTreeMap<String, Vec<String>> = prepared
                .iter()
                .map(|file| (file.path.clone(), file.roots.clone()))
                .collect();
            let focus = build::focus(&state.searching(), &roots, &packages);
            self.build_tree()?;
            let output = Command::new(cargo)
                .args([
                    "build",
                    "--tests",
                    "--keep-going",
                    "--message-format=json",
                    "--locked",
                    "--offline",
                    "--target-dir",
                ])
                .arg(self.dir(BUILD))
                .args(focus.iter().flat_map(|name| ["-p", name]))
                .current_dir(&tree)
                .env("RUSTFLAGS", FLAGS)
                .env("CARGO_BUILD_JOBS", JOBS)
                .stderr(Stdio::null())
                .output();
            // The copies get their own names again before anything else.
            self.settle()?;
            let output = output.map_err(|error| Environment(format!("cargo build: {error}")))?;
            let outcome = build::outcome(&output.stdout, workspace).map_err(Environment)?;
            let copies: BTreeMap<String, Rewrite> = prepared
                .iter()
                .map(|file| (file.path.clone(), file.copy.clone()))
                .collect();
            // Only a build of the whole workspace ends the loop.
            if !state
                .round(&outcome, &copies, &roots)
                .map_err(Environment)?
                || !focus.is_empty()
            {
                continue;
            }
            let what = |file: &str, local: u32| {
                all.iter()
                    .filter(|copy| copy.path == file)
                    .flat_map(|copy| &copy.copy.mutants)
                    .find(|mutant| mutant.local == local)
                    .map(|mutant| mutant.what.clone())
                    .unwrap_or_default()
            };
            let found = state.unviable.iter().map(|found| (found, false));
            let alone = state.culprits.iter().map(|found| (found, true));
            let new: Vec<Row> = found
                .chain(alone)
                .map(|((file, local), search)| Row {
                    file: file.clone(),
                    local: *local,
                    what: what(file, *local),
                    search,
                    hash: hashes.get(file).cloned().unwrap_or_default(),
                })
                .collect();
            let text = cache::write(&old, &hashes, &new);
            write_if_changed(&path, text.as_bytes(), None)?;
            let mut unviable: Vec<(String, u32)> = new
                .iter()
                .chain(hits.iter().copied())
                .map(|row| (row.file.clone(), row.local))
                .collect();
            unviable.sort_unstable();
            let mut removals = state.removals().clone();
            for row in &hits {
                let how = if row.search {
                    Removal::Search
                } else {
                    Removal::Text
                };
                removals.insert((row.file.clone(), row.local), how);
            }
            return Ok(Viable {
                prepared,
                unviable,
                cached: hits.len(),
                site: state.site,
                searched: state.searched + hits.iter().filter(|row| row.search).count(),
                removals,
                all,
                packages,
                outcome,
            });
        }
    }

    /// What the cache key holds besides the crates: `Cargo.lock`, the
    /// flags of the build, the version of rustc and the source of the
    /// rewriter (plan 6.10, "The build loop").
    fn common(&self, cargo: &Path) -> Result<Vec<u8>, XtaskError> {
        let mut common = Vec::new();
        let mut part = |bytes: &[u8]| {
            common.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            common.extend_from_slice(bytes);
        };
        part(&optional(&self.root.join("Cargo.lock"))?.unwrap_or_default());
        part(FLAGS.as_bytes());
        let rustc = rustc(cargo);
        let version = Command::new(&rustc)
            .arg("-vV")
            .output()
            .map_err(|error| Environment(format!("{} -vV: {error}", rustc.display())))?;
        part(&version.stdout);
        let source = self.root.join(SOURCE);
        let mut names: Vec<PathBuf> = match std::fs::read_dir(&source) {
            Ok(entries) => entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<Result<_, _>>()
                .map_err(failed(&source))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(failed(&source)(error)),
        };
        names.push(source.with_extension("rs"));
        names.sort();
        for name in names {
            part(name.to_string_lossy().as_bytes());
            part(&optional(&name)?.unwrap_or_default());
        }
        Ok(common)
    }

    /// Renames the rewritten copy to `tree`, for the build; gives `tree`.
    ///
    /// # Errors
    ///
    /// What the file system refuses.
    pub fn build_tree(&self) -> Result<PathBuf, XtaskError> {
        self.rename(REWRITTEN, TREE)?;
        Ok(self.dir(TREE))
    }

    /// Renames `tree` back to the rewritten copy and the plain copy to
    /// `tree`, for the tests; gives `tree`.
    ///
    /// # Errors
    ///
    /// What the file system refuses.
    pub fn test_tree(&self) -> Result<PathBuf, XtaskError> {
        self.rename(TREE, REWRITTEN)?;
        self.rename(PLAIN, TREE)?;
        Ok(self.dir(TREE))
    }

    /// Gives each copy its own name again.
    ///
    /// # Errors
    ///
    /// As [`Run::start`].
    pub fn settle(&self) -> Result<(), XtaskError> {
        let mut found = Vec::new();
        for name in [PLAIN, REWRITTEN, TREE] {
            let dir = self.dir(name);
            if dir.is_dir() {
                let marker = optional(&dir.join(MARKER))?
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
                found.push((name, marker));
            }
        }
        let found: Vec<(&str, Option<&str>)> = found
            .iter()
            .map(|(name, marker)| (*name, marker.as_deref()))
            .collect();
        for (from, to) in copies::settle(WORK, &found).map_err(Environment)? {
            self.rename(&from, &to)?;
        }
        Ok(())
    }

    fn rename(&self, from: &str, to: &str) -> Result<(), XtaskError> {
        let (from, to) = (self.dir(from), self.dir(to));
        std::fs::rename(&from, &to).map_err(|error| {
            Environment(format!("{} -> {}: {error}", from.display(), to.display()))
        })
    }
}

/// The content of `path`, or `None` when there is no such file.
fn optional(path: &Path) -> Result<Option<Vec<u8>>, XtaskError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(failed(path)(error)),
    }
}

/// Writes `bytes` to `path` unless it holds them already, as a file of
/// its own (never a link to `original`), with the permissions of
/// `original` when one is given; a file left as it was keeps its
/// modification time, so the next build is incremental.
fn write_if_changed(path: &Path, bytes: &[u8], original: Option<&Path>) -> Result<(), XtaskError> {
    if optional(path)?.as_deref() != Some(bytes) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(failed(parent))?;
        }
        // A file is replaced, not written through: should it be a link,
        // what it links to stays as it was.
        if path.symlink_metadata().is_ok() {
            std::fs::remove_file(path).map_err(failed(path))?;
        }
        std::fs::write(path, bytes).map_err(failed(path))?;
    }
    if let Some(original) = original {
        let wanted = std::fs::metadata(original)
            .map_err(failed(original))?
            .permissions();
        let has = std::fs::metadata(path).map_err(failed(path))?.permissions();
        if wanted != has {
            std::fs::set_permissions(path, wanted).map_err(failed(path))?;
        }
    }
    Ok(())
}

/// Makes `path` a link to `target` unless it is one already.
fn link(path: &Path, target: &Path) -> Result<(), XtaskError> {
    if std::fs::read_link(path).is_ok_and(|found| found == target) {
        return Ok(());
    }
    if path.symlink_metadata().is_ok() {
        std::fs::remove_file(path).map_err(failed(path))?;
    }
    symlink(target, path).map_err(failed(path))
}

/// A symbolic link at `path` to `target`.
#[cfg(unix)]
fn symlink(target: &Path, path: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, path)
}

/// Mutation runs on the host only (plan 2.1, the tier table): elsewhere
/// there is no tree to link.
#[cfg(not(unix))]
fn symlink(_target: &Path, _path: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "mutation runs on macOS only",
    ))
}

/// Every file below `dir`, by its path relative to `dir` with `/`.
fn present(dir: &Path) -> Result<BTreeSet<String>, XtaskError> {
    let mut found = BTreeSet::new();
    let mut queue = vec![PathBuf::new()];
    while let Some(relative) = queue.pop() {
        let full = dir.join(&relative);
        for entry in std::fs::read_dir(&full).map_err(failed(&full))? {
            let entry = entry.map_err(failed(&full))?;
            let name = relative.join(entry.file_name());
            let kind = entry.file_type().map_err(failed(&full))?;
            if kind.is_dir() {
                queue.push(name);
            } else if let Some(name) = name.to_str() {
                found.insert(name.to_string());
            }
        }
    }
    Ok(found)
}
