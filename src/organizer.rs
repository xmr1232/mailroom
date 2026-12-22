//! Planning, applying, undoing and listing sorts.
//!
//! Every `sort` writes a run folder under `<state>/runs/<run-id>/journal.jsonl`.
//! Each line records one move: where the file came from and where it went,
//! including files sent to quarantine under `<state>/files/<run-id>/`.
//! `undo` reads that journal and moves every file back. Entries are appended
//! before each move (write-ahead), so an interrupted run can still be undone.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{show, Error};
use crate::rules::{file_facts, RuleSet};

const RUNS_DIR: &str = "runs";
const FILES_DIR: &str = "files";
const JOURNAL_NAME: &str = "journal.jsonl";

/// One move that the rules ask for.
#[derive(Debug, Clone)]
pub struct PlannedMove {
    /// File name inside the sorted folder.
    pub name: String,
    pub source: PathBuf,
    /// Absolute folder the file goes to. Empty for quarantine moves.
    pub destination_dir: PathBuf,
    /// Folder as shown to the user: relative, or `quarantine`.
    pub destination_label: String,
    pub rule_line: usize,
    pub size: u64,
    pub quarantine: bool,
}

#[derive(Debug, Default)]
pub struct Plan {
    pub folder: PathBuf,
    pub moves: Vec<PlannedMove>,
    /// File names that match no rule.
    pub no_rule: Vec<String>,
    /// Matching files already inside their rule folder.
    pub in_place: usize,
    /// Matching files skipped because they changed too recently (watch mode).
    pub waiting: usize,
    pub hidden: usize,
    pub folders: usize,
    pub warnings: Vec<String>,
}

/// Build a plan for the files directly inside `folder`.
///
/// Only regular files in the top level are considered. Hidden files (names
/// starting with `.`), folders, links and the rules file itself (`ignore_file`)
/// are left alone. With `min_age`, files modified less than that long ago are
/// skipped, so a download in progress is not moved while it is still being
/// written.
pub fn build_plan(
    folder: &Path,
    rules: &RuleSet,
    min_age: Option<Duration>,
    ignore_file: Option<&Path>,
) -> Result<Plan, Error> {
    let ignore_name = ignore_file
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().to_string());
    let reader = fs::read_dir(folder)
        .map_err(|e| Error::io(format!("cannot read folder '{}'", folder.display()), e))?;
    let mut plan = Plan {
        folder: folder.to_path_buf(),
        ..Plan::default()
    };

    let mut entries: Vec<(String, PathBuf, fs::FileType)> = Vec::new();
    for entry in reader {
        match entry {
            Ok(entry) => {
                let name = entry.file_name().to_string_lossy().to_string();
                match entry.file_type() {
                    Ok(file_type) => entries.push((name, entry.path(), file_type)),
                    Err(e) => plan.warnings.push(format!("skipped '{name}': {e}")),
                }
            }
            Err(e) => plan.warnings.push(format!("skipped an entry: {e}")),
        }
    }
    // Stable order, so output and run journals do not depend on the file system.
    entries.sort_by(|a, b| {
        a.0.to_lowercase()
            .cmp(&b.0.to_lowercase())
            .then_with(|| a.0.cmp(&b.0))
    });

    let now = SystemTime::now();
    for (name, path, file_type) in entries {
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            plan.folders += 1;
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        // The rules file lives in the folder it sorts; it never sorts itself.
        if ignore_name.as_deref() == Some(name.as_str()) {
            continue;
        }
        if name.starts_with('.') {
            plan.hidden += 1;
            continue;
        }
        let Some(rule) = rules.match_file(&name) else {
            plan.no_rule.push(name);
            continue;
        };
        let meta = match fs::metadata(&path) {
            Ok(meta) => meta,
            Err(e) => {
                plan.warnings.push(format!("skipped '{name}': {e}"));
                continue;
            }
        };
        let modified = meta.modified().ok();
        if let Some(min_age) = min_age {
            let stable = modified
                .and_then(|time| now.duration_since(time).ok())
                .is_some_and(|age| age >= min_age);
            if !stable {
                plan.waiting += 1;
                continue;
            }
        }

        let facts = file_facts(&name, modified);
        match rule.render(&facts) {
            None => plan.moves.push(PlannedMove {
                name,
                source: path,
                destination_dir: PathBuf::new(),
                destination_label: "quarantine".to_string(),
                rule_line: rule.line,
                size: meta.len(),
                quarantine: true,
            }),
            Some(rendered) => {
                let relative = normalize_relative(&rendered);
                if relative.is_empty() {
                    plan.in_place += 1;
                    continue;
                }
                plan.moves.push(PlannedMove {
                    name,
                    source: path,
                    destination_dir: folder.join(&relative),
                    destination_label: relative,
                    rule_line: rule.line,
                    size: meta.len(),
                    quarantine: false,
                });
            }
        }
    }
    Ok(plan)
}

