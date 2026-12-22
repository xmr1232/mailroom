//! Rule parsing, wildcard matching and destination templates.
//!
//! A rules file has one rule per line:
//!
//! ```text
//! *.pdf,*.docx   ->   Documents/{year}
//! *.tmp          ->   quarantine
//! ```
//!
//! Patterns are file-name globs (`*` and `?`), matched without regard to case.
//! The first matching rule wins. Destinations are folders relative to the
//! folder being sorted.

use std::path::{Component, Path};
use std::time::SystemTime;

use crate::dates::civil_date_utc;

/// Placeholders allowed in a destination folder.
pub const PLACEHOLDERS: [&str; 5] = ["year", "month", "day", "stem", "ext"];

/// Rules file written by `mailroom init`.
pub const STARTER_RULES: &str = "\
# Mailroom rules. First matching rule wins.
#
#   <file name patterns>  ->  <destination folder>
#
# Patterns are comma-separated file names. * matches any text, ? matches one
# character. Matching ignores case. Destinations are folders inside the
# folder being sorted. Placeholders: {year} {month} {day} {stem} {ext}.
# The destination 'quarantine' moves matching files into Mailroom's own
# quarantine folder; `mailroom undo` puts them back.

*.pdf                                        -> Documents/PDFs
*.doc,*.docx,*.odt,*.rtf,*.txt               -> Documents/Text
*.xls,*.xlsx,*.csv,*.ods                     -> Documents/Spreadsheets
*.ppt,*.pptx,*.odp                           -> Documents/Slides
*.jpg,*.jpeg,*.png,*.gif,*.webp,*.svg        -> Pictures/{year}/{month}
*.mp4,*.mkv,*.mov,*.avi,*.webm               -> Videos/{year}/{month}
*.mp3,*.flac,*.wav,*.ogg,*.m4a               -> Music
*.zip,*.7z,*.rar,*.tar,*.gz                  -> Archives
*.exe,*.msi,*.dmg,*.deb,*.rpm                -> Installers
*.tmp,*.crdownload,*.part                    -> quarantine
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// Folder relative to the sorted folder, possibly with placeholders.
    Folder(String),
    /// Move to Mailroom's own quarantine area.
    Quarantine,
}

#[derive(Debug, Clone)]
pub struct Rule {
    /// 1-based line number in the rules file.
    pub line: usize,
    /// Lower-cased file-name patterns.
    pub patterns: Vec<String>,
    pub destination: Destination,
}

#[derive(Debug, Clone)]
pub struct RuleSet {
    pub rules: Vec<Rule>,
}

/// Facts about one file, used to fill destination placeholders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFacts {
    pub stem: String,
    pub ext: String,
    pub year: u32,
    pub month: u32,
    pub day: u32,
}

impl RuleSet {
    /// Parse the text of a rules file. Problems report the line number.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut rules = Vec::new();
        for (index, raw_line) in text.lines().enumerate() {
            let line_no = index + 1;
            // Ignore a UTF-8 byte order mark on the first line.
            let line = raw_line.trim_start_matches('\u{feff}').trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            rules.push(parse_rule(line, line_no)?);
        }
        if rules.is_empty() {
            return Err(
                "the rules file has no rules. Add a line such as: *.pdf -> Documents/PDFs"
                    .to_string(),
            );
        }
        Ok(RuleSet { rules })
    }

    /// First rule whose pattern matches the file name. Case-insensitive.
    pub fn match_file(&self, file_name: &str) -> Option<&Rule> {
        let lower = file_name.to_lowercase();
        self.rules.iter().find(|rule| {
            rule.patterns
                .iter()
                .any(|pattern| wildcard_match(pattern, &lower))
        })
    }
}

impl Rule {
    /// Destination folder for a file, or `None` when the rule sends it to quarantine.
    pub fn render(&self, facts: &FileFacts) -> Option<String> {
        match &self.destination {
            Destination::Quarantine => None,
            Destination::Folder(template) => Some(render_template(template, facts)),
        }
    }
}

fn parse_rule(line: &str, line_no: usize) -> Result<Rule, String> {
    let (left, right) = line.split_once("->").ok_or_else(|| {
        format!(
            "line {line_no}: missing '->'. Expected: <patterns> -> <destination>, for example: *.pdf -> Documents/PDFs"
        )
    })?;

    let patterns: Vec<String> = left
        .split(',')
        .map(|part| part.trim().to_lowercase())
        .filter(|part| !part.is_empty())
        .collect();
    if patterns.is_empty() {
        return Err(format!(
            "line {line_no}: no file pattern before '->'. Add one, for example: *.pdf"
        ));
    }
    for pattern in &patterns {
        if pattern.contains(['/', '\\']) {
            return Err(format!(
                "line {line_no}: pattern '{pattern}' must match a file name, so it cannot contain '/' or '\\'. Use a name pattern such as *.pdf"
            ));
        }
    }

    let raw_destination = right.trim();
    if raw_destination.is_empty() {
        return Err(format!(
            "line {line_no}: no destination after '->'. Add a folder, or the word quarantine"
        ));
    }
    if raw_destination.eq_ignore_ascii_case("quarantine") {
        return Ok(Rule {
            line: line_no,
            patterns,
            destination: Destination::Quarantine,
        });
    }

    let template = raw_destination.trim_end_matches(['/', '\\']).to_string();
    validate_template(&template, line_no)?;
    Ok(Rule {
        line: line_no,
        patterns,
        destination: Destination::Folder(template),
    })
}

