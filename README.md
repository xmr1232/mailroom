# Mailroom

**Sort your Downloads folder automatically. Local-first, one small binary, and every move can be undone.**

[![CI](https://github.com/xmr1232/mailroom/actions/workflows/ci.yml/badge.svg)](https://github.com/xmr1232/mailroom/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-1.82%2B-orange.svg)

Mailroom is a command-line tool that keeps a folder tidy with plain-text rules:

```text
*.pdf                       ->  Documents/PDFs
*.jpg,*.png                 ->  Pictures/{year}/{month}
*.zip,*.7z,*.rar            ->  Archives
*.tmp,*.crdownload,*.part   ->  quarantine
```

It shows you a plan before it moves anything, never overwrites a file, and writes an undo log for every run. If you do not like the result, one command puts every file back where it was.

---

## Why Mailroom

- **Plain-text rules.** One rule per line, readable in any editor, stored next to the files it sorts. No database, no GUI profile to learn.
- **Preview first.** `mailroom check` and `mailroom sort` show exactly what would move and where. Nothing changes until you confirm.
- **Nothing is deleted or overwritten.** A name clash becomes `report (1).pdf`. Files that match `quarantine` move to Mailroom's own folder and can be restored with `undo`.
- **Every sort is undoable.** `mailroom undo` restores a run, even if the process was stopped with Ctrl+C in the middle (the journal is written before each move).
- **Watch mode.** `mailroom watch` keeps sorting new downloads as they arrive, and waits until a file stops changing so it does not touch a download in progress.
- **Made for scripts too.** JSON output on every command, stable exit codes, no prompts with `--yes`.
- **Small, private, offline.** A single native executable of about 1 MB. No account, no telemetry, no network calls, no background service.
- **Cross-platform.** Runs on Windows, Linux and macOS. No `unsafe` code.

## Install

### Prebuilt binaries

Download the archive for your system from the [Releases](https://github.com/xmr1232/mailroom/releases) page, unpack it, and put `mailroom` (or `mailroom.exe`) on your `PATH`.

| System | Asset |
| --- | --- |
| Windows x64 | `mailroom-x86_64-pc-windows-msvc.zip` (or `mailroom-x86_64-pc-windows-gnu.zip`) |
| Linux x64 | `mailroom-x86_64-unknown-linux-gnu.tar.gz` |
| macOS (Apple silicon) | `mailroom-aarch64-apple-darwin.tar.gz` |

### With Cargo

```sh
cargo install --git https://github.com/xmr1232/mailroom --locked
```

### From source

```sh
git clone https://github.com/xmr1232/mailroom
cd mailroom
cargo build --release --locked
# Windows: target\release\mailroom.exe
# Linux/macOS: target/release/mailroom
```

Requires stable Rust 1.82 or newer and a C linker (MSVC Build Tools on Windows, `cc` on Linux/macOS).

## Quick start

```sh
cd ~/Downloads
mailroom init        # write a starter mailroom.rules file
mailroom check       # preview where files would go
mailroom sort        # preview again, ask for confirmation, then move
mailroom undo        # change your mind: everything goes back
```

Run `mailroom` from the folder that holds `mailroom.rules`, or point at any folder or rules file:

```sh
mailroom check --folder ~/Downloads
mailroom check --rules ~/rules/downloads.rules
```

## Demo

Real terminal output from a small test folder, with `NO_COLOR=1` (colors are on by default in a terminal). Paths are shortened to `C:\Users\me\...`:

```text
$ mailroom init
Done. Created C:\Users\me\Downloads\mailroom.rules
   Edit the rules if you like, then run one of these from 'C:\Users\me\Downloads':
     mailroom check     preview where files would go
     mailroom sort      move the files after you confirm
     mailroom watch     sort new files as they arrive

$ mailroom check

Plan: 11 files (1.4 MiB) would move  ·  rules: C:\Users\me\Downloads\mailroom.rules

  MOVE  backup.zip                 ->  Archives  rule 18
  MOVE  Budget 2026.xlsx           ->  Documents/Spreadsheets  rule 13
  MOVE  clip.mp4                   ->  Videos/2026/02  rule 16
  MOVE  holiday.jpg                ->  Pictures/2026/03  rule 15
  MOVE  Invoice-2026-03.pdf        ->  Documents/PDFs  rule 11
  MOVE  movie.mp4.crdownload       ->  <quarantine>  rule 20
  MOVE  Notes.txt                  ->  Documents/Text  rule 12
  MOVE  Q3 Report.pdf              ->  Documents/PDFs  rule 11
  MOVE  screenshot 2026-03-15.png  ->  Pictures/2026/03  rule 15
  MOVE  setup.exe                  ->  Installers  rule 19
  MOVE  song.mp3                   ->  Music  rule 17

11 files would move  ·  1 with no matching rule
   no rule: random.bin
Nothing was changed. Run `mailroom sort` to preview and apply these moves.

$ mailroom sort --yes

... (same plan) ...

Done. Moved 11 files (1.4 MiB).
   1 of them went to quarantine.
   Run folder: C:\Users\me\.mailroom\runs\20261222-094351Z
   Undo with:  mailroom undo 20261222-094351Z

$ find . -type f | sort
./Archives/backup.zip
./Documents/PDFs/Invoice-2026-03.pdf
./Documents/PDFs/Q3 Report.pdf
./Documents/Spreadsheets/Budget 2026.xlsx
./Documents/Text/Notes.txt
./Installers/setup.exe
./Music/song.mp3
./Pictures/2026/03/holiday.jpg
./Pictures/2026/03/screenshot 2026-03-15.png
./Videos/2026/02/clip.mp4
./mailroom.rules
./random.bin

$ mailroom runs

Undo history in 'C:\Users\me\.mailroom' (newest first)
  20261222-094351Z  11 files  ·  1.4 MiB  ·  1 quarantined
Restore a run with `mailroom undo <run-id>`, or `mailroom undo` for the newest one.

$ mailroom undo

Undone. Restored 11 files from run 20261222-094351Z.
   The run is empty and was removed from the undo history.
```

In a real terminal, `MOVE` is green, destinations are cyan, rule numbers are dim, and the `<quarantine>` marker is yellow.

## Rules file

```text
# Lines starting with # are comments.
<file name patterns>   ->   <destination folder>
```

- **Patterns** are comma-separated file names. `*` matches any text, `?` matches one character. Matching ignores case on every system.
- **First match wins.** Put specific rules above general ones.
- **Destinations** are folders inside the folder being sorted, separated by `/` or `\`.
- **Placeholders** in destinations: `{year}`, `{month}` (01–12), `{day}` (01–31), `{stem}`, `{ext}`. Dates come from the file's modification time in UTC.
- **`quarantine`** as the destination moves the file to Mailroom's own quarantine folder instead of a subfolder. `mailroom undo` restores it like any other move.

Example:

```text
report*                      -> Reports/{year}
*.pdf                        -> Documents/PDFs
*.jpg,*.jpeg,*.png,*.webp    -> Pictures/{year}/{month}
*.tmp,*.crdownload,*.part    -> quarantine
*                            -> Misc/{ext}
```

What Mailroom leaves alone:

- files at the top level of the folder only (it never recurses into subfolders),
- folders, symbolic links and Windows junctions,
- hidden files (names that start with `.`),
- the rules file itself,
- files that are already inside their rule folder.

Invalid rules are rejected with the line number and the reason. Absolute paths, `..`, drive letters and the reserved `.mailroom` folder are not allowed as destinations, so a rule can never move files outside the folder you chose.

## Commands

| Command | What it does |
| --- | --- |
| `mailroom init [DIR]` | Write a starter `mailroom.rules` into `DIR` (default: current folder). Never overwrites an existing file. |
| `mailroom check` | Show the plan. Read-only. |
| `mailroom sort` | Show the plan, ask `[y/N]`, then move the files and record an undo run. |
| `mailroom undo [RUN_ID]` | Restore a run (default: the newest one). Never overwrites a file. |
| `mailroom runs` | List undo runs, oldest first. |
| `mailroom watch` | Poll the folder and sort matching files that have stopped changing. |

Common options for `check`, `sort` and `watch`:

| Option | Meaning |
| --- | --- |
| `--folder <DIR>` | Folder to sort. Default: the folder that holds the rules file. |
| `--rules <FILE>` | Rules file. Default: `mailroom.rules` in the folder, else in the current folder. |
| `--limit <N>` | Maximum number of files to list (0 shows all; default 30). |

Extra options for `sort`:

| Option | Meaning |
| --- | --- |
| `-y`, `--yes` | Do not ask for confirmation (for scripts). |
| `--dry-run` | Print the plan and exit. |
| `--json` | Print a JSON summary. Needs `--yes` or `--dry-run`. |
| `--state <DIR>` | Undo history and quarantine folder. Default `~/.mailroom`; env `MAILROOM_HOME`. |

Extra options for `watch`:

| Option | Meaning |
| --- | --- |
| `--interval <SECS>` | Seconds between passes (default 5). |
| `--settle <SECS>` | Only move files changed at least this many seconds ago (default 2; 0 moves at once). |
| `--once` | Run one pass and exit (useful for cron and Task Scheduler). |

`--state` and `MAILROOM_HOME` also work with `undo` and `runs`.

## JSON output

Every command supports `--json`. Example (`mailroom check --json`, shortened):

```json
{
  "bytes_to_move": 1456021,
  "command": "check",
  "files_to_move": 11,
  "folder": "C:\\Users\\me\\Downloads",
  "folders_skipped": 6,
  "hidden_skipped": 0,
  "in_place": 0,
  "moves": [
    {
      "destination": "Documents/PDFs",
      "destination_path": "C:\\Users\\me\\Downloads\\Documents/PDFs",
      "file": "Invoice-2026-03.pdf",
      "quarantine": false,
      "rule_line": 11,
      "size": 42000,
      "source": "C:\\Users\\me\\Downloads\\Invoice-2026-03.pdf"
    }
  ],
  "no_rule": ["random.bin"],
  "rules": "C:\\Users\\me\\Downloads\\mailroom.rules",
  "tool": "mailroom",
  "version": "0.1.0",
  "waiting": 0,
  "warnings": []
}
```

`sort --dry-run --json` returns the plan with `status: "dry_run"`. `sort --yes --json` always returns the outcome shape, also when no file matches a rule: `status` is `"moved"` or `"nothing_moved"`, with `run_id`, `run_dir`, `files_moved`, `quarantined`, `bytes_moved`, `moved` and `skipped`. `undo --json` returns `restored`, `remaining`, `completed` and `skipped`.

## Watching a folder

```sh
mailroom watch --folder ~/Downloads --interval 5
```

Every pass re-reads the rules file, so edits apply without a restart. Files are moved only after their modification time is older than `--settle` seconds. Each pass that moves something creates its own undo run. Press Ctrl+C to stop.

To start it at login:

- **Windows:** Task Scheduler → Create Task → trigger "At log on" → action `C:\Tools\mailroom.exe` with arguments `watch --folder "C:\Users\me\Downloads"`.
- **Linux:** a systemd user service or `@reboot` cron entry: `@reboot /usr/local/bin/mailroom watch --folder /home/me/Downloads`.
- **macOS:** a `launchd` agent with `ProgramArguments` = `["/usr/local/bin/mailroom", "watch", "--folder", "/Users/me/Downloads"]`.

## How undo works

```text
~/.mailroom/
├── runs/
│   └── 20261222-094351Z/
│       └── journal.jsonl        one JSON line per move: source, destination, size
└── files/
    └── 20261222-094351Z/        files sent to "quarantine"
        └── C/Users/me/Downloads/movie.mp4.crdownload
```

1. Before each move, Mailroom appends the planned move to the run journal (a write-ahead log) and flushes it.
2. It moves the file with a rename. Across drives it copies to a `.part` file, checks the byte count, keeps the modification time, renames, and only then removes the source.
3. When the run ends, the journal is rewritten to contain only the moves that succeeded.
4. `undo` reads the journal and classifies each entry: a file that is still at its recorded destination is moved back when nothing exists at the original path; if a new file now sits at the original path, the entry is reported as a conflict and stays in the run, so you can fix the problem and run `undo <run-id>` again; an entry whose move never happened (the process stopped between the journal write and the rename) is dropped quietly and is never reported as a conflict; an entry whose file is no longer at the destination is reported and dropped. When no entries are left, the run folder is removed. Unreadable journal lines are reported as a warning.

If Mailroom is killed in the middle of a sort, the journal still holds the entries written before the kill, and `undo` restores every file that actually moved. If Mailroom moves a file to a folder and you later move it somewhere else yourself, `undo` cannot follow it and says so.

## Benchmarks

`scripts/bench.sh` creates a temporary folder of random files spread over 24 months, then times the real binary:

```sh
cargo build --release --locked
bash scripts/bench.sh 6000
```

Measured on Windows (12 logical CPUs), release build, temp folder on the system drive:

| Operation | Files | Measured time | Throughput (computed from the time) |
| --- | --- | --- | --- |
| `check` (read folder, match rules, build plan) | 6,000 files, 1,503 MiB in folder | **428 ms** | ≈14,000 files/s |
| `sort --yes` (journal + moves, 24 new folders, 500 quarantined) | 5,500 files, 1,378 MiB moved | **5,452 ms** | ≈1,000 files/s, ≈253 MiB/s |
| `runs` (list one run) | 1 run | **67 ms** | — |
| `undo` (5,500 files moved back) | 5,500 files | **4,148 ms** | ≈1,330 files/s |

500 `.bin` files matched no rule and were left in place. The time is spent mostly in file system calls: creating 24 destination folders, renaming files and appending to the journal on a local drive.

These are wall-clock numbers from one synthetic run. Real folders vary with disk speed, antivirus scanning and the number of destination folders.

## Comparison with commercial folder organizers

| | Mailroom | Hazel (macOS) | File Juggler (Windows) | DropIt (Windows) | Belvedere (Windows) |
| --- | --- | --- | --- | --- | --- |
| Price | Free, MIT | Paid | Paid | Free | Free, open source |
| Platform | Windows, Linux, macOS | macOS only | Windows only | Windows only | Windows only |
| Rules stored as plain text | Yes (`mailroom.rules`) | No, edited in the app | No, edited in the app | Profile files | No, edited in the app |
| Preview before moving | Yes, with `check` | Yes | Yes | Yes | Limited |
| Undo log for automatic sorts | Yes, one command | No command-line undo | No command-line undo | No command-line undo | No |
| Command line and JSON output | Yes | No | No | Limited | No |
| Watch a folder | Yes | Yes | Yes | Yes | Yes |
| Extras | Focused on one job | Many actions (tags, scripts, sync) | Rich rule builder | Many actions | Simple rule set |

Hazel and File Juggler are mature GUI products with features Mailroom does not have, such as tag management, app-specific actions and visual rule editors. Mailroom wins when you want a small, auditable, scriptable tool whose rules live in version control and whose every move can be reversed from the terminal. DropIt is a free GUI alternative; Belvedere is an older open-source GUI tool. Feature and price details come from public documentation as of December 2026. Check each vendor for current details.

Mailroom is not a duplicate-file finder, a sync tool or a backup tool. It only moves files into subfolders of one folder you name, and it can always put them back.

## Architecture

```text
src/
├── main.rs        command handlers, context resolution (folder + rules + state), watch loop
├── cli.rs         clap definitions, help text and examples
├── rules.rs       rule parser, wildcard matcher, placeholder templates, starter rules
├── organizer.rs   plan builder, apply, undo, run listing
├── journal.rs     write-ahead undo journal, run folders, log entries
├── moves.rs       collision-safe move, destination names, quarantine paths
├── dates.rs       UTC date and time helpers (no date library)
├── report.rs      human-readable output and JSON for every command
├── style.rs       ANSI colors (respects NO_COLOR and pipes), size formatting
└── error.rs       error type with context and actionable hints
```

Data flow for `sort`:

1. `cli` parses options. `main` resolves the folder, the rules file and the state folder.
2. `rules::RuleSet::parse` validates every rule and rejects unsafe destinations.
3. `organizer::build_plan` reads one directory level, matches names, renders placeholders and builds a deterministic `Plan`. It touches nothing on disk except metadata.
4. `main` prints the plan and asks for confirmation.
5. `organizer::apply` writes the journal, moves files without overwriting, and compacts the journal.
6. `report` prints the run id and the undo command. The same plan can be printed as JSON instead.

Design choices:

- **Only three direct dependencies:** `clap` (arguments), `serde` and `serde_json` (journal, JSON output). No async runtime, no file-watching library, no date library.
- **Writing files is separate from planning.** A `Plan` cannot move anything by itself; only `apply` does, and `apply` re-checks every source and destination.
- **The write-ahead journal is the source of truth.** The undo logic derives what happened from the journal plus the file system, which makes crashes recoverable without a separate recovery mode.
- **Deterministic output.** Entries are sorted case-insensitively, ties are broken by exact name, so tests and diffs are stable.
- **Errors say what to do.** Missing folder, missing rules file, bad rule, non-interactive `sort`, missing run: each message names the path, the problem and the next command to run.

## Testing

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --locked
```

The suite has **37 tests**: 15 unit tests and 22 end-to-end tests that run the real binary against temporary folders.

- Unit tests: rule parsing, every rejection case (missing `->`, absolute paths, `..`, drive letters, unknown placeholders, reserved folders, line numbers), wildcard matching, template rendering, date conversions, collision-safe names.
- End-to-end tests: `init` and overwrite protection, `check` JSON and text, first-match-wins, `sort --yes` with nested folders and quarantine, modification-time preservation, refusal without a terminal and without `--yes`, `--dry-run`, one JSON shape for empty and non-empty `sort --json` outcomes, name collisions (no overwrite), undo after a conflict, undo from a hand-written interrupted journal (finished, stale, lost and torn entries), hidden files and folders, files already in place, rules file discovery from different working folders, `watch --once` with the settle delay, every error path (missing rules, missing folder, invalid rules, unknown run id, path traversal in a run id), and `--help`/`--version`.

The GitHub Actions workflow (`.github/workflows/ci.yml`) is set up to run formatting, clippy, tests and a release build on Ubuntu, Windows and macOS for every push and pull request, and to build and attach release binaries when a `v*` tag is pushed. Tags are written so the workflow only adds assets and never replaces the hand-written release notes (`append_body`).

## Limitations

- Only files directly inside the sorted folder are considered. Subfolders are never scanned or changed.
- `{year}`, `{month}` and `{day}` use the file's modification time in UTC, not local time. A file modified late in the evening in a timezone far from UTC can land in the neighbouring day or month.
- Rules cannot rename files; they choose a destination folder. A name clash always resolves to `name (1).ext`, never an overwrite.
- Pattern matching is case-insensitive on every platform, which is friendly on Windows and macOS but differs from case-sensitive expectations on Linux.
- Watch mode applies moves without a prompt (the confirmation would block a background process). Every pass is still undoable.
- `undo` only restores files that are still at the destination recorded in the journal.
- `undo` moves files back but leaves the empty folders that `sort` created. Remove them yourself if you do not need them.
- Symlinks and Windows junctions are never followed or sorted.

## Roadmap

- **0.2:** local-time placeholders, per-rule options (for example "only if newer", "move to quarantine on clash"), optional renaming templates.
- **0.3:** rule testing (`mailroom test <file>`), exclude patterns, multiple folders in one watch process, `--config` file for watch settings.
- **Later:** a curses-style interactive review screen, a Windows startup helper, and a dry-run diff between two rule sets.

Non-goals: cloud services, accounts, telemetry, background daemons with a UI, and deleting files.

## License

MIT. See [LICENSE](LICENSE).