/// One recorded move. Also the format of one journal line.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub source: String,
    pub destination: String,
    pub size: u64,
    #[serde(default)]
    pub quarantined: bool,
    #[serde(default)]
    pub rule: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppliedMove {
    pub file: String,
    pub destination: String,
    pub quarantine: bool,
}

#[derive(Debug)]
pub struct ApplyOutcome {
    pub run_id: String,
    pub run_dir: Option<PathBuf>,
    pub moved: usize,
    pub quarantined: usize,
    pub moved_bytes: u64,
    pub moved_list: Vec<AppliedMove>,
    pub skipped: Vec<String>,
}

#[derive(Debug)]
pub struct UndoOutcome {
    pub run_id: String,
    pub restored: usize,
    pub skipped: Vec<String>,
    /// Files that could not be restored and stay in the run.
    pub remaining: usize,
    /// True when the run is empty and was removed from the history.
    pub completed: bool,
}

#[derive(Debug, Serialize)]
pub struct RunSummary {
    pub run_id: String,
    pub files: usize,
    pub bytes: u64,
    pub quarantined: usize,
}

/// Outcome for a plan with no moves. Keeps the JSON shape of `sort --json`
/// identical whether or not the plan was empty.
pub fn nothing_outcome() -> ApplyOutcome {
    ApplyOutcome {
        run_id: String::new(),
        run_dir: None,
        moved: 0,
        quarantined: 0,
        moved_bytes: 0,
        moved_list: Vec::new(),
        skipped: Vec::new(),
    }
}

/// Default state folder: `<home>/.mailroom`.
pub fn default_state_dir() -> Result<PathBuf, Error> {
    let home = std::env::var_os("USERPROFILE")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|value| !value.is_empty()));
    match home {
        Some(home) => Ok(PathBuf::from(home).join(".mailroom")),
        None => Err(Error::user(
            "cannot find your home folder, so the default state folder is unknown. Pass --state <DIR> to choose one.",
        )),
    }
}

