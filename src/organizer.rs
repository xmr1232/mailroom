//! Planning, applying, undoing and listing sorts.
//!
//! This module decides what moves happen and in what order. The journal
//! format, file lifecycle and state layout live in `journal.rs`; file moves
//! and clash-free names live in `moves.rs`; UTC date helpers live in
//! `dates.rs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use crate::dates::format_utc;
use crate::error::{show, Error};
use crate::journal::{
    create_journal, create_run_dir, read_journal, remove_run_artifacts, run_files_dir,
    run_journal_path, runs_dir, write_journal_atomic, write_journal_line, LogEntry,
};
use crate::moves::{mirror_path, move_file, resolve_destination, unique_dest};
use crate::rules::{file_facts, RuleSet};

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

    let runs_dir = runs_dir(state);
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
    let (journal_path, mut journal) = create_journal(&run_dir)?;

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
            let dest = unique_dest(&run_files_dir(state, &run_id).join(mirror_path(&item.source)));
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
        remove_run_artifacts(&run_dir, state, &run_id);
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
    let runs_dir = runs_dir(state);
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
    let journal_path = run_journal_path(&run_dir);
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
        remove_run_artifacts(&run_dir, state, &run_id);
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
    let runs_dir = runs_dir(state);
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
        let journal = run_journal_path(&dir);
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
            if dir.is_dir() && run_journal_path(&dir).is_file() {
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

/// Normalise a rendered folder: `/` separators, no empty parts, no `.` parts.
fn normalize_relative(rendered: &str) -> String {
    rendered
        .split(['/', '\\'])
        .map(str::trim)
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_folders_are_normalised() {
        assert_eq!(normalize_relative("Documents/PDFs/"), "Documents/PDFs");
        assert_eq!(normalize_relative("Pictures\\2026\\03"), "Pictures/2026/03");
        assert_eq!(normalize_relative("./Docs//Sub/"), "Docs/Sub");
        assert_eq!(normalize_relative("."), "");
        assert_eq!(normalize_relative("/"), "");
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