fn validate_template(template: &str, line_no: usize) -> Result<(), String> {
    if template.is_empty() {
        return Err(format!(
            "line {line_no}: destination has no folder name. Use a relative folder such as Documents/PDFs"
        ));
    }
    if template.contains(':') {
        return Err(format!(
            "line {line_no}: destination '{template}' must be a relative folder inside the sorted folder, so ':' is not allowed"
        ));
    }
    for component in Path::new(template).components() {
        match component {
            Component::ParentDir => {
                return Err(format!(
                    "line {line_no}: destination '{template}' cannot contain '..'. Rules may only move files into folders below the sorted folder"
                ));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "line {line_no}: destination '{template}' must be a relative folder inside the sorted folder"
                ));
            }
            _ => {}
        }
    }
    // Check the first real folder name, so `./.mailroom/x` is caught too.
    let first = template
        .split(['/', '\\'])
        .map(str::trim)
        .find(|part| !part.is_empty() && *part != ".")
        .unwrap_or("")
        .to_ascii_lowercase();
    if first == ".mailroom" {
        return Err(format!(
            "line {line_no}: '.mailroom' is reserved for Mailroom's own state"
        ));
    }

    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            return Err(format!(
                "line {line_no}: placeholder in '{template}' has no closing '}}'"
            ));
        };
        let name = &after[..end];
        if !PLACEHOLDERS.contains(&name.to_ascii_lowercase().as_str()) {
            return Err(format!(
                "line {line_no}: unknown placeholder '{{{name}}}' in '{template}'. Use {{year}}, {{month}}, {{day}}, {{stem}} or {{ext}}"
            ));
        }
        rest = &after[end + 1..];
    }
    if rest.contains('}') {
        return Err(format!(
            "line {line_no}: stray '}}' in destination '{template}'"
        ));
    }
    Ok(())
}

