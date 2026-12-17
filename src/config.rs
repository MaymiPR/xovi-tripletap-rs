//! The settings in `/home/root/xovi-tripletap/config`. The file keeps the shell-like form the original project uses,
//! so a config written for it keeps working: `NAME=value` lines, `#` comments, single or double quotes, and lists as
//! `NAME=( "one" "two" )`, which may span lines. Nothing in it is run as a script: only the names below are read.

/// What a triple press does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    /// Start xovi, which restarts the interface with the mods.
    Start,
    /// Stop xovi when it is running (the interface comes back without mods), else start it.
    Toggle,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub action: Action,
    /// The longest gap between two presses of one sequence, in milliseconds.
    pub gap_ms: u64,
    /// How many presses make a sequence.
    pub presses: u32,
    /// Shell commands run before and after xovi starts.
    pub pre_start: Vec<String>,
    pub post_start: Vec<String>,
    /// The input device of the power button, when not the board's usual one.
    pub input: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config { action: Action::Start, gap_ms: 2000, presses: 3, pre_start: Vec::new(), post_start: Vec::new(), input: None }
    }
}

/// The config this tool writes when there is none.
pub const DEFAULT: &str = r#"# xovi-tripletap-rs settings. After a change: systemctl restart xovi-tripletap
#
# What a sequence of presses does: "start" starts xovi (the interface restarts with the mods);
# "toggle" stops xovi when it runs, else starts it.
TRIGGER_ACTION="start"

# The longest gap between two presses of one sequence, in seconds (1.5 is fine too).
TIME_THRESHOLD=2

# How many presses make a sequence: 2 for a double press, 3 for a triple press.
REQUIRED_PRESSES=3

# Shell commands run before and after xovi starts, in order; one that fails is logged and the rest still run.
#   PRE_START_COMMANDS=(
#       "/home/root/before.sh"
#   )
PRE_START_COMMANDS=()
POST_START_COMMANDS=()

# The power button's input device; empty means the board's usual one (event1 on reMarkable 1, else event0).
INPUT_DEVICE=""
"#;

/// Reads a config text. Unknown names are ignored; a value that does not parse leaves its default and is reported.
pub fn parse(text: &str) -> (Config, Vec<String>) {
    let mut cfg = Config::default();
    let mut problems = Vec::new();
    for (name, value) in assignments(text) {
        match (name.as_str(), value) {
            ("TRIGGER_ACTION", Value::One(v)) => match v.as_str() {
                "start" => cfg.action = Action::Start,
                "toggle" => cfg.action = Action::Toggle,
                _ => problems.push(format!("TRIGGER_ACTION={v} is neither start nor toggle")),
            },
            ("TIME_THRESHOLD", Value::One(v)) => match v.parse::<f64>() {
                Ok(s) if s > 0.0 && s <= 60.0 => cfg.gap_ms = (s * 1000.0).round() as u64,
                _ => problems.push(format!("TIME_THRESHOLD={v} is not a number of seconds from 0 to 60")),
            },
            ("REQUIRED_PRESSES", Value::One(v)) => match v.parse::<u32>() {
                Ok(n) if (2..=10).contains(&n) => cfg.presses = n,
                _ => problems.push(format!("REQUIRED_PRESSES={v} is not a number from 2 to 10")),
            },
            ("PRE_START_COMMANDS", Value::List(l)) => cfg.pre_start = l,
            ("POST_START_COMMANDS", Value::List(l)) => cfg.post_start = l,
            ("INPUT_DEVICE", Value::One(v)) => cfg.input = if v.is_empty() { None } else { Some(v) },
            ("TRIGGER_ACTION" | "TIME_THRESHOLD" | "REQUIRED_PRESSES" | "INPUT_DEVICE", Value::List(_)) => {
                problems.push(format!("{name} takes one value, not a list"))
            }
            ("PRE_START_COMMANDS" | "POST_START_COMMANDS", Value::One(v)) => {
                if v.is_empty() {
                    if name.starts_with("PRE") { cfg.pre_start.clear() } else { cfg.post_start.clear() }
                } else {
                    problems.push(format!("{name} takes a list: {name}=( \"command\" )"))
                }
            }
            _ => {}
        }
    }
    (cfg, problems)
}

#[derive(Debug, PartialEq)]
enum Value {
    One(String),
    List(Vec<String>),
}

