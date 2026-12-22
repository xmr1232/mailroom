//! End-to-end tests: run the real `mailroom` binary against temporary folders.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "mailroom-test-{tag}-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("inbox")).unwrap();
        fs::create_dir_all(root.join("state")).unwrap();
        Self { root }
    }

    fn inbox(&self) -> PathBuf {
        self.root.join("inbox")
    }

    fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    fn write(&self, rel: &str, content: &[u8]) -> PathBuf {
        let path = self.inbox().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    fn rules(&self, text: &str) {
        fs::write(self.inbox().join("mailroom.rules"), text).unwrap();
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn cli(cwd: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_mailroom"));
    command
        .current_dir(cwd)
        .env("NO_COLOR", "1")
        .env_remove("MAILROOM_HOME")
        .stdin(Stdio::null());
    command
}

/// Run a command inside the sandbox inbox and append `--state`.
fn run(sandbox: &Sandbox, args: &[&str]) -> Output {
    cli(&sandbox.inbox())
        .args(args)
        .arg("--state")
        .arg(sandbox.state())
        .output()
        .expect("mailroom should start")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

fn json(output: &Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "output is not valid JSON: {e}\nstatus: {:?}\nstdout: {}\nstderr: {}",
            output.status.code(),
            stdout(output),
            stderr(output)
        )
    })
}

fn move_for<'a>(value: &'a serde_json::Value, file: &str) -> &'a serde_json::Value {
    value["moves"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["file"] == file)
        .unwrap_or_else(|| panic!("no plan entry for {file}: {value}"))
}

fn set_mtime(path: &Path, secs_since_epoch: u64) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(secs_since_epoch))
        .unwrap();
}

fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current).ok()? {
            let entry = entry.ok()?;
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if entry.file_name().to_string_lossy() == name {
                return Some(path);
            }
        }
    }
    None
}

#[test]
fn init_writes_starter_rules_and_never_overwrites() {
    let sandbox = Sandbox::new("init");
    let output = cli(&sandbox.inbox()).arg("init").output().unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let rules = fs::read_to_string(sandbox.inbox().join("mailroom.rules")).unwrap();
    assert!(rules.contains("*.pdf"));
    assert!(rules.contains("-> quarantine"));
    assert!(rules.contains("{year}/{month}"));

    let again = cli(&sandbox.inbox()).arg("init").output().unwrap();
    assert_eq!(again.status.code(), Some(1));
    assert!(
        stderr(&again).contains("already exists"),
        "{}",
        stderr(&again)
    );
}