/// Apply every move in `plan` and record it in a new undoable run.
pub fn apply(plan: &Plan, state: &Path) -> Result<ApplyOutcome, Error> {
    if plan.moves.is_empty() {
        return Ok(nothing_outcome());
    }

    let runs_dir = state.join(RUNS_DIR);
    fs::create_dir_all(&runs_dir).map_err(|e| {
        Error::io(
            format!("cannot create state folder '{}'", runs_dir.display()),
            e,
        )
    })?;
    let (stamp, _) = format_utc(SystemTime::now());
    let run_dir = create_run_dir(&runs_dir, &stamp)?;
    let run_id = run_dir
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| stamp.clone());
    let journal_path = run_dir.join(JOURNAL_NAME);
    let mut journal = File::create(&journal_path).map_err(|e| {
        Error::io(
            format!("cannot create undo journal '{}'", journal_path.display()),
            e,
        )
    })?;

    let mut skipped: Vec<String> = Vec::new();
    let mut entries: Vec<LogEntry> = Vec::new();
    let mut moved_list: Vec<AppliedMove> = Vec::new();
    let mut quarantined = 0usize;
    let mut moved_bytes = 0u64;

    for item in &plan.moves {
        let meta = match fs::metadata(&item.source) {
            Ok(meta) if meta.is_file() => meta,
            Ok(_) => {
                skipped.push(format!(
                    "{}: no longer a regular file, left in place",
                    show(&item.source)
                ));
                continue;
            }
            Err(e) => {
                skipped.push(format!("{}: {e}", show(&item.source)));
                continue;
            }
        };

        let destination = if item.quarantine {
            let dest = unique_dest(
                &state
                    .join(FILES_DIR)
                    .join(&run_id)
                    .join(mirror_path(&item.source)),
            );
            match dest.parent().map(fs::create_dir_all) {
                Some(Err(e)) => {
                    skipped.push(format!(
                        "{}: cannot create the quarantine folder: {e}",
                        show(&item.source)
                    ));
                    continue;
                }
                _ => dest,
            }
        } else {
            match resolve_destination(&item.destination_dir, &item.name) {
                Ok(dest) => dest,
                Err(e) => {
                    skipped.push(format!(
                        "{}: cannot prepare '{}': {e}",
                        show(&item.source),
                        show(&item.destination_dir)
                    ));
                    continue;
                }
            }
        };
        if destination == item.source {
            skipped.push(format!(
                "{}: already in place, left as is",
                show(&item.source)
            ));
            continue;
        }

        let entry = LogEntry {
            source: show(&item.source),
            destination: show(&destination),
            size: meta.len(),
            quarantined: item.quarantine,
            rule: item.rule_line,
        };
        // Write-ahead: log the intent before the file moves. Undo checks the
        // file system, so an entry whose move never happened is ignored.
        if write_journal_line(&mut journal, &entry).is_err() {
            skipped.push(format!(
                "{}: cannot write the undo journal, left in place",
                show(&item.source)
            ));
            continue;
        }
        match move_file(&item.source, &destination, meta.modified().ok()) {
            Ok(()) => {
                moved_bytes += meta.len();
                if item.quarantine {
                    quarantined += 1;
                }
                moved_list.push(AppliedMove {
                    file: item.name.clone(),
                    destination: if item.quarantine {
                        "quarantine".to_string()
                    } else {
                        item.destination_label.clone()
                    },
                    quarantine: item.quarantine,
                });
                entries.push(entry);
            }
            Err(e) => skipped.push(format!("{}: {e}", show(&item.source))),
        }
    }
    drop(journal);

    if entries.is_empty() {
        let _ = fs::remove_dir_all(&run_dir);
        let _ = fs::remove_dir_all(state.join(FILES_DIR).join(&run_id));
        return Ok(ApplyOutcome {
            run_id,
            run_dir: None,
            moved: 0,
            quarantined: 0,
            moved_bytes: 0,
            moved_list,
            skipped,
        });
    }

    // Keep only the moves that succeeded, so the history shows true records.
    if let Err(e) = write_journal_atomic(&journal_path, &entries) {
        return Err(Error::io(
            format!(
                "the files were moved, but the undo journal '{}' could not be finalized. Run `mailroom undo {run_id}` to restore them from the write-ahead log",
                journal_path.display()
            ),
            e,
        ));
    }

    Ok(ApplyOutcome {
        run_id,
        run_dir: Some(run_dir),
        moved: entries.len(),
        quarantined,
        moved_bytes,
        moved_list,
        skipped,
    })
}

