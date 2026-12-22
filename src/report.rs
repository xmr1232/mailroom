//! Text and JSON output for every command.

use std::io::{self, Write};
use std::path::Path;

use serde_json::{json, Value};

use crate::error::show;
use crate::organizer::{ApplyOutcome, Plan, RunSummary, UndoOutcome};
use crate::style;

pub const TOOL: &str = "mailroom";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn move_values(plan: &Plan) -> Vec<Value> {
    plan.moves
        .iter()
        .map(|m| {
            json!({
                "file": &m.name,
                "source": show(&m.source),
                "destination": &m.destination_label,
                "destination_path": if m.quarantine { None } else { Some(show(&m.destination_dir)) },
                "rule_line": m.rule_line,
                "size": m.size,
                "quarantine": m.quarantine,
            })
        })
        .collect()
}

fn plan_totals(plan: &Plan) -> (usize, u64) {
    (plan.moves.len(), plan.moves.iter().map(|m| m.size).sum())
}

pub fn check_json(plan: &Plan, rules_path: &Path) -> Result<String, serde_json::Error> {
    let (count, bytes) = plan_totals(plan);
    let value = json!({
        "tool": TOOL,
        "version": VERSION,
        "command": "check",
        "folder": show(&plan.folder),
        "rules": show(rules_path),
        "files_to_move": count,
        "bytes_to_move": bytes,
        "no_rule": &plan.no_rule,
        "in_place": plan.in_place,
        "waiting": plan.waiting,
        "hidden_skipped": plan.hidden,
        "folders_skipped": plan.folders,
        "moves": move_values(plan),
        "warnings": &plan.warnings,
    });
    serde_json::to_string_pretty(&value)
}

/// JSON for `sort --dry-run`: the full plan, with nothing changed on disk.
pub fn sort_plan_json(plan: &Plan) -> Result<String, serde_json::Error> {
    let (count, bytes) = plan_totals(plan);
    let value = json!({
        "tool": TOOL,
        "version": VERSION,
        "command": "sort",
        "status": "dry_run",
        "folder": show(&plan.folder),
        "files_to_move": count,
        "bytes_to_move": bytes,
        "moves": move_values(plan),
        "no_rule": &plan.no_rule,
    });
    serde_json::to_string_pretty(&value)
}

pub fn sort_outcome_json(outcome: &ApplyOutcome) -> Result<String, serde_json::Error> {
    let status = if outcome.moved == 0 {
        "nothing_moved"
    } else {
        "moved"
    };
    let value = json!({
        "tool": TOOL,
        "version": VERSION,
        "command": "sort",
        "status": status,
        "run_id": if outcome.run_id.is_empty() { None } else { Some(&outcome.run_id) },
        "run_dir": outcome.run_dir.as_ref().map(|path| show(path)),
        "files_moved": outcome.moved,
        "quarantined": outcome.quarantined,
        "bytes_moved": outcome.moved_bytes,
        "moved": outcome.moved_list.iter().map(|m| json!({
            "file": &m.file,
            "destination": &m.destination,
            "quarantine": m.quarantine,
        })).collect::<Vec<_>>(),
        "skipped": &outcome.skipped,
    });
    serde_json::to_string_pretty(&value)
}

pub fn undo_json(outcome: &UndoOutcome) -> Result<String, serde_json::Error> {
    let value = json!({
        "tool": TOOL,
        "version": VERSION,
        "command": "undo",
        "run_id": &outcome.run_id,
        "restored": outcome.restored,
        "remaining": outcome.remaining,
        "completed": outcome.completed,
        "skipped": &outcome.skipped,
    });
    serde_json::to_string_pretty(&value)
}

pub fn runs_json(runs: &[RunSummary]) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(runs)
}

fn print_no_rule(plan: &Plan, out: &mut impl Write) -> io::Result<()> {
    if plan.no_rule.is_empty() {
        return Ok(());
    }
    const MAX: usize = 10;
    let names: Vec<String> = plan.no_rule.iter().take(MAX).map(style::dim).collect();
    let more = plan.no_rule.len().saturating_sub(MAX);
    write!(out, "   {} {}", style::dim("no rule:"), names.join(", "))?;
    if more > 0 {
        write!(out, " {}", style::dim(format!("... and {more} more")))?;
    }
    writeln!(out)?;
    Ok(())
}

