//! Mailroom: sort a folder automatically with simple rules, a safe preview,
//! and an undo log.

mod cli;
mod dates;
mod error;
mod journal;
mod moves;
mod organizer;
mod report;
mod rules;
mod style;

use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use clap::Parser;

use cli::{
    CheckArgs, Cli, Command, InitArgs, RunsArgs, SortArgs, StateArgs, TargetArgs, UndoArgs,
    WatchArgs,
};
use error::Error;
use rules::RuleSet;

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli.command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // A closed pipe (for example `mailroom check | head`) is not a failure.
            if let Error::Io { source, .. } = &error {
                if source.kind() == io::ErrorKind::BrokenPipe {
                    return ExitCode::SUCCESS;
                }
            }
            eprintln!("{} {error}", style::bold_yellow("error:"));
            if let Some(hint) = error.hint() {
                eprintln!("{} {hint}", style::bold_cyan("help:"));
            }
            ExitCode::from(1)
        }
    }
}

fn run(command: Command) -> Result<(), Error> {
    match command {
        Command::Init(args) => cmd_init(args),
        Command::Check(args) => cmd_check(args),
        Command::Sort(args) => cmd_sort(args),
        Command::Undo(args) => cmd_undo(args),
        Command::Runs(args) => cmd_runs(args),
        Command::Watch(args) => cmd_watch(args),
    }
}

fn write_err(error: io::Error) -> Error {
    Error::io("cannot write to standard output", error)
}

fn json_err(error: serde_json::Error) -> Error {
    Error::user(format!("cannot encode JSON output: {error}"))
}

fn write_stdout(text: &str) -> Result<(), Error> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())
        .and_then(|_| out.flush())
        .map_err(write_err)
}

fn absolute(path: &Path, what: &str) -> Result<PathBuf, Error> {
    std::path::absolute(path)
        .map_err(|e| Error::io(format!("cannot resolve {what} '{}'", path.display()), e))
}

fn folder_dir(folder: &Path) -> Result<PathBuf, Error> {
    let absolute = absolute(folder, "folder")?;
    match fs::metadata(&absolute) {
        Ok(meta) if meta.is_dir() => Ok(absolute),
        Ok(_) => Err(Error::user(format!("'{}' is not a folder.", folder.display()))),
        Err(_) => Err(Error::user(format!(
            "folder '{}' does not exist. Check the path, or run `mailroom init {}` to create it with starter rules.",
            folder.display(),
            folder.display()
        ))),
    }
}

/// Find the folder to sort and the rules file that applies to it.
fn resolve_context(target: &TargetArgs) -> Result<(PathBuf, PathBuf), Error> {
    let cwd =
        std::env::current_dir().map_err(|e| Error::io("cannot read the current folder", e))?;
    match (&target.folder, &target.rules) {
        (Some(folder), Some(rules)) => Ok((folder_dir(folder)?, absolute(rules, "rules file")?)),
        (Some(folder), None) => {
            let folder = folder_dir(folder)?;
            let inside = folder.join("mailroom.rules");
            let in_cwd = cwd.join("mailroom.rules");
            let rules = if inside.is_file() {
                inside
            } else if in_cwd.is_file() {
                in_cwd
            } else {
                return Err(Error::user(format!(
                    "no rules file found. Expected '{}'. Run `mailroom init {}` to create one, or pass --rules <FILE>.",
                    inside.display(),
                    folder.display()
                )));
            };
            Ok((folder, rules))
        }
        (None, Some(rules)) => {
            let rules = absolute(rules, "rules file")?;
            let parent = rules
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| cwd.clone());
            Ok((folder_dir(&parent)?, rules))
        }
        (None, None) => {
            let rules = cwd.join("mailroom.rules");
            if !rules.is_file() {
                return Err(Error::user(format!(
                    "no rules file found at '{}'. Run `mailroom init` to create one, or pass --rules <FILE>.",
                    rules.display()
                )));
            }
            Ok((cwd, rules))
        }
    }
}

fn load_rules(path: &Path) -> Result<RuleSet, Error> {
    let text = fs::read_to_string(path)
        .map_err(|e| Error::io(format!("cannot read rules file '{}'", path.display()), e))?;
    RuleSet::parse(&text).map_err(|message| Error::user(format!("{}: {message}", path.display())))
}