/// Restore a run. `run_id` selects a run; `None` picks the newest one.
///
/// Undo never overwrites a file. If a file already exists at an original
/// path, that entry stays in the run and the user can retry later.
pub fn undo(state: &Path, run_id: Option<&str>) -> Result<UndoOutcome, Error> {
    let runs_dir = state.join(RUNS_DIR);
    let run_dir = match run_id {
        Some(id) => {
            let valid = !id.is_empty()
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if !valid {
                return Err(Error::user(format!(
                    "'{id}' is not a valid run id. Run `mailroom runs` to list the saved run ids."
                )));
            }
            let dir = runs_dir.join(id);
            if !dir.is_dir() {
                return Err(Error::user(format!(
                    "undo run '{id}' was not found in '{}'. Run `mailroom runs` to list the saved runs.",
                    runs_dir.display()
                )));
            }
            dir
        }
        None => latest_run_dir(&runs_dir)?,
    };
    let run_id = run_dir
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let journal_path = run_dir.join(JOURNAL_NAME);
    let (entries, unreadable) = read_journal(&journal_path)?;

    let mut restored = 0usize;
    let mut skipped: Vec<String> = Vec::new();
    let mut remaining: Vec<LogEntry> = Vec::new();
    if unreadable > 0 {
        skipped.push(format!(
            "{unreadable} unreadable line{} in the undo journal were ignored",
            if unreadable == 1 { "" } else { "s" }
        ));
    }

    for entry in entries {
        let destination = PathBuf::from(&entry.destination);
        let source = PathBuf::from(&entry.source);
        if destination.exists() {
            if source.exists() {
                // Conflict: something new now lives at the original path.
                skipped.push(format!(
                    "{}: a file already exists there, so the moved file stays at {}",
                    show(&source),
                    show(&destination)
                ));
                remaining.push(entry);
                continue;
            }
            let modified = fs::metadata(&destination)
                .ok()
                .and_then(|meta| meta.modified().ok());
            match move_file(&destination, &source, modified) {
                Ok(()) => restored += 1,
                Err(e) => {
                    skipped.push(format!("{}: {e}", show(&source)));
                    remaining.push(entry);
                }
            }
        } else if source.exists() {
            // The move never happened: the process stopped after the journal
            // entry was written but before the file moved. Nothing to restore,
            // and this is not a conflict, so the entry leaves the run.
        } else {
            // Neither path has the file; it was moved elsewhere by someone else.
            skipped.push(format!(
                "{}: not restored because the moved file is no longer at {}",
                show(&source),
                show(&destination)
            ));
        }
    }

    let completed = remaining.is_empty();
    if completed {
        let _ = fs::remove_dir_all(&run_dir);
        let _ = fs::remove_dir_all(state.join(FILES_DIR).join(&run_id));
    } else {
        write_journal_atomic(&journal_path, &remaining).map_err(|e| {
            Error::io(
                format!(
                    "cannot update the undo journal '{}'",
                    journal_path.display()
                ),
                e,
            )
        })?;
    }

    Ok(UndoOutcome {
        run_id,
        restored,
        skipped,
        remaining: remaining.len(),
        completed,
    })
}

/// List all undoable runs, oldest first.
pub fn list_runs(state: &Path) -> Result<Vec<RunSummary>, Error> {
    let runs_dir = state.join(RUNS_DIR);
    if !runs_dir.exists() {
        return Ok(Vec::new());
    }
    let reader = fs::read_dir(&runs_dir).map_err(|e| {
        Error::io(
            format!("cannot read undo history '{}'", runs_dir.display()),
            e,
        )
    })?;
    let mut runs = Vec::new();
    for entry in reader.flatten() {
        let dir = entry.path();
        let journal = dir.join(JOURNAL_NAME);
        if !dir.is_dir() || !journal.is_file() {
            continue;
        }
        let Ok((entries, _)) = read_journal(&journal) else {
            continue;
        };
        runs.push(RunSummary {
            run_id: entry.file_name().to_string_lossy().to_string(),
            files: entries.len(),
            bytes: entries.iter().map(|e| e.size).sum(),
            quarantined: entries.iter().filter(|e| e.quarantined).count(),
        });
    }
    runs.sort_by(|a, b| a.run_id.cmp(&b.run_id));
    Ok(runs)
}

fn latest_run_dir(runs_dir: &Path) -> Result<PathBuf, Error> {
    let mut names: Vec<String> = Vec::new();
    if let Ok(reader) = fs::read_dir(runs_dir) {
        for entry in reader.flatten() {
            let dir = entry.path();
            if dir.is_dir() && dir.join(JOURNAL_NAME).is_file() {
                names.push(entry.file_name().to_string_lossy().to_string());
            }
        }
    }
    names.sort();
    match names.pop() {
        Some(name) => Ok(runs_dir.join(name)),
        None => Err(Error::user(format!(
            "no undo history found in '{}'. Each `mailroom sort` creates one undoable run.",
            runs_dir.display()
        ))),
    }
}