fn print_warnings(plan: &Plan, out: &mut impl Write) -> io::Result<()> {
    const MAX: usize = 5;
    for warning in plan.warnings.iter().take(MAX) {
        writeln!(out, "   {} {warning}", style::yellow("warning:"))?;
    }
    if plan.warnings.len() > MAX {
        writeln!(
            out,
            "   {}",
            style::dim(format!(
                "... and {} more warnings",
                plan.warnings.len() - MAX
            ))
        )?;
    }
    Ok(())
}

fn print_skipped(skipped: &[String], out: &mut impl Write) -> io::Result<()> {
    const MAX: usize = 10;
    for line in skipped.iter().take(MAX) {
        writeln!(out, "   {} {line}", style::yellow("skip"))?;
    }
    if skipped.len() > MAX {
        writeln!(
            out,
            "   {}",
            style::dim(format!("... and {} more skipped", skipped.len() - MAX))
        )?;
    }
    Ok(())
}

/// Print a plan as a list of `MOVE file -> folder` lines with a summary.
pub fn print_plan(
    plan: &Plan,
    rules_path: &Path,
    limit: usize,
    out: &mut impl Write,
) -> io::Result<()> {
    writeln!(out)?;
    if plan.moves.is_empty() {
        writeln!(
            out,
            "{} No file in '{}' needs to move.",
            style::bold_green("OK"),
            show(&plan.folder)
        )?;
        if !plan.no_rule.is_empty() {
            print_no_rule(plan, out)?;
        }
        let mut notes = vec![format!("{} already in place", plan.in_place)];
        if plan.waiting > 0 {
            notes.push(format!("{} still being written", plan.waiting));
        }
        notes.push(format!("{} hidden skipped", plan.hidden));
        notes.push(format!("{} folders skipped", plan.folders));
        writeln!(out, "   {}", style::dim(notes.join("  ·  ")))?;
        print_warnings(plan, out)?;
        return Ok(());
    }

    let (count, bytes) = plan_totals(plan);
    writeln!(
        out,
        "{} {} file{} ({}) would move  ·  rules: {}",
        style::bold("Plan:"),
        style::bold(count.to_string()),
        style::plural(count),
        style::human_size(bytes),
        show(rules_path)
    )?;
    writeln!(out)?;

    let shown = if limit == 0 { count } else { count.min(limit) };
    let width = plan
        .moves
        .iter()
        .take(shown)
        .map(|m| m.name.chars().count())
        .max()
        .unwrap_or(0)
        .clamp(16, 44);
    for item in plan.moves.iter().take(shown) {
        let pad = " ".repeat(width.saturating_sub(item.name.chars().count()));
        let destination = if item.quarantine {
            style::yellow("<quarantine>")
        } else {
            style::cyan(&item.destination_label)
        };
        writeln!(
            out,
            "  {}  {}{}  ->  {}  {}",
            style::bold_green("MOVE"),
            style::bold(&item.name),
            pad,
            destination,
            style::dim(format!("rule {}", item.rule_line))
        )?;
    }
    if shown < count {
        let rest = count - shown;
        writeln!(
            out,
            "  {}",
            style::dim(format!(
                "... and {rest} more file{} (use --limit 0 to show all, or --json)",
                style::plural(rest)
            ))
        )?;
    }
    writeln!(out)?;
    let mut totals = vec![format!("{count} file{} would move", style::plural(count))];
    if !plan.no_rule.is_empty() {
        totals.push(format!("{} with no matching rule", plan.no_rule.len()));
    }
    if plan.in_place > 0 {
        totals.push(format!("{} already in place", plan.in_place));
    }
    if plan.waiting > 0 {
        totals.push(format!("{} still being written", plan.waiting));
    }
    if plan.hidden > 0 {
        totals.push(format!("{} hidden skipped", plan.hidden));
    }
    writeln!(out, "{}", style::dim(totals.join("  ·  ")))?;
    print_no_rule(plan, out)?;
    print_warnings(plan, out)?;
    Ok(())
}

