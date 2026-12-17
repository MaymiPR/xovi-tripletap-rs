//! Installing, repairing and removing the service, and the service itself.

use crate::persist::Op;

/// Where everything lives on the tablet. The directory, the unit's name and `version.txt` are the original project's,
/// so this tool replaces it in place and a tool that looks for it finds this one.
pub const DIR: &str = "/home/root/xovi-tripletap";
pub const BIN: &str = "/home/root/xovi-tripletap/xovi-tripletap";
pub const CONFIG: &str = "/home/root/xovi-tripletap/config";
pub const CONFIG_DEFAULT: &str = "/home/root/xovi-tripletap/config.default";
pub const VERSION_FILE: &str = "/home/root/xovi-tripletap/version.txt";
pub const UNIT_NAME: &str = "xovi-tripletap.service";
pub const UNIT: &str = "/etc/systemd/system/xovi-tripletap.service";
pub const WANTS: &str = "/etc/systemd/system/multi-user.target.wants/xovi-tripletap.service";
pub const XOVI_START: &str = "/home/root/xovi/start";
pub const XOVI_STOCK: &str = "/home/root/xovi/stock";

/// The service. `RequiresMountsFor` waits for the home partition, which holds the binary.
pub const UNIT_TEXT: &str = "\
[Unit]
Description=Start xovi with a triple press of the power button (xovi-tripletap-rs)
RequiresMountsFor=/home/root

[Service]
Type=simple
ExecStart=/home/root/xovi-tripletap/xovi-tripletap run
Restart=always
RestartSec=5

[Install]
WantedBy=multi-user.target
";

/// The system files the service needs: its unit and the link that enables it.
pub fn installed_ops() -> Vec<Op<'static>> {
    vec![
        Op::Put { path: UNIT, data: UNIT_TEXT.as_bytes().to_vec(), mode: 0o644 },
        Op::Link { path: WANTS, target: UNIT },
    ]
}

/// The same files gone.
pub fn removed_ops() -> Vec<Op<'static>> {
    vec![Op::Remove { path: WANTS }, Op::Remove { path: UNIT }]
}

/// The status line from what was found.
pub fn status_line(installed: bool, lasting: bool, running: bool, enabled: bool, active: bool) -> String {
    let yn = |b: bool| if b { "yes" } else { "no" };
    let unit = match (lasting, running) {
        (true, true) => "yes",
        (false, true) => "until-restart",
        (true, false) => "after-restart",
        (false, false) => "no",
    };
    let repair = installed && !(lasting && running);
    format!(
        "xovi-tripletap-rs version={} installed={} unit={unit} enabled={} active={} repair={}",
        env!("CARGO_PKG_VERSION"),
        yn(installed),
        yn(enabled),
        yn(active),
        if repair { "needed" } else { "no" }
    )
}

#[cfg(target_os = "linux")]
pub use linux::{install, run, status, uninstall};