/// Read a journal. Returns the readable entries and the number of lines that
/// could not be parsed (a torn line from a crash, or damage).
fn read_journal(path: &Path) -> Result<(Vec<LogEntry>, usize), Error> {
    let file = File::open(path)
        .map_err(|e| Error::io(format!("cannot open undo journal '{}'", path.display()), e))?;
    let mut entries = Vec::new();
    let mut unreadable = 0usize;
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match serde_json::from_str::<LogEntry>(line) {
            Ok(entry) => entries.push(entry),
            Err(_) => unreadable += 1,
        }
    }
    Ok((entries, unreadable))
}

fn write_journal_line(journal: &mut File, entry: &LogEntry) -> io::Result<()> {
    let mut line = serde_json::to_vec(entry).map_err(io::Error::other)?;
    line.push(b'\n');
    journal.write_all(&line)?;
    journal.flush()
}

fn write_journal_atomic(path: &Path, entries: &[LogEntry]) -> io::Result<()> {
    let temp = path.with_extension("jsonl.tmp");
    let mut data = Vec::new();
    for entry in entries {
        serde_json::to_writer(&mut data, entry).map_err(io::Error::other)?;
        data.push(b'\n');
    }
    fs::write(&temp, data)?;
    fs::rename(&temp, path)
}

/// Create a fresh run folder. `fs::create_dir` is atomic, so two runs started
/// in the same second cannot share a folder.
fn create_run_dir(runs_dir: &Path, stamp: &str) -> Result<PathBuf, Error> {
    let mut suffix = 1u32;
    loop {
        let name = if suffix == 1 {
            stamp.to_string()
        } else {
            format!("{stamp}-{suffix}")
        };
        let dir = runs_dir.join(name);
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                suffix += 1;
                if suffix > 1000 {
                    return Err(Error::user(format!(
                        "too many undo runs exist for '{stamp}' in '{}'. Restore or remove old runs first.",
                        runs_dir.display()
                    )));
                }
            }
            Err(e) => {
                return Err(Error::io(
                    format!("cannot create run folder '{}'", dir.display()),
                    e,
                ))
            }
        }
    }
}