fn state_dir(state: &StateArgs) -> Result<PathBuf, Error> {
    let dir = match &state.state {
        Some(dir) => dir.clone(),
        None => organizer::default_state_dir()?,
    };
    absolute(&dir, "state folder")
}

fn print_plan_to_stdout(
    plan: &organizer::Plan,
    rules_path: &Path,
    limit: usize,
) -> Result<(), Error> {
    let mut out = io::stdout().lock();
    report::print_plan(plan, rules_path, limit, &mut out).map_err(write_err)?;
    out.flush().map_err(write_err)
}

fn cmd_init(args: InitArgs) -> Result<(), Error> {
    let cwd =
        std::env::current_dir().map_err(|e| Error::io("cannot read the current folder", e))?;
    let dir = absolute(&args.dir.unwrap_or(cwd), "folder")?;
    let rules_path = dir.join("mailroom.rules");
    if rules_path.exists() {
        return Err(Error::user(format!(
            "'{}' already exists. Edit it directly, or delete it first. Mailroom never overwrites your rules.",
            rules_path.display()
        )));
    }
    fs::create_dir_all(&dir)
        .map_err(|e| Error::io(format!("cannot create folder '{}'", dir.display()), e))?;
    fs::write(&rules_path, rules::STARTER_RULES)
        .map_err(|e| Error::io(format!("cannot write '{}'", rules_path.display()), e))?;

    let mut out = io::stdout().lock();
    writeln!(
        out,
        "{} Created {}",
        style::bold_green("Done."),
        style::bold(rules_path.display().to_string())
    )
    .map_err(write_err)?;
    writeln!(
        out,
        "   Edit the rules if you like, then run one of these from '{}':",
        dir.display()
    )
    .map_err(write_err)?;
    writeln!(out, "     mailroom check     preview where files would go").map_err(write_err)?;
    writeln!(
        out,
        "     mailroom sort      move the files after you confirm"
    )
    .map_err(write_err)?;
    writeln!(out, "     mailroom watch     sort new files as they arrive").map_err(write_err)?;
    out.flush().map_err(write_err)
}

fn cmd_check(args: CheckArgs) -> Result<(), Error> {
    let (folder, rules_path) = resolve_context(&args.target)?;
    let rules = load_rules(&rules_path)?;
    let plan = organizer::build_plan(&folder, &rules, None, Some(&rules_path))?;
    if args.json {
        let text = report::check_json(&plan, &rules_path).map_err(json_err)?;
        return write_stdout(&format!("{text}\n"));
    }
    let mut out = io::stdout().lock();
    report::print_plan(&plan, &rules_path, args.target.limit, &mut out).map_err(write_err)?;
    if plan.moves.is_empty() {
        writeln!(
            out,
            "{}",
            style::dim("Add or edit rules in the rules file, then run `mailroom check` again.")
        )
        .map_err(write_err)?;
    } else {
        writeln!(
            out,
            "{}",
            style::dim(
                "Nothing was changed. Run `mailroom sort` to preview and apply these moves."
            )
        )
        .map_err(write_err)?;
    }
    out.flush().map_err(write_err)
}