#[cfg(not(target_os = "linux"))]
mod elsewhere {
    pub fn tablet_only() -> Result<(), String> {
        Err("this command runs on the tablet (Linux) only".into())
    }
    pub fn run() -> Result<(), String> {
        tablet_only()
    }
    pub fn install(_: bool, _: bool) -> Result<(), String> {
        tablet_only()
    }
    pub fn uninstall(_: bool) -> Result<(), String> {
        tablet_only()
    }
    pub fn status() -> Result<(), String> {
        tablet_only()
    }
}
#[cfg(not(target_os = "linux"))]
pub use elsewhere::{install, run, status, uninstall};

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::config::{self, Action, Config};
    use crate::persist;
    use crate::watch::{self, Presses, EVENT_SIZE};
    use std::fs;
    use std::io::Read;
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    fn systemctl(args: &[&str]) -> Result<(), String> {
        let st = Command::new("systemctl").args(args).status().map_err(|e| format!("systemctl: {e}"))?;
        if st.success() {
            Ok(())
        } else {
            Err(format!("systemctl {} failed ({st})", args.join(" ")))
        }
    }

    fn quiet(args: &[&str]) -> bool {
        Command::new("systemctl").args(args).output().map(|o| o.status.success()).unwrap_or(false)
    }

    fn report(what: &str, dry: bool, out: &persist::Outcome) {
        let verb = if dry { "would change" } else { "changed" };
        for p in &out.lasting {
            println!("{what}: {verb} {p} (lasting)");
        }
        for p in &out.running {
            if !out.lasting.contains(p) {
                println!("{what}: {verb} {p} (until the next restart)");
            }
        }
        if !out.changed() {
            println!("{what}: the system files are already in place");
        }
    }

    /// Writes a file in the home partition through a temporary file, so a reader never sees half of it.
    fn write_home(path: &str, data: &[u8], mode: u32, dry: bool) -> Result<(), String> {
        let changed = persist::apply(Path::new("/"), &[persist::Op::Put { path, data: data.to_vec(), mode }], !dry)
            .map_err(|e| format!("{path}: {e}"))?;
        if !changed.is_empty() {
            println!("{}: {path}", if dry { "would write" } else { "wrote" });
        }
        Ok(())
    }

    pub fn install(dry: bool, repair: bool) -> Result<(), String> {
        if repair {
            if !Path::new(BIN).exists() {
                return Err(format!("{BIN} is not there: install first"));
            }
        } else {
            let me = std::env::current_exe().map_err(|e| format!("this binary: {e}"))?;
            let same = fs::canonicalize(&me).ok() == fs::canonicalize(BIN).ok();
            if !same {
                let data = fs::read(&me).map_err(|e| format!("{}: {e}", me.display()))?;
                write_home(BIN, &data, 0o755, dry)?;
            }
            write_home(CONFIG_DEFAULT, config::DEFAULT.as_bytes(), 0o644, dry)?;
            if !Path::new(CONFIG).exists() {
                write_home(CONFIG, config::DEFAULT.as_bytes(), 0o644, dry)?;
            }
            write_home(VERSION_FILE, format!("{}\n", env!("CARGO_PKG_VERSION")).as_bytes(), 0o644, dry)?;
        }
        let out = persist::change(&installed_ops(), !dry).map_err(|e| format!("the system files: {e}"))?;
        report(if repair { "repair" } else { "install" }, dry, &out);
        if dry {
            println!("would run: systemctl daemon-reload; systemctl restart {UNIT_NAME}");
            return Ok(());
        }
        systemctl(&["daemon-reload"])?;
        systemctl(&["restart", UNIT_NAME])?;
        println!("xovi-tripletap {} is running; the interface was not restarted", env!("CARGO_PKG_VERSION"));
        Ok(())
    }

    pub fn uninstall(dry: bool) -> Result<(), String> {
        if dry {
            println!("would run: systemctl stop {UNIT_NAME}");
        } else {
            let _ = Command::new("systemctl").args(["stop", UNIT_NAME]).status();
        }
        let out = persist::change(&removed_ops(), !dry).map_err(|e| format!("the system files: {e}"))?;
        report("uninstall", dry, &out);
        if dry {
            println!("would run: systemctl daemon-reload");
            if Path::new(DIR).exists() {
                println!("would remove: {DIR}");
            }
            return Ok(());
        }
        systemctl(&["daemon-reload"])?;
        if Path::new(DIR).exists() {
            fs::remove_dir_all(DIR).map_err(|e| format!("{DIR}: {e}"))?;
            println!("removed: {DIR}");
        }
        Ok(())
    }

    pub fn status() -> Result<(), String> {
        let out = persist::change(&installed_ops(), false).map_err(|e| format!("the system files: {e}"))?;
        let lasting = out.lasting.is_empty();
        let running = out.running.is_empty();
        let enabled = quiet(&["is-enabled", "--quiet", UNIT_NAME]);
        let active = quiet(&["is-active", "--quiet", UNIT_NAME]);
        println!("{}", status_line(Path::new(BIN).exists(), lasting, running, enabled, active));
        Ok(())
    }

    fn now_ms() -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
    }

    pub fn run() -> Result<(), String> {
        let cfg = match fs::read_to_string(CONFIG) {
            Ok(text) => {
                let (cfg, problems) = config::parse(&text);
                for p in problems {
                    println!("config: {p}; the default is used");
                }
                cfg
            }
            Err(_) => {
                println!("config: {CONFIG} is not there; the defaults are used");
                Config::default()
            }
        };
        let model = fs::read_to_string("/proc/device-tree/model").unwrap_or_default();
        let input = cfg.input.clone().unwrap_or_else(|| watch::input_for(&model).to_string());
        let mut dev = fs::File::open(&input).map_err(|e| format!("{input}: {e}"))?;
        println!(
            "watching {input}: {} presses within {} ms of each other {}",
            cfg.presses,
            cfg.gap_ms,
            if cfg.action == Action::Toggle { "toggle xovi" } else { "start xovi" }
        );
        let mut presses = Presses::new(cfg.gap_ms, cfg.presses);
        let mut ignore_before = 0u64;
        let mut buf = vec![0u8; EVENT_SIZE * 64];
        loop {
            let n = dev.read(&mut buf).map_err(|e| format!("{input}: {e}"))?;
            if n == 0 {
                return Err(format!("{input} closed"));
            }
            for chunk in buf[..n].chunks_exact(EVENT_SIZE) {
                let Some(e) = watch::parse_event(chunk) else { continue };
                // presses made while the last trigger ran are not the start of a new sequence
                if e.ms < ignore_before {
                    continue;
                }
                if presses.feed(&e) {
                    trigger(&cfg);
                    ignore_before = now_ms();
                }
            }
        }
    }

    fn sh(cmd: &str, what: &str) {
        println!("{what}: {cmd}");
        match Command::new("/bin/sh").args(["-c", cmd]).status() {
            Ok(s) if s.success() => {}
            Ok(s) => println!("{what} failed ({s}); going on"),
            Err(e) => println!("{what} could not run: {e}; going on"),
        }
    }

    fn xovi_running() -> bool {
        Command::new("systemctl")
            .args(["show", "xochitl.service", "--property=Environment"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("LD_PRELOAD=/home/root/xovi/xovi.so"))
            .unwrap_or(false)
    }

    fn trigger(cfg: &Config) {
        println!("the button sequence: running the action");
        let version = watch::os_version(
            &fs::read_to_string("/usr/share/remarkable/update.conf").unwrap_or_default(),
            &fs::read_to_string("/etc/os-release").unwrap_or_default(),
        );
        if watch::waits_for_idle(version.as_deref()) {
            wait_for_idle(Duration::from_millis(300), Duration::from_secs(6));
        }
        if cfg.action == Action::Toggle && xovi_running() {
            println!("xovi runs: stopping it");
            sh(XOVI_STOCK, "stock");
            return;
        }
        for c in &cfg.pre_start {
            sh(c, "before start");
        }
        if !Path::new(XOVI_START).exists() {
            println!("{XOVI_START} is not there: is xovi installed?");
            return;
        }
        sh(XOVI_START, "start");
        for c in &cfg.post_start {
            sh(c, "after start");
        }
    }

    fn xochitl_pid() -> Option<u32> {
        fs::read_dir("/proc").ok()?.flatten().find_map(|d| {
            let pid: u32 = d.file_name().to_str()?.parse().ok()?;
            let comm = fs::read_to_string(d.path().join("comm")).ok()?;
            (comm.trim() == "xochitl").then_some(pid)
        })
    }

    /// The interface's CPU time and whether one of its threads runs.
    fn activity(pid: u32) -> Option<(u64, bool)> {
        let mut total = 0;
        let mut running = false;
        for t in fs::read_dir(format!("/proc/{pid}/task")).ok()?.flatten() {
            if let Some((ticks, r)) = fs::read_to_string(t.path().join("stat")).ok().and_then(|s| watch::thread_activity(&s)) {
                total += ticks;
                running |= r;
            }
        }
        Some((total, running))
    }

    /// Waits until the interface used no CPU for `quiet`, or `limit` passed.
    fn wait_for_idle(quiet: Duration, limit: Duration) {
        let Some(pid) = xochitl_pid() else { return };
        let start = Instant::now();
        let mut last = activity(pid);
        let mut since = Instant::now();
        while start.elapsed() < limit {
            std::thread::sleep(Duration::from_millis(50));
            let now = activity(pid);
            if now.is_none() || now != last || now.map(|a| a.1).unwrap_or(false) {
                since = Instant::now();
            }
            last = now;
            if since.elapsed() >= quiet {
                println!("the interface is idle after {} ms", start.elapsed().as_millis());
                return;
            }
        }
        println!("the interface is still busy after {} ms; going on", limit.as_millis());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_runs_the_installed_binary_and_is_enabled_by_its_link() {
        assert!(UNIT_TEXT.contains(&format!("ExecStart={BIN} run")));
        assert!(UNIT_TEXT.contains("WantedBy=multi-user.target") && WANTS.contains("multi-user.target.wants"));
        let ops = installed_ops();
        assert_eq!(ops.iter().map(|o| o.path()).collect::<Vec<_>>(), [UNIT, WANTS]);
        assert_eq!(removed_ops().iter().map(|o| o.path()).collect::<Vec<_>>(), [WANTS, UNIT]);
        assert!(BIN.starts_with(DIR) && CONFIG.starts_with(DIR) && VERSION_FILE.starts_with(DIR));
    }

    #[test]
    fn the_status_line_says_when_a_repair_is_needed() {
        let ok = status_line(true, true, true, true, true);
        assert!(ok.contains("installed=yes unit=yes enabled=yes active=yes repair=no"), "{ok}");
        // after an OS update the home partition still has the binary, the system has no unit
        let after_update = status_line(true, false, false, false, false);
        assert!(after_update.contains("unit=no") && after_update.ends_with("repair=needed"));
        assert!(status_line(true, false, true, true, true).contains("unit=until-restart"));
        assert!(status_line(false, false, false, false, false).ends_with("repair=no"));
    }
}