/// Print the result of `sort`.
pub fn print_apply_outcome(outcome: &ApplyOutcome, out: &mut impl Write) -> io::Result<()> {
    writeln!(out)?;
    if outcome.moved == 0 {
        writeln!(out, "{} Nothing was moved.", style::bold_yellow("Note:"))?;
        print_skipped(&outcome.skipped, out)?;
        return Ok(());
    }
    writeln!(
        out,
        "{} Moved {} file{} ({}).",
        style::bold_green("Done."),
        style::bold(outcome.moved.to_string()),
        style::plural(outcome.moved),
        style::human_size(outcome.moved_bytes)
    )?;
    if outcome.quarantined > 0 {
        writeln!(
            out,
            "   {} of them went to quarantine.",
            outcome.quarantined
        )?;
    }
    if let Some(run_dir) = &outcome.run_dir {
        writeln!(out, "   Run folder: {}", show(run_dir))?;
    }
    writeln!(
        out,
        "   Undo with:  {}",
        style::bold(format!("mailroom undo {}", outcome.run_id))
    )?;
    print_skipped(&outcome.skipped, out)?;
    Ok(())
}

/// Print the moves of one watch pass.
pub fn print_watch_outcome(outcome: &ApplyOutcome, out: &mut impl Write) -> io::Result<()> {
    for item in &outcome.moved_list {
        let destination = if item.quarantine {
            style::yellow("quarantine")
        } else {
            style::cyan(&item.destination)
        };
        writeln!(
            out,
            "  {}  {}  ->  {}",
            style::bold_green("MOVE"),
            style::bold(&item.file),
            destination
        )?;
    }
    if outcome.moved > 0 {
        writeln!(
            out,
            "  {}",
            style::dim(format!(
                "Moved {} file{} ({}). Undo: mailroom undo {}",
                outcome.moved,
                style::plural(outcome.moved),
                style::human_size(outcome.moved_bytes),
                outcome.run_id
            ))
        )?;
    }
    print_skipped(&outcome.skipped, out)?;
    Ok(())
}

/// Print the result of `undo`.
pub fn print_undo_outcome(outcome: &UndoOutcome, out: &mut impl Write) -> io::Result<()> {
    writeln!(out)?;
    writeln!(
        out,
        "{} Restored {} file{} from run {}.",
        style::bold_green("Undone."),
        style::bold(outcome.restored.to_string()),
        style::plural(outcome.restored),
        style::bold(&outcome.run_id)
    )?;
    if outcome.completed {
        writeln!(
            out,
            "   The run is empty and was removed from the undo history."
        )?;
    } else {
        writeln!(
            out,
            "   {} file{} stay in the run. Fix the conflicts below, then run `mailroom undo {}` again.",
            outcome.remaining,
            style::plural(outcome.remaining),
            outcome.run_id
        )?;
    }
    print_skipped(&outcome.skipped, out)?;
    Ok(())
}

/// Print the undo history list, newest first.
pub fn print_runs(runs: &[RunSummary], state: &Path, out: &mut impl Write) -> io::Result<()> {
    writeln!(out)?;
    if runs.is_empty() {
        writeln!(
            out,
            "No undo history in '{}'. Each `mailroom sort` creates one undoable run.",
            show(state)
        )?;
        return Ok(());
    }
    writeln!(
        out,
        "{}",
        style::bold(format!("Undo history in '{}' (newest first)", show(state)))
    )?;
    for run in runs.iter().rev() {
        let mut parts = vec![
            format!("{} file{}", run.files, style::plural(run.files)),
            style::human_size(run.bytes),
        ];
        if run.quarantined > 0 {
            parts.push(format!("{} quarantined", run.quarantined));
        }
        writeln!(
            out,
            "  {}  {}",
            style::bold(&run.run_id),
            style::dim(parts.join("  ·  "))
        )?;
    }
    writeln!(
        out,
        "{}",
        style::dim(
            "Restore a run with `mailroom undo <run-id>`, or `mailroom undo` for the newest one."
        )
    )?;
    Ok(())
}

/// Ask a yes/no question on the terminal. Defaults to no.
pub fn confirm(prompt: &str) -> io::Result<bool> {
    let mut out = io::stdout();
    write!(out, "{prompt} [y/N] ")?;
    out.flush()?;
    let mut line = String::new();
    let read = io::stdin().read_line(&mut line)?;
    if read == 0 {
        return Ok(false);
    }
    let answer = line.trim().to_ascii_lowercase();
    Ok(answer == "y" || answer == "yes")
}