fn cmd_sort(args: SortArgs) -> Result<(), Error> {
    let (folder, rules_path) = resolve_context(&args.target)?;
    let rules = load_rules(&rules_path)?;
    let state = state_dir(&args.state)?;
    let plan = organizer::build_plan(&folder, &rules, None, Some(&rules_path))?;

    if args.dry_run {
        if args.json {
            let text = report::sort_plan_json(&plan).map_err(json_err)?;
            return write_stdout(&format!("{text}\n"));
        }
        print_plan_to_stdout(&plan, &rules_path, args.target.limit)?;
        println!("{}", style::dim("Dry run: nothing was moved."));
        return Ok(());
    }
    // `sort --json` always answers with the outcome shape, even for an empty
    // plan, so scripts only have one schema to read.
    if plan.moves.is_empty() {
        if args.json {
            let text =
                report::sort_outcome_json(&organizer::nothing_outcome()).map_err(json_err)?;
            return write_stdout(&format!("{text}\n"));
        }
        return print_plan_to_stdout(&plan, &rules_path, args.target.limit);
    }
    if args.json && !args.yes {
        return Err(Error::user(
            "--json needs --yes (move the files) or --dry-run (preview only).",
        ));
    }
    if !args.json {
        print_plan_to_stdout(&plan, &rules_path, args.target.limit)?;
        if !args.yes {
            let count = plan.moves.len();
            if !io::stdin().is_terminal() {
                return Err(Error::user(
                    "refusing to move files without confirmation because standard input is not a terminal. Re-run with --yes to move the files, or --dry-run to preview.",
                ));
            }
            let prompt = format!(
                "Move {count} file{} into the folders above?",
                style::plural(count)
            );
            if !report::confirm(&prompt).map_err(|e| Error::io("cannot read your answer", e))? {
                println!("Cancelled. Nothing was moved.");
                return Ok(());
            }
        }
    }

    let outcome = organizer::apply(&plan, &state)?;
    if args.json {
        let text = report::sort_outcome_json(&outcome).map_err(json_err)?;
        return write_stdout(&format!("{text}\n"));
    }
    let mut out = io::stdout().lock();
    report::print_apply_outcome(&outcome, &mut out).map_err(write_err)?;
    out.flush().map_err(write_err)
}

fn cmd_watch(args: WatchArgs) -> Result<(), Error> {
    let (folder, rules_path) = resolve_context(&args.target)?;
    let state = state_dir(&args.state)?;
    let interval = Duration::from_secs(args.interval.max(1));
    let settle = Duration::from_secs(args.settle);
    {
        let mut out = io::stdout().lock();
        writeln!(
            out,
            "{} Watching '{}' with {}",
            style::bold("Mailroom."),
            folder.display(),
            rules_path.display()
        )
        .map_err(write_err)?;
        writeln!(
            out,
            "   Files are sorted after they stay unchanged for {} second{}. Press Ctrl+C to stop.",
            settle.as_secs(),
            style::plural(settle.as_secs() as usize)
        )
        .map_err(write_err)?;
        out.flush().map_err(write_err)?;
    }

    loop {
        // Re-read the rules on every pass, so edits apply without a restart.
        let rules = match load_rules(&rules_path) {
            Ok(rules) => rules,
            Err(error) => {
                if args.once {
                    return Err(error);
                }
                eprintln!("{} {error}", style::yellow("warning:"));
                thread::sleep(interval);
                continue;
            }
        };
        let plan = organizer::build_plan(&folder, &rules, Some(settle), Some(&rules_path))?;
        let outcome = organizer::apply(&plan, &state)?;
        let mut out = io::stdout().lock();
        if outcome.moved > 0 {
            report::print_watch_outcome(&outcome, &mut out).map_err(write_err)?;
            out.flush().map_err(write_err)?;
        } else if args.once {
            writeln!(out, "{} Nothing to sort.", style::bold_green("OK")).map_err(write_err)?;
            out.flush().map_err(write_err)?;
        }
        drop(out);
        if args.once {
            break;
        }
        thread::sleep(interval);
    }
    Ok(())
}

fn cmd_undo(args: UndoArgs) -> Result<(), Error> {
    let state = state_dir(&args.state)?;
    let outcome = organizer::undo(&state, args.run_id.as_deref())?;
    if args.json {
        let text = report::undo_json(&outcome).map_err(json_err)?;
        return write_stdout(&format!("{text}\n"));
    }
    let mut out = io::stdout().lock();
    report::print_undo_outcome(&outcome, &mut out).map_err(write_err)?;
    out.flush().map_err(write_err)
}

fn cmd_runs(args: RunsArgs) -> Result<(), Error> {
    let state = state_dir(&args.state)?;
    let runs = organizer::list_runs(&state)?;
    if args.json {
        let text = report::runs_json(&runs).map_err(json_err)?;
        return write_stdout(&format!("{text}\n"));
    }
    let mut out = io::stdout().lock();
    report::print_runs(&runs, &state, &mut out).map_err(write_err)?;
    out.flush().map_err(write_err)
}