/// Fill `{year}`, `{month}`, `{day}`, `{stem}` and `{ext}` (any case).
pub fn render_template(template: &str, facts: &FileFacts) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                match name.to_ascii_lowercase().as_str() {
                    "year" => out.push_str(&format!("{:04}", facts.year)),
                    "month" => out.push_str(&format!("{:02}", facts.month)),
                    "day" => out.push_str(&format!("{:02}", facts.day)),
                    "stem" => out.push_str(&facts.stem),
                    "ext" => out.push_str(&facts.ext),
                    other => {
                        out.push('{');
                        out.push_str(other);
                        out.push('}');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Collect the facts used by placeholders. Dates are taken from the file's
/// modification time in UTC.
pub fn file_facts(file_name: &str, modified: Option<SystemTime>) -> FileFacts {
    let path = Path::new(file_name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| file_name.to_string());
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let (year, month, day) = match modified {
        Some(time) => civil_date_utc(time),
        None => (1970, 1, 1),
    };
    FileFacts {
        stem,
        ext,
        year,
        month,
        day,
    }
}

/// Match a lower-case name against a lower-case pattern with `*` and `?`.
///
/// Uses the classic two-pointer algorithm with backtracking on the last `*`,
/// so it runs in linear time for normal patterns and never recurses.
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;

    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            p += 1;
            mark = t;
        } else if let Some(star_pos) = star {
            p = star_pos + 1;
            mark += 1;
            t = mark;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    fn facts() -> FileFacts {
        FileFacts {
            stem: "invoice-2026".into(),
            ext: "pdf".into(),
            year: 2026,
            month: 3,
            day: 7,
        }
    }

    #[test]
    fn parses_patterns_and_folders() {
        let set =
            RuleSet::parse("# comment\n\n*.pdf, *.PDF -> Documents/PDFs\n*.tmp -> Quarantine\n")
                .unwrap();
        assert_eq!(set.rules.len(), 2);
        assert_eq!(set.rules[0].line, 3);
        assert_eq!(set.rules[0].patterns, vec!["*.pdf", "*.pdf"]);
        assert_eq!(
            set.rules[0].destination,
            Destination::Folder("Documents/PDFs".into())
        );
        assert_eq!(set.rules[1].destination, Destination::Quarantine);
    }

    #[test]
    fn first_match_wins_and_ignores_case() {
        let set = RuleSet::parse("report* -> Reports\n* -> Other\n").unwrap();
        let rule = set.match_file("Report Final.PDF").unwrap();
        assert_eq!(rule.line, 1);
        let rule = set.match_file("notes.txt").unwrap();
        assert_eq!(rule.line, 2);
    }

    #[test]
    fn no_rule_returns_none() {
        let set = RuleSet::parse("*.pdf -> Docs\n").unwrap();
        assert!(set.match_file("photo.jpg").is_none());
    }

    #[test]
    fn wildcards_match_as_expected() {
        assert!(wildcard_match("*.pdf", "a.pdf"));
        assert!(wildcard_match("*.pdf", "archive.tar.pdf"));
        assert!(wildcard_match("a?c", "abc"));
        assert!(!wildcard_match("a?c", "ac"));
        assert!(wildcard_match("*", "anything"));
        assert!(wildcard_match("a*b*c", "aXXbYYc"));
        assert!(wildcard_match("invoice-*", "invoice-2026-03.pdf"));
        assert!(!wildcard_match("*.pdf", "a.pdfx"));
        assert!(!wildcard_match("abc", "ab"));
        assert!(wildcard_match("*report*", "my-report-final.doc"));
        assert!(wildcard_match("**a", "a"));
    }

    #[test]
    fn template_rendering_fills_placeholders() {
        assert_eq!(
            render_template("Documents/{year}", &facts()),
            "Documents/2026"
        );
        assert_eq!(
            render_template("Pics/{YEAR}/{month}/{day}", &facts()),
            "Pics/2026/03/07"
        );
        assert_eq!(
            render_template("ByType/{ext}/{stem}", &facts()),
            "ByType/pdf/invoice-2026"
        );
        assert_eq!(render_template("Plain", &facts()), "Plain");
    }

    #[test]
    fn file_facts_use_name_and_utc_mtime() {
        let time = UNIX_EPOCH + Duration::from_secs(1_773_576_000); // 2026-03-15T12:00:00Z
        let f = file_facts("Report.Final.PDF", Some(time));
        assert_eq!(f.stem, "Report.Final");
        assert_eq!(f.ext, "pdf");
        assert_eq!((f.year, f.month, f.day), (2026, 3, 15));
        let none = file_facts("README", None);
        assert_eq!(none.stem, "README");
        assert_eq!(none.ext, "");
        assert_eq!((none.year, none.month, none.day), (1970, 1, 1));
    }

    #[test]
    fn rejects_missing_arrow_and_empty_parts() {
        assert!(RuleSet::parse("*.pdf Documents")
            .unwrap_err()
            .contains("missing '->'"));
        assert!(RuleSet::parse("-> Docs")
            .unwrap_err()
            .contains("no file pattern"));
        assert!(RuleSet::parse("*.pdf ->")
            .unwrap_err()
            .contains("no destination"));
        assert!(RuleSet::parse("# only comments\n")
            .unwrap_err()
            .contains("no rules"));
        assert!(RuleSet::parse(" \n\t\n").is_err());
    }

    #[test]
    fn rejects_unsafe_destinations() {
        let err = RuleSet::parse("*.pdf -> ../escape").unwrap_err();
        assert!(err.contains("cannot contain '..'"), "{err}");
        let err = RuleSet::parse("*.pdf -> C:\\Windows").unwrap_err();
        assert!(err.contains("relative folder"), "{err}");
        let err = RuleSet::parse("*.pdf -> /etc/cron.d").unwrap_err();
        assert!(err.contains("relative folder"), "{err}");
        let err = RuleSet::parse("*.pdf -> .mailroom/state").unwrap_err();
        assert!(err.contains("reserved"), "{err}");
        let err = RuleSet::parse("*.pdf -> ./.mailroom/state").unwrap_err();
        assert!(err.contains("reserved"), "{err}");
        let err = RuleSet::parse("*.pdf -> ././.MAILROOM").unwrap_err();
        assert!(err.contains("reserved"), "{err}");
        let err = RuleSet::parse("*.pdf -> Docs/{bogus}").unwrap_err();
        assert!(err.contains("unknown placeholder"), "{err}");
        let err = RuleSet::parse("*.pdf -> Docs/{year").unwrap_err();
        assert!(err.contains("closing"), "{err}");
        let err = RuleSet::parse("*.pdf -> Docs}").unwrap_err();
        assert!(err.contains("stray"), "{err}");
        let err = RuleSet::parse("sub/*.pdf -> Docs").unwrap_err();
        assert!(err.contains("file name"), "{err}");
    }

    #[test]
    fn error_messages_carry_line_numbers() {
        let err = RuleSet::parse("*.pdf -> Docs\n\nbad rule here\n").unwrap_err();
        assert!(err.starts_with("line 3:"), "{err}");
    }
}