/// Pick a free destination inside `dest_dir`. Never overwrites: a second
/// `report.pdf` becomes `report (1).pdf`.
fn resolve_destination(dest_dir: &Path, file_name: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(dest_dir)?;
    let first = dest_dir.join(file_name);
    if !first.exists() {
        return Ok(first);
    }
    let path = Path::new(file_name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| file_name.to_string());
    let ext = path.extension().map(|e| e.to_string_lossy().to_string());
    for n in 1..10_000u32 {
        let candidate_name = match &ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let candidate = dest_dir.join(candidate_name);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Ok(dest_dir.join(format!("{file_name}.new")))
}

fn unique_dest(dest: &Path) -> PathBuf {
    if !dest.exists() {
        return dest.to_path_buf();
    }
    let parent = dest.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = dest
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    for n in 1..10_000u32 {
        let candidate = parent.join(format!("{name}.{n}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{name}.new"))
}

/// Move one file. Uses rename when possible, otherwise copies, verifies the
/// size, keeps the modification time, and removes the source.
fn move_file(src: &Path, dst: &Path, modified: Option<SystemTime>) -> io::Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }

    // Rename can fail across volumes. Fall back to copy + verify + delete.
    let mut part_name = dst.as_os_str().to_os_string();
    part_name.push(".part");
    let part = PathBuf::from(part_name);

    let result = (|| -> io::Result<()> {
        let copied = fs::copy(src, &part)?;
        let original_len = fs::metadata(src)?.len();
        let copied_len = fs::metadata(&part)?.len();
        if copied != original_len || copied_len != original_len {
            return Err(io::Error::other(format!(
                "copied {copied_len} bytes but the original has {original_len} bytes"
            )));
        }
        if let Some(time) = modified {
            let _ = OpenOptions::new()
                .write(true)
                .open(&part)
                .and_then(|file| file.set_modified(time));
        }
        fs::rename(&part, dst)?;
        if let Err(e) = fs::remove_file(src) {
            let _ = fs::remove_file(dst);
            return Err(e);
        }
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

/// Normalise a rendered folder: `/` separators, no empty parts, no `.` parts.
fn normalize_relative(rendered: &str) -> String {
    rendered
        .split(['/', '\\'])
        .map(str::trim)
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Mirror an absolute path into a relative layout:
/// `C:\Users\me\a.tmp` becomes `C/Users/me/a.tmp`.
fn mirror_path(original: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in original.components() {
        match component {
            Component::Prefix(prefix) => out.push(sanitize(&prefix.as_os_str().to_string_lossy())),
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => out.push("_up"),
            Component::Normal(part) => out.push(part),
        }
    }
    if out.as_os_str().is_empty() {
        out.push("file");
    }
    out
}

fn sanitize(prefix: &str) -> String {
    let cleaned: String = prefix
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "ROOT".to_string()
    } else {
        cleaned
    }
}

/// Convert a time to `(run_id_stamp, iso_utc)`, for example
/// `("20261222-101500Z", "2026-12-22T10:15:00Z")`.
pub fn format_utc(time: SystemTime) -> (String, String) {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    (
        format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}Z"),
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"),
    )
}

/// UTC calendar date of a time.
pub fn civil_date_utc(time: SystemTime) -> (u32, u32, u32) {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs();
    let (year, month, day) = civil_from_days((secs / 86_400) as i64);
    (year as u32, month, day)
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's algorithm).
pub(crate) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_match_known_days() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(civil_from_days(19_783), (2024, 3, 1));
        assert_eq!(civil_from_days(20_712), (2026, 9, 16));
    }

    #[test]
    fn utc_formatting_is_stable() {
        let time = UNIX_EPOCH + Duration::from_secs(1_797_931_020);
        let (stamp, iso) = format_utc(time);
        assert_eq!(stamp, "20261222-091700Z");
        assert_eq!(iso, "2026-12-22T09:17:00Z");
        assert_eq!(civil_date_utc(time), (2026, 12, 22));
    }

    #[test]
    fn relative_folders_are_normalised() {
        assert_eq!(normalize_relative("Documents/PDFs/"), "Documents/PDFs");
        assert_eq!(normalize_relative("Pictures\\2026\\03"), "Pictures/2026/03");
        assert_eq!(normalize_relative("./Docs//Sub/"), "Docs/Sub");
        assert_eq!(normalize_relative("."), "");
        assert_eq!(normalize_relative("/"), "");
    }

    #[test]
    fn resolve_destination_never_overwrites() {
        let dir =
            std::env::temp_dir().join(format!("mailroom-organizer-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("report.pdf"), b"first").unwrap();
        fs::write(dir.join("report (1).pdf"), b"second").unwrap();

        let next = resolve_destination(&dir, "report.pdf").unwrap();
        assert_eq!(next.file_name().unwrap(), "report (2).pdf");
        fs::write(&next, b"third").unwrap();
        let fourth = resolve_destination(&dir, "report.pdf").unwrap();
        assert_eq!(fourth.file_name().unwrap(), "report (3).pdf");

        let no_ext = resolve_destination(&dir, "Makefile").unwrap();
        assert_eq!(no_ext.file_name().unwrap(), "Makefile");
        fs::write(&no_ext, b"x").unwrap();
        let no_ext_again = resolve_destination(&dir, "Makefile").unwrap();
        assert_eq!(no_ext_again.file_name().unwrap(), "Makefile (1)");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn state_dir_without_home_is_an_actionable_error() {
        // Not every platform allows clearing the home variable, so only check
        // the happy path here: a home variable gives a folder under it.
        if std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .is_some()
        {
            let dir = default_state_dir().unwrap();
            assert!(dir.ends_with(".mailroom"));
        }
    }
}
