//! Reading the power button and counting its presses, and the checks around a trigger: the board's input device,
//! the OS version, and whether the interface has finished drawing.

/// The power button's key code (`KEY_POWER`) and the event type of keys (`EV_KEY`).
pub const KEY_POWER: u16 = 116;
pub const EV_KEY: u16 = 1;

/// One input event: its time in milliseconds since the epoch, its type, code and value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Event {
    pub ms: u64,
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

/// The size of the kernel's `struct input_event` for this build: a `timeval` of two longs, then two u16 and an i32.
pub const EVENT_SIZE: usize = 2 * std::mem::size_of::<usize>() + 8;

/// Reads one event from its bytes, as the kernel writes them for a program of this word size (little-endian).
pub fn parse_event(b: &[u8]) -> Option<Event> {
    parse_event_as(b, std::mem::size_of::<usize>())
}

fn parse_event_as(b: &[u8], long: usize) -> Option<Event> {
    if b.len() < 2 * long + 8 {
        return None;
    }
    let word = |at: usize| -> u64 {
        let mut v = [0u8; 8];
        v[..long].copy_from_slice(&b[at..at + long]);
        u64::from_le_bytes(v)
    };
    let sec = word(0);
    let usec = word(long);
    let at = 2 * long;
    Some(Event {
        ms: sec.saturating_mul(1000).saturating_add(usec / 1000),
        kind: u16::from_le_bytes([b[at], b[at + 1]]),
        code: u16::from_le_bytes([b[at + 2], b[at + 3]]),
        value: i32::from_le_bytes([b[at + 4], b[at + 5], b[at + 6], b[at + 7]]),
    })
}

/// Counts presses: a press within `gap_ms` of the one before adds to the sequence, a later one starts a new one, and
/// the press that completes a sequence triggers and starts over.
#[derive(Debug)]
pub struct Presses {
    gap_ms: u64,
    needed: u32,
    count: u32,
    last: Option<u64>,
}

impl Presses {
    pub fn new(gap_ms: u64, needed: u32) -> Self {
        Presses { gap_ms, needed, count: 0, last: None }
    }

    /// Feeds one event; true when it completes a sequence. Only presses of the power button count (not releases or
    /// repeats); the event's own time is used, which keeps counting while the tablet sleeps between two presses.
    pub fn feed(&mut self, e: &Event) -> bool {
        if e.kind != EV_KEY || e.code != KEY_POWER || e.value != 1 {
            return false;
        }
        self.count = match self.last {
            Some(last) if e.ms >= last && e.ms - last <= self.gap_ms => self.count + 1,
            _ => 1,
        };
        self.last = Some(e.ms);
        if self.count >= self.needed {
            self.count = 0;
            self.last = None;
            return true;
        }
        false
    }
}

/// The power button's device for a board (`/proc/device-tree/model`): the reMarkable 1 has it on event1.
pub fn input_for(model: &str) -> &'static str {
    if model.contains("reMarkable 1.0") {
        "/dev/input/event1"
    } else {
        "/dev/input/event0"
    }
}

/// The OS version from `/usr/share/remarkable/update.conf` (`RELEASE_VERSION=`) or `/etc/os-release`
/// (`IMG_VERSION=`).
pub fn os_version(update_conf: &str, os_release: &str) -> Option<String> {
    let find = |text: &str, key: &str| {
        text.lines().find_map(|l| l.trim().strip_prefix(key).map(|v| v.trim_matches(|c| c == '"' || c == '\'').to_string()))
    };
    find(update_conf, "RELEASE_VERSION=").or_else(|| find(os_release, "IMG_VERSION=")).filter(|v| !v.is_empty())
}

/// Whether dotted version `v` is at least `min`, comparing the digits of each part.
pub fn at_least(v: &str, min: &str) -> bool {
    let parts = |s: &str| -> Vec<u64> {
        s.split('.').map(|p| p.chars().filter(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0)).collect()
    };
    let (a, b) = (parts(v), parts(min));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    true
}

/// From 3.28 on the interface can crash when it is stopped while it is drawing, so a trigger waits for it to be idle
/// first; an unknown version waits too.
pub fn waits_for_idle(version: Option<&str>) -> bool {
    version.map(|v| at_least(v, "3.28")).unwrap_or(true)
}

