//! The write-ahead undo journal and the run folders that hold it.
//!
//! Every `sort` writes a run folder under `<state>/runs/<run-id>/journal.jsonl`.
//! Each line records one move: where the file came from and where it went,
//! including files sent to quarantine under `<state>/files/<run-id>/`.
//! Entries are appended before each move, so an interrupted run can still be
//! undone. `undo` reads that journal and moves every file back. This module
//! owns the journal format, the file lifecycle and the state folder layout.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Error;

const JOURNAL_NAME: &str = "journal.jsonl";

/// Folder inside the state folder that holds one folder per undoable run.
pub const RUNS_DIR: &str = "runs";
/// Folder inside the state folder that holds quarantined files per run.
pub const FILES_DIR: &str = "files";

/// Path of the journal inside a run folder.
pub fn run_journal_path(run_dir: &Path) -> PathBuf {
    run_dir.join(JOURNAL_NAME)
}

/// Path of `<state>/runs`, the parent of every run folder.
pub fn runs_dir(state: &Path) -> PathBuf {
    state.join(RUNS_DIR)
}

/// Path where quarantined files of one run are kept:
/// `<state>/files/<run-id>`.
pub fn run_files_dir(state: &Path, run_id: &str) -> PathBuf {
    state.join(FILES_DIR).join(run_id)
}

/// Create the journal for a new run and return its path and open file.
pub fn create_journal(run_dir: &Path) -> Result<(PathBuf, File), Error> {
    let path = run_journal_path(run_dir);
    let file = File::create(&path).map_err(|e| {
        Error::io(
            format!("cannot create undo journal '{}'", path.display()),
            e,
        )
    })?;
    Ok((path, file))
}

/// Remove a finished run folder and its quarantine folder.
pub fn remove_run_artifacts(run_dir: &Path, state: &Path, run_id: &str) {
    let _ = fs::remove_dir_all(run_dir);
    let _ = fs::remove_dir_all(run_files_dir(state, run_id));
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

/// Read a journal. Returns the readable entries and the number of lines that
/// could not be parsed (a torn line from a crash, or damage).
pub fn read_journal(path: &Path) -> Result<(Vec<LogEntry>, usize), Error> {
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

pub fn write_journal_line(journal: &mut File, entry: &LogEntry) -> io::Result<()> {
    let mut line = serde_json::to_vec(entry).map_err(io::Error::other)?;
    line.push(b'\n');
    journal.write_all(&line)?;
    journal.flush()
}

pub fn write_journal_atomic(path: &Path, entries: &[LogEntry]) -> io::Result<()> {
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
pub fn create_run_dir(runs_dir: &Path, stamp: &str) -> Result<PathBuf, Error> {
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