/// The `NAME=value` assignments of a shell-like text, in order.
fn assignments(text: &str) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    loop {
        // the start of a line: blanks, then a comment, a name, or nothing
        while matches!(chars.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            chars.next();
        }
        let Some(&first) = chars.peek() else { break };
        if first == '#' {
            skip_line(&mut chars);
            continue;
        }
        let mut name = String::new();
        while let Some(&c) = chars.peek() {
            if c.is_ascii_alphanumeric() || c == '_' {
                name.push(c);
                chars.next();
            } else {
                break;
            }
        }
        if name.is_empty() || chars.peek() != Some(&'=') {
            skip_line(&mut chars);
            continue;
        }
        chars.next();
        if chars.peek() == Some(&'(') {
            chars.next();
            let mut list = Vec::new();
            loop {
                while matches!(chars.peek(), Some(' ' | '\t' | '\n' | '\r')) {
                    chars.next();
                }
                match chars.peek() {
                    None => break,
                    Some(')') => {
                        chars.next();
                        break;
                    }
                    Some('#') => skip_line(&mut chars),
                    Some(_) => list.push(word(&mut chars, true)),
                }
            }
            skip_line(&mut chars);
            out.push((name, Value::List(list)));
        } else {
            let v = word(&mut chars, false);
            skip_line(&mut chars);
            out.push((name, Value::One(v)));
        }
    }
    out
}

fn skip_line(chars: &mut std::iter::Peekable<std::str::Chars>) {
    for c in chars.by_ref() {
        if c == '\n' {
            break;
        }
    }
}

/// One shell word: quoted parts joined with plain ones, up to a blank (or `)` in a list).
fn word(chars: &mut std::iter::Peekable<std::str::Chars>, in_list: bool) -> String {
    let mut w = String::new();
    while let Some(&c) = chars.peek() {
        match c {
            ' ' | '\t' | '\n' | '\r' => break,
            ')' if in_list => break,
            '#' if w.is_empty() => break,
            '\'' => {
                chars.next();
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    w.push(c);
                }
            }
            '"' => {
                chars.next();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => {
                            if let Some(&n) = chars.peek() {
                                if matches!(n, '"' | '\\' | '$' | '`') {
                                    w.push(n);
                                    chars.next();
                                    continue;
                                }
                            }
                            w.push('\\');
                        }
                        _ => w.push(c),
                    }
                }
            }
            '\\' => {
                chars.next();
                if let Some(n) = chars.next() {
                    w.push(n);
                }
            }
            _ => {
                w.push(c);
                chars.next();
            }
        }
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_config_gives_the_defaults() {
        let (cfg, problems) = parse(DEFAULT);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn reads_a_config_written_for_the_original_project() {
        let text = r#"
ENABLE_VERSION_SWITCHING=false
TRIGGER_ACTION="toggle"
TIME_THRESHOLD=1.5        # seconds between presses
REQUIRED_PRESSES=2      # number of presses
PRE_START_COMMANDS=(
    "/home/root/backup-settings.sh"
    # a comment inside
    "echo 'Starting xovi'"
)
POST_START_COMMANDS=("echo \"done\" >> /home/root/x.log" 'two words')
"#;
        let (cfg, problems) = parse(text);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(cfg.action, Action::Toggle);
        assert_eq!(cfg.gap_ms, 1500);
        assert_eq!(cfg.presses, 2);
        assert_eq!(cfg.pre_start, ["/home/root/backup-settings.sh", "echo 'Starting xovi'"]);
        assert_eq!(cfg.post_start, ["echo \"done\" >> /home/root/x.log", "two words"]);
        assert_eq!(cfg.input, None);
    }

    #[test]
    fn a_bad_value_keeps_its_default_and_is_reported() {
        let (cfg, problems) = parse("TRIGGER_ACTION=explode\nREQUIRED_PRESSES=1\nTIME_THRESHOLD=soon\nINPUT_DEVICE=/dev/input/event3\n");
        assert_eq!(problems.len(), 3);
        assert_eq!(cfg.action, Action::Start);
        assert_eq!(cfg.presses, 3);
        assert_eq!(cfg.gap_ms, 2000);
        assert_eq!(cfg.input.as_deref(), Some("/dev/input/event3"));
    }
}