#[test]
fn check_previews_moves_without_touching_files() {
    let sandbox = Sandbox::new("check");
    sandbox.rules(
        "*.pdf -> Documents/PDFs\n*.jpg,*.png -> Pictures/{year}/{month}\n*.tmp -> quarantine\n",
    );
    let pdf = sandbox.write("a.pdf", b"pdf");
    set_mtime(&pdf, 1_773_576_000); // 2026-03-15T12:00:00Z
    let jpg = sandbox.write("b.jpg", b"jpg");
    set_mtime(&jpg, 1_773_576_000);
    let png = sandbox.write("c.png", b"png");
    set_mtime(&png, 1_773_576_000);
    sandbox.write("d.tmp", b"tmp");
    sandbox.write("notes.txt", b"txt");

    let output = cli(&sandbox.inbox())
        .args(["check", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let value = json(&output);
    assert_eq!(value["files_to_move"], 4);
    assert_eq!(value["no_rule"], serde_json::json!(["notes.txt"]));
    let moves = value["moves"].as_array().unwrap();
    assert_eq!(moves.len(), 4);
    assert_eq!(moves[0]["file"], "a.pdf");
    assert_eq!(moves[0]["destination"], "Documents/PDFs");
    assert_eq!(moves[0]["quarantine"], false);
    assert_eq!(moves[0]["rule_line"], 1);
    assert_eq!(moves[1]["destination"], "Pictures/2026/03");
    assert_eq!(moves[2]["file"], "c.png");
    assert_eq!(moves[2]["destination"], "Pictures/2026/03");
    assert_eq!(moves[3]["file"], "d.tmp");
    assert_eq!(moves[3]["destination"], "quarantine");
    assert_eq!(moves[3]["quarantine"], true);
    assert!(moves[3]["destination_path"].is_null());

    // Nothing moved, nothing created.
    assert!(sandbox.inbox().join("a.pdf").is_file());
    assert!(sandbox.inbox().join("d.tmp").is_file());
    assert!(!sandbox.inbox().join("Documents").exists());
    assert!(!sandbox.inbox().join("Pictures").exists());

    let text = cli(&sandbox.inbox()).arg("check").output().unwrap();
    assert!(text.status.success());
    let text = stdout(&text);
    assert!(text.contains("MOVE"), "{text}");
    assert!(text.contains("a.pdf"), "{text}");
    assert!(text.contains("Documents/PDFs"), "{text}");
    assert!(text.contains("Nothing was changed"), "{text}");
    assert!(text.contains("no rule:"), "{text}");
}

#[test]
fn first_matching_rule_wins_and_matching_ignores_case() {
    let sandbox = Sandbox::new("first");
    sandbox.rules("REPORT* -> Reports\n*.pdf -> PDFs\n*.txt -> Text\n");
    sandbox.write("Report Final.PDF", b"one");
    sandbox.write("manual.pdf", b"two");
    sandbox.write("readme.txt", b"three");

    let output = cli(&sandbox.inbox())
        .args(["check", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let value = json(&output);
    assert_eq!(value["files_to_move"], 3);
    let report = move_for(&value, "Report Final.PDF");
    assert_eq!(report["destination"], "Reports");
    assert_eq!(report["rule_line"], 1);
    assert_eq!(move_for(&value, "manual.pdf")["destination"], "PDFs");
    assert_eq!(move_for(&value, "readme.txt")["destination"], "Text");
}

#[test]
fn sort_moves_files_and_undo_restores_everything() {
    let sandbox = Sandbox::new("sort-undo");
    sandbox
        .rules("*.pdf -> Documents/PDFs\n*.jpg -> Pictures/{year}/{month}\n*.tmp -> quarantine\n");
    sandbox.write("a.pdf", b"pdf-a");
    let jpg = sandbox.write("b.jpg", b"jpg-b");
    set_mtime(&jpg, 1_774_000_000); // 2026-03-20T09:46:40Z, still March 2026
    sandbox.write("c.tmp", b"tmp-c");
    sandbox.write("notes.txt", b"notes");

    let output = run(&sandbox, &["sort", "--yes", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let value = json(&output);
    assert_eq!(value["status"], "moved");
    assert_eq!(value["files_moved"], 3);
    assert_eq!(value["quarantined"], 1);
    let run_id = value["run_id"].as_str().unwrap().to_string();
    assert!(!run_id.is_empty());

    assert_eq!(
        fs::read(sandbox.inbox().join("Documents/PDFs/a.pdf")).unwrap(),
        b"pdf-a"
    );
    assert_eq!(
        fs::read(sandbox.inbox().join("Pictures/2026/03/b.jpg")).unwrap(),
        b"jpg-b"
    );
    assert!(!sandbox.inbox().join("a.pdf").exists());
    assert!(!sandbox.inbox().join("b.jpg").exists());
    assert!(!sandbox.inbox().join("c.tmp").exists());
    assert!(sandbox.inbox().join("notes.txt").is_file());
    let quarantined = find_file(&sandbox.state().join("files").join(&run_id), "c.tmp")
        .expect("quarantined file should exist under state/files/<run>");
    assert_eq!(fs::read(&quarantined).unwrap(), b"tmp-c");

    let runs = run(&sandbox, &["runs", "--json"]);
    assert!(runs.status.success(), "{}", stderr(&runs));
    let list = json(&runs);
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["run_id"], run_id.as_str());
    assert_eq!(list[0]["files"], 3);
    assert_eq!(list[0]["quarantined"], 1);

    let undo = run(&sandbox, &["undo", "--json"]);
    assert!(undo.status.success(), "{}", stderr(&undo));
    let value = json(&undo);
    assert_eq!(value["restored"], 3);
    assert_eq!(value["completed"], true);
    assert_eq!(value["remaining"], 0);

    assert_eq!(fs::read(sandbox.inbox().join("a.pdf")).unwrap(), b"pdf-a");
    assert_eq!(fs::read(sandbox.inbox().join("b.jpg")).unwrap(), b"jpg-b");
    assert_eq!(fs::read(sandbox.inbox().join("c.tmp")).unwrap(), b"tmp-c");
    assert!(!sandbox.inbox().join("Documents/PDFs/a.pdf").exists());
    assert!(!sandbox.state().join("files").join(&run_id).exists());

    let runs = run(&sandbox, &["runs", "--json"]);
    assert_eq!(json(&runs).as_array().unwrap().len(), 0);
}

#[test]
fn sort_keeps_the_original_modification_time() {
    let sandbox = Sandbox::new("mtime");
    sandbox.rules("*.bin -> Data\n");
    let path = sandbox.write("blob.bin", b"0123456789");
    // 2024-02-29T12:00:00Z, an exact second so file systems can store it.
    set_mtime(&path, 1_709_208_000);

    let output = run(&sandbox, &["sort", "--yes"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let moved = sandbox.inbox().join("Data/blob.bin");
    let modified = fs::metadata(&moved).unwrap().modified().unwrap();
    let secs = modified.duration_since(UNIX_EPOCH).unwrap().as_secs();
    assert_eq!(secs, 1_709_208_000);

    let undo = run(&sandbox, &["undo"]);
    assert!(undo.status.success(), "{}", stderr(&undo));
    let restored = fs::metadata(sandbox.inbox().join("blob.bin"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(
        restored.duration_since(UNIX_EPOCH).unwrap().as_secs(),
        1_709_208_000
    );
}

#[test]
fn sort_refuses_without_confirmation_when_stdin_is_not_a_terminal() {
    let sandbox = Sandbox::new("no-confirm");
    sandbox.rules("*.pdf -> Docs\n");
    sandbox.write("a.pdf", b"pdf");

    let output = run(&sandbox, &["sort"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("--yes"), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("not a terminal"),
        "{}",
        stderr(&output)
    );
    assert!(sandbox.inbox().join("a.pdf").is_file());
    assert!(!sandbox.inbox().join("Docs").exists());
    assert!(!sandbox.state().join("runs").exists());
}

#[test]
fn dry_run_reports_the_plan_and_moves_nothing() {
    let sandbox = Sandbox::new("dry-run");
    sandbox.rules("*.pdf -> Docs\n");
    sandbox.write("a.pdf", b"pdf");

    let output = run(&sandbox, &["sort", "--dry-run", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let value = json(&output);
    assert_eq!(value["status"], "dry_run");
    assert_eq!(value["files_to_move"], 1);
    assert_eq!(value["moves"][0]["file"], "a.pdf");
    assert!(sandbox.inbox().join("a.pdf").is_file());
    assert!(!sandbox.inbox().join("Docs").exists());
    assert!(!sandbox.state().join("runs").exists());

    let text = run(&sandbox, &["sort", "--dry-run"]);
    assert!(text.status.success());
    assert!(stdout(&text).contains("Dry run: nothing was moved"));
    assert!(sandbox.inbox().join("a.pdf").is_file());
}

#[test]
fn sort_json_without_yes_or_dry_run_is_rejected() {
    let sandbox = Sandbox::new("json-no-yes");
    sandbox.rules("*.pdf -> Docs\n");
    sandbox.write("a.pdf", b"pdf");

    let output = run(&sandbox, &["sort", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("--yes"), "{}", stderr(&output));
    assert!(sandbox.inbox().join("a.pdf").is_file());
}

#[test]
fn sort_never_overwrites_and_undo_restores_the_renamed_copy() {
    let sandbox = Sandbox::new("collision");
    sandbox.rules("*.pdf -> Docs\n");
    sandbox.write("a.pdf", b"new-inbox");
    sandbox.write("Docs/a.pdf", b"old-in-docs");

    let output = run(&sandbox, &["sort", "--yes", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        fs::read(sandbox.inbox().join("Docs/a.pdf")).unwrap(),
        b"old-in-docs"
    );
    assert_eq!(
        fs::read(sandbox.inbox().join("Docs/a (1).pdf")).unwrap(),
        b"new-inbox"
    );
    assert!(!sandbox.inbox().join("a.pdf").exists());

    let undo = run(&sandbox, &["undo", "--json"]);
    assert!(undo.status.success(), "{}", stderr(&undo));
    assert_eq!(json(&undo)["restored"], 1);
    assert_eq!(
        fs::read(sandbox.inbox().join("a.pdf")).unwrap(),
        b"new-inbox"
    );
    assert!(!sandbox.inbox().join("Docs/a (1).pdf").exists());
    assert_eq!(
        fs::read(sandbox.inbox().join("Docs/a.pdf")).unwrap(),
        b"old-in-docs"
    );
}

#[test]
fn undo_keeps_conflicts_in_the_run_and_can_finish_later() {
    let sandbox = Sandbox::new("conflict");
    sandbox.rules("*.pdf -> Docs\n");
    sandbox.write("a.pdf", b"a-original");
    sandbox.write("b.pdf", b"b-original");

    let output = run(&sandbox, &["sort", "--yes", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let run_id = json(&output)["run_id"].as_str().unwrap().to_string();

    // A new file takes the original name before undo runs.
    sandbox.write("a.pdf", b"a-blocker");

    let undo = run(&sandbox, &["undo", "--json"]);
    assert!(undo.status.success(), "{}", stderr(&undo));
    let value = json(&undo);
    assert_eq!(value["restored"], 1);
    assert_eq!(value["remaining"], 1);
    assert_eq!(value["completed"], false);
    assert_eq!(
        fs::read(sandbox.inbox().join("a.pdf")).unwrap(),
        b"a-blocker"
    );
    assert_eq!(
        fs::read(sandbox.inbox().join("b.pdf")).unwrap(),
        b"b-original"
    );
    assert_eq!(
        fs::read(sandbox.inbox().join("Docs/a.pdf")).unwrap(),
        b"a-original"
    );

    let runs = run(&sandbox, &["runs", "--json"]);
    let list = json(&runs);
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["run_id"], run_id.as_str());
    assert_eq!(list[0]["files"], 1);

    // Remove the blocker and undo the same run by id.
    fs::remove_file(sandbox.inbox().join("a.pdf")).unwrap();
    let second = run(&sandbox, &["undo", &run_id, "--json"]);
    assert!(second.status.success(), "{}", stderr(&second));
    let value = json(&second);
    assert_eq!(value["restored"], 1);
    assert_eq!(value["completed"], true);
    assert_eq!(
        fs::read(sandbox.inbox().join("a.pdf")).unwrap(),
        b"a-original"
    );

    let runs = run(&sandbox, &["runs", "--json"]);
    assert_eq!(json(&runs).as_array().unwrap().len(), 0);
}

#[test]
fn hidden_files_folders_and_links_are_left_alone() {
    let sandbox = Sandbox::new("skip");
    sandbox.rules("*.pdf -> Docs\n");
    sandbox.write(".hidden.pdf", b"dot");
    sandbox.write("nested/inner.pdf", b"nested");
    sandbox.write("plain.pdf", b"plain");

    let output = cli(&sandbox.inbox())
        .args(["check", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let value = json(&output);
    assert_eq!(value["files_to_move"], 1);
    assert_eq!(value["hidden_skipped"], 1);
    assert_eq!(value["folders_skipped"], 1);
    assert_eq!(value["moves"][0]["file"], "plain.pdf");

    let sorted = run(&sandbox, &["sort", "--yes"]);
    assert!(sorted.status.success(), "{}", stderr(&sorted));
    assert!(sandbox.inbox().join(".hidden.pdf").is_file());
    assert!(sandbox.inbox().join("nested/inner.pdf").is_file());
    assert!(sandbox.inbox().join("Docs/plain.pdf").is_file());
}

#[test]
fn files_already_in_their_folder_are_not_moved_again() {
    let sandbox = Sandbox::new("in-place");
    sandbox.rules("* -> Sorted/{ext}\n");
    sandbox.write("Sorted/txt/notes.txt", b"already");
    // Only top-level files are scanned, so put one at the top that is in place.
    sandbox.rules("* -> .\n");
    sandbox.write("top.txt", b"top");

    let output = cli(&sandbox.inbox())
        .args(["check", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let value = json(&output);
    assert_eq!(value["files_to_move"], 0);
    assert_eq!(value["in_place"], 1);

    let sorted = run(&sandbox, &["sort", "--yes", "--json"]);
    assert!(sorted.status.success(), "{}", stderr(&sorted));
    let value = json(&sorted);
    // An empty plan still answers with the outcome shape, so scripts read one schema.
    assert_eq!(value["status"], "nothing_moved");
    assert_eq!(value["files_moved"], 0);
    assert!(value["run_id"].is_null());
    assert!(value["moved"].as_array().unwrap().is_empty());
    assert!(value["skipped"].as_array().unwrap().is_empty());
    assert!(sandbox.inbox().join("top.txt").is_file());
}

#[test]
fn rules_file_location_sets_the_default_folder() {
    let sandbox = Sandbox::new("context");
    sandbox.rules("*.pdf -> Docs\n");
    sandbox.write("a.pdf", b"pdf");

    // Run from the sandbox root, pointing at the rules file inside the inbox.
    let rules_arg = sandbox.inbox().join("mailroom.rules");
    let output = cli(&sandbox.root)
        .arg("check")
        .arg("--rules")
        .arg(&rules_arg)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let value = json(&output);
    assert_eq!(value["files_to_move"], 1);
    assert!(value["folder"].as_str().unwrap().ends_with("inbox"));

    // --folder picks up mailroom.rules from that folder.
    let output = cli(&sandbox.root)
        .arg("check")
        .arg("--folder")
        .arg(sandbox.inbox())
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(json(&output)["files_to_move"], 1);
}

#[test]
fn watch_once_sorts_only_stable_files_unless_settle_is_zero() {
    let sandbox = Sandbox::new("watch");
    sandbox.rules("*.pdf -> Docs\n");
    let old = sandbox.write("old.pdf", b"old");
    let two_minutes_ago = SystemTime::now() - Duration::from_secs(120);
    let secs = two_minutes_ago
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    set_mtime(&old, secs);
    sandbox.write("fresh.pdf", b"fresh");

    let output = run(&sandbox, &["watch", "--once", "--settle", "5"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("MOVE"), "{text}");
    assert!(text.contains("old.pdf"), "{text}");
    assert!(text.contains("Docs"), "{text}");
    assert!(sandbox.inbox().join("Docs/old.pdf").is_file());
    assert!(sandbox.inbox().join("fresh.pdf").is_file());

    let second = run(&sandbox, &["watch", "--once", "--settle", "0"]);
    assert!(second.status.success(), "{}", stderr(&second));
    assert!(stdout(&second).contains("fresh.pdf"));
    assert!(sandbox.inbox().join("Docs/fresh.pdf").is_file());
    assert!(!sandbox.inbox().join("fresh.pdf").exists());

    // Both watch passes are undoable.
    let runs = run(&sandbox, &["runs", "--json"]);
    assert_eq!(json(&runs).as_array().unwrap().len(), 2);
}

#[test]
fn missing_rules_file_gives_an_actionable_error() {
    let sandbox = Sandbox::new("no-rules");
    sandbox.write("a.pdf", b"pdf");

    let output = cli(&sandbox.inbox()).arg("check").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("no rules file"), "{text}");
    assert!(text.contains("mailroom init"), "{text}");
}

#[test]
fn missing_folder_is_rejected() {
    let sandbox = Sandbox::new("no-folder");
    let missing = sandbox.root.join("does-not-exist");
    let output = cli(&sandbox.inbox())
        .arg("check")
        .arg("--folder")
        .arg(&missing)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("does not exist"), "{text}");
    assert!(text.contains("mailroom init"), "{text}");
}

#[test]
fn invalid_rules_report_the_line_and_the_problem() {
    let sandbox = Sandbox::new("bad-rules");
    sandbox.write("a.pdf", b"pdf");

    sandbox.rules("*.pdf -> Docs\n*.jpg Pictures\n");
    let output = cli(&sandbox.inbox()).arg("check").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("line 2"), "{text}");
    assert!(text.contains("->"), "{text}");

    sandbox.rules("*.pdf -> ../outside\n");
    let output = cli(&sandbox.inbox()).arg("check").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains(".."), "{}", stderr(&output));

    sandbox.rules("*.pdf -> C:\\Windows\\Temp\n");
    let output = cli(&sandbox.inbox()).arg("check").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("relative folder"),
        "{}",
        stderr(&output)
    );

    sandbox.rules("*.pdf -> Docs/{bogus}\n");
    let output = cli(&sandbox.inbox()).arg("check").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("bogus"), "{}", stderr(&output));

    sandbox.rules("# nothing here\n");
    let output = cli(&sandbox.inbox()).arg("check").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("no rules"), "{}", stderr(&output));
}

#[test]
fn undo_errors_are_clear() {
    let sandbox = Sandbox::new("undo-errors");
    let output = run(&sandbox, &["undo"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("no undo history"),
        "{}",
        stderr(&output)
    );

    let output = run(&sandbox, &["undo", "20000101-000000Z"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("not found"), "{}", stderr(&output));

    let output = run(&sandbox, &["undo", "../escape"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("not a valid run id"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn empty_folder_reports_nothing_to_do() {
    let sandbox = Sandbox::new("empty");
    sandbox.rules("*.pdf -> Docs\n");

    let check = cli(&sandbox.inbox())
        .args(["check", "--json"])
        .output()
        .unwrap();
    assert!(check.status.success());
    let value = json(&check);
    assert_eq!(value["files_to_move"], 0);
    assert!(value["moves"].as_array().unwrap().is_empty());

    let sort = run(&sandbox, &["sort", "--yes", "--json"]);
    assert!(sort.status.success(), "{}", stderr(&sort));
    let value = json(&sort);
    assert_eq!(value["status"], "nothing_moved");
    assert_eq!(value["files_moved"], 0);
    assert!(value["run_id"].is_null());
    assert!(value["moved"].as_array().unwrap().is_empty());
    let runs = run(&sandbox, &["runs", "--json"]);
    assert!(runs.status.success());
    assert_eq!(json(&runs).as_array().unwrap().len(), 0);
}

#[test]
fn placeholder_errors_do_not_break_stem_or_ext_rendering() {
    let sandbox = Sandbox::new("ext");
    sandbox.rules("README -> Docs\n* -> ByExt/{ext}\n");
    sandbox.write("README", b"no extension");
    sandbox.write("archive.tar.gz", b"tarball");

    let output = cli(&sandbox.inbox())
        .args(["check", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let value = json(&output);
    assert_eq!(value["files_to_move"], 2);
    assert_eq!(move_for(&value, "README")["destination"], "Docs");
    assert_eq!(
        move_for(&value, "archive.tar.gz")["destination"],
        "ByExt/gz"
    );
}

#[test]
fn undo_recovers_an_interrupted_sort_and_drops_stale_journal_entries() {
    let sandbox = Sandbox::new("stale-journal");
    sandbox.rules("*.pdf -> Docs\n");
    let moved = sandbox.write("a.pdf", b"a-content");
    let stale = sandbox.write("b.pdf", b"b-content");
    fs::create_dir_all(sandbox.inbox().join("Docs")).unwrap();
    let moved_to = sandbox.inbox().join("Docs").join("a.pdf");
    fs::rename(&moved, &moved_to).unwrap();

    // Hand-written journal, as a killed `sort` would leave it:
    //  1. a.pdf: entry written and the move finished (source is gone).
    //  2. b.pdf: entry written, but the process stopped before moving it.
    //  3. c.pdf: entry whose file has since been moved away by the user.
    // Plus a torn last line, as a crash in the middle of a write leaves it.
    let run_id = "20260101-000000Z";
    let run_dir = sandbox.state().join("runs").join(run_id);
    fs::create_dir_all(&run_dir).unwrap();
    let entry = |source: &Path, destination: &Path| {
        serde_json::json!({
            "source": source.display().to_string(),
            "destination": destination.display().to_string(),
            "size": 9,
            "quarantined": false,
            "rule": 1,
        })
        .to_string()
    };
    let journal = [
        entry(&moved, &moved_to),
        entry(&stale, &sandbox.inbox().join("Docs").join("b.pdf")),
        entry(
            &sandbox.inbox().join("c.pdf"),
            &sandbox.inbox().join("Docs").join("c.pdf"),
        ),
        "{\"source\": \"torn line".to_string(),
    ]
    .join("\n");
    fs::write(run_dir.join("journal.jsonl"), journal).unwrap();

    let undo = run(&sandbox, &["undo", "--json"]);
    assert!(undo.status.success(), "{}", stderr(&undo));
    let value = json(&undo);
    assert_eq!(value["restored"], 1);
    assert_eq!(value["remaining"], 0);
    assert_eq!(value["completed"], true);

    let skipped: Vec<String> = value["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line.as_str().unwrap().to_string())
        .collect();
    // A move that never happened must not be reported as a conflict.
    assert!(
        !skipped.iter().any(|line| line.contains("already exists")),
        "stale entry was reported as a conflict: {skipped:?}"
    );
    assert!(
        skipped.iter().any(|line| line.contains("unreadable line")),
        "{skipped:?}"
    );
    assert!(
        skipped.iter().any(|line| line.contains("no longer at")),
        "{skipped:?}"
    );
    assert_eq!(skipped.len(), 2, "{skipped:?}");

    // The moved file is back, the untouched file never left, the run is gone.
    assert_eq!(
        fs::read(sandbox.inbox().join("a.pdf")).unwrap(),
        b"a-content"
    );
    assert_eq!(
        fs::read(sandbox.inbox().join("b.pdf")).unwrap(),
        b"b-content"
    );
    assert!(!moved_to.exists());
    assert!(!run_dir.exists());
    let runs = run(&sandbox, &["runs", "--json"]);
    assert_eq!(json(&runs).as_array().unwrap().len(), 0);
}

#[test]
fn help_and_version_work() {
    let sandbox = Sandbox::new("help");
    let help = cli(&sandbox.root).arg("--help").output().unwrap();
    assert!(help.status.success());
    let text = stdout(&help);
    for word in ["init", "check", "sort", "undo", "runs", "watch"] {
        assert!(text.contains(word), "help should mention {word}: {text}");
    }
    let version = cli(&sandbox.root).arg("--version").output().unwrap();
    assert!(version.status.success());
    assert!(stdout(&version).starts_with("mailroom "));
}
