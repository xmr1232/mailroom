//! Command-line interface definition.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

const EXAMPLES: &str = "\
Examples:
  mailroom init ~/Downloads              Write a starter rules file
  mailroom check ~/Downloads             Preview where files would go
  mailroom sort ~/Downloads              Preview, confirm, then move the files
  mailroom sort --yes                    Same, without the question (scripts)
  mailroom undo                          Put every file from the last sort back
  mailroom watch --interval 5            Keep sorting new files as they arrive
  mailroom check --json                  Machine-readable plan";

#[derive(Parser, Debug)]
#[command(
    name = "mailroom",
    version,
    about = "Sort a folder automatically with simple rules, a safe preview, and an undo log.",
    long_about = "Mailroom sorts the files in one folder into subfolders with simple rules such as\n`*.pdf -> Documents/PDFs`. It shows a preview before it moves anything, never\noverwrites a file, and logs every move so `mailroom undo` can put the files back.",
    after_help = EXAMPLES
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Write a starter mailroom.rules file into a folder
    Init(InitArgs),
    /// Show what `sort` would do, without changing anything
    Check(CheckArgs),
    /// Move files into the folders their rules name
    Sort(SortArgs),
    /// Restore files from an undo run
    Undo(UndoArgs),
    /// List undo runs
    Runs(RunsArgs),
    /// Watch a folder and sort new files as they arrive
    Watch(WatchArgs),
}

#[derive(Args, Debug)]
pub struct InitArgs {
    /// Folder that receives mailroom.rules (default: current folder)
    #[arg(value_name = "DIR")]
    pub dir: Option<PathBuf>,
}

/// Options shared by check, sort and watch.
#[derive(Args, Debug, Clone)]
pub struct TargetArgs {
    /// Folder to sort (default: the folder that holds the rules file)
    #[arg(long, value_name = "DIR")]
    pub folder: Option<PathBuf>,
    /// Rules file (default: mailroom.rules in the folder, else in the current folder)
    #[arg(long, value_name = "FILE")]
    pub rules: Option<PathBuf>,
    /// Maximum number of files to list (0 lists all)
    #[arg(long, value_name = "N", default_value_t = 30)]
    pub limit: usize,
}

#[derive(Args, Debug, Clone)]
pub struct StateArgs {
    /// Folder for undo history and quarantined files [env: MAILROOM_HOME]
    #[arg(long, value_name = "DIR", env = "MAILROOM_HOME")]
    pub state: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub struct CheckArgs {
    #[command(flatten)]
    pub target: TargetArgs,
    /// Print the plan as JSON instead of text
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct SortArgs {
    #[command(flatten)]
    pub target: TargetArgs,
    #[command(flatten)]
    pub state: StateArgs,
    /// Show the plan and exit without moving anything
    #[arg(long)]
    pub dry_run: bool,
    /// Move the files without asking for confirmation
    #[arg(long, short = 'y')]
    pub yes: bool,
    /// Print a JSON summary instead of text
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct UndoArgs {
    /// Run id to restore (default: the newest run)
    #[arg(value_name = "RUN_ID")]
    pub run_id: Option<String>,
    #[command(flatten)]
    pub state: StateArgs,
    /// Print a JSON summary instead of text
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct RunsArgs {
    #[command(flatten)]
    pub state: StateArgs,
    /// Print the list as JSON instead of text
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct WatchArgs {
    #[command(flatten)]
    pub target: TargetArgs,
    #[command(flatten)]
    pub state: StateArgs,
    /// Seconds between passes (minimum 1)
    #[arg(long, value_name = "SECS", default_value_t = 5)]
    pub interval: u64,
    /// Ignore files changed less than this many seconds ago (0 sorts at once)
    #[arg(long, value_name = "SECS", default_value_t = 2)]
    pub settle: u64,
    /// Run a single pass and exit
    #[arg(long)]
    pub once: bool,
}
