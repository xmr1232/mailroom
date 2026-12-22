//! Terminal colors and small formatting helpers.

use std::io::IsTerminal;
use std::sync::OnceLock;

/// Colors stay on only when stdout is a terminal and `NO_COLOR` is not set.
fn color_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED
        .get_or_init(|| std::env::var_os("NO_COLOR").is_none() && std::io::stdout().is_terminal())
}

macro_rules! paint {
    ($name:ident, $code:expr) => {
        pub fn $name(text: impl std::fmt::Display) -> String {
            if color_enabled() {
                format!("\x1b[{}m{}\x1b[0m", $code, text)
            } else {
                text.to_string()
            }
        }
    };
}

paint!(bold, "1");
paint!(dim, "2");
paint!(yellow, "33");
paint!(cyan, "36");
paint!(bold_green, "1;32");
paint!(bold_cyan, "1;36");
paint!(bold_yellow, "1;33");

/// Format a byte count with binary units: `512 B`, `1.5 KiB`, `23.5 MiB`.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// `s` for one item, empty for none, `s` for many.
pub fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_size_uses_binary_units() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1024), "1.0 KiB");
        assert_eq!(human_size(1536), "1.5 KiB");
        assert_eq!(human_size(150 * 1024 * 1024), "150 MiB");
    }
}