/// A thread's CPU time (user plus system ticks) and whether it is running, from its `stat` line.
pub fn thread_activity(stat: &str) -> Option<(u64, bool)> {
    // the name in parentheses can hold spaces; the fields after its closing parenthesis start with the state
    let rest = &stat[stat.rfind(')')? + 1..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    let state = *f.first()?;
    let utime: u64 = f.get(11)?.parse().ok()?;
    let stime: u64 = f.get(12)?.parse().ok()?;
    Some((utime + stime, state == "R"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(ms: u64) -> Event {
        Event { ms, kind: EV_KEY, code: KEY_POWER, value: 1 }
    }

    #[test]
    fn three_presses_within_the_gap_trigger_once() {
        let mut p = Presses::new(2000, 3);
        assert!(!p.feed(&press(0)));
        assert!(!p.feed(&Event { value: 0, ..press(100) }), "a release does not count");
        assert!(!p.feed(&Event { code: 115, ..press(200) }), "another key does not count");
        assert!(!p.feed(&press(1500)));
        assert!(p.feed(&press(3400)));
        // the sequence starts over
        assert!(!p.feed(&press(3500)));
        assert!(!p.feed(&press(3600)));
        assert!(p.feed(&press(3700)));
    }

    #[test]
    fn a_gap_too_long_starts_a_new_sequence() {
        let mut p = Presses::new(2000, 3);
        assert!(!p.feed(&press(0)));
        assert!(!p.feed(&press(1000)));
        assert!(!p.feed(&press(3001)), "3001 is 2001 after the last press");
        assert!(!p.feed(&press(4000)));
        assert!(p.feed(&press(5000)));
        // a clock that goes back starts over too
        let mut q = Presses::new(2000, 2);
        assert!(!q.feed(&press(10_000)));
        assert!(!q.feed(&press(9_000)));
        assert!(q.feed(&press(9_500)));
    }

    #[test]
    fn reads_events_of_both_word_sizes() {
        // 64-bit: sec 5, usec 250000, EV_KEY, KEY_POWER, value 1
        let mut b = Vec::new();
        b.extend(5u64.to_le_bytes());
        b.extend(250_000u64.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(116u16.to_le_bytes());
        b.extend(1i32.to_le_bytes());
        assert_eq!(parse_event_as(&b, 8), Some(Event { ms: 5250, kind: 1, code: 116, value: 1 }));
        let mut s = Vec::new();
        s.extend(7u32.to_le_bytes());
        s.extend(1000u32.to_le_bytes());
        s.extend(1u16.to_le_bytes());
        s.extend(116u16.to_le_bytes());
        s.extend(0i32.to_le_bytes());
        assert_eq!(parse_event_as(&s, 4), Some(Event { ms: 7001, kind: 1, code: 116, value: 0 }));
        assert_eq!(parse_event_as(&s[..15], 4), None);
        assert_eq!(EVENT_SIZE, if cfg!(target_pointer_width = "64") { 24 } else { 16 });
    }

    #[test]
    fn boards_versions_and_threads() {
        assert_eq!(input_for("reMarkable 1.0\0"), "/dev/input/event1");
        assert_eq!(input_for("reMarkable Chiappa"), "/dev/input/event0");
        assert_eq!(os_version("[General]\nRELEASE_VERSION=3.29.1.0\n", ""), Some("3.29.1.0".into()));
        assert_eq!(os_version("", "ID=codex\nIMG_VERSION=\"3.27.0.4\"\n"), Some("3.27.0.4".into()));
        assert_eq!(os_version("", ""), None);
        assert!(waits_for_idle(Some("3.29.1.0")) && waits_for_idle(Some("3.28")) && waits_for_idle(None));
        assert!(!waits_for_idle(Some("3.27.9")) && !waits_for_idle(Some("2.15")));
        assert!(at_least("10.0", "3.28") && !at_least("3.2", "3.28") && at_least("3.28.0.1", "3.28"));
        let stat = "1234 (QSGRender thread) S 1 1234 1234 0 -1 4194560 100 0 0 0 250 31 0 0 20 0 9 0 100 0 0";
        assert_eq!(thread_activity(stat), Some((281, false)));
        assert_eq!(thread_activity("9 (x) R 1 2 3 4 5 6 7 8 9 10 1 2"), Some((3, true)));
        assert_eq!(thread_activity("garbage"), None);
    }
}
