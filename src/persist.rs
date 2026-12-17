//! Changes to the tablet's system files, made so that they last and take effect at once, without unmounting `/etc`
//! for everyone.
//!
//! On the Paper Pro family the root partition is read-only and `/etc` is an overlay whose upper layer lives in memory,
//! with more mounts on top of it (xovi's drop-in for the interface is a tmpfs on
//! `/etc/systemd/system/xochitl.service.d`). A change written through the overlay is gone after a restart; the usual
//! way around it, `umount -R /etc`, takes xovi's drop-in away from the running system as well. Here the lasting copy
//! is written from a thread that has its own private mount namespace: the mounts on `/etc` are detached there only,
//! so the thread sees the root partition's own `/etc`, and the partition is made writable for as long as it takes.
//! The same change is then written through the overlay, so that the running system sees it at once. Everyone else's
//! mounts are left as they are.
//!
//! On reMarkable 1 and 2 `/etc` is part of a writable root partition, and one write is enough.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A change to one file, given by its absolute path on the tablet.
pub enum Op<'a> {
    /// The file holds exactly these bytes, with this mode.
    Put { path: &'a str, data: Vec<u8>, mode: u32 },
    /// The path is a symbolic link to this target.
    Link { path: &'a str, target: &'a str },
    /// The path does not exist.
    Remove { path: &'a str },
    /// The file holds what `edit` makes of its current text (an empty text for a missing file); a result that is
    /// empty while the file is missing leaves it missing.
    Edit { path: &'a str, edit: Box<dyn Fn(&str) -> String + Send + Sync + 'a> },
}

impl Op<'_> {
    pub fn path(&self) -> &str {
        match self {
            Op::Put { path, .. } | Op::Link { path, .. } | Op::Remove { path } | Op::Edit { path, .. } => path,
        }
    }
}

/// `path` (absolute) under `root`.
pub fn under(root: &Path, path: &str) -> PathBuf {
    root.join(path.trim_start_matches('/'))
}

/// Applies `ops` to the tree at `root`, or only says what would change when `write` is false. Returns the paths that
/// change (or would), in order. An op that already holds changes nothing.
pub fn apply(root: &Path, ops: &[Op], write: bool) -> io::Result<Vec<String>> {
    let mut changed = Vec::new();
    for op in ops {
        let at = under(root, op.path());
        let differs = match op {
            Op::Put { data, mode, .. } => put(&at, data, *mode, write)?,
            Op::Link { target, .. } => link(&at, target, write)?,
            Op::Remove { .. } => remove(&at, write)?,
            Op::Edit { edit, .. } => {
                let old = match fs::read(&at) {
                    Ok(b) => Some(String::from_utf8_lossy(&b).into_owned()),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                    Err(e) => return Err(e),
                };
                let new = edit(old.as_deref().unwrap_or(""));
                match old {
                    None if new.is_empty() => false,
                    Some(ref o) if *o == new => false,
                    _ => {
                        let mode = mode_of(&at).unwrap_or(0o644);
                        put(&at, new.as_bytes(), mode, write)?
                    }
                }
            }
        };
        if differs {
            changed.push(op.path().to_string());
        }
    }
    Ok(changed)
}

fn put(at: &Path, data: &[u8], mode: u32, write: bool) -> io::Result<bool> {
    let same = fs::symlink_metadata(at).map(|m| m.is_file()).unwrap_or(false)
        && fs::read(at).map(|b| b == data).unwrap_or(false)
        && mode_of(at).map(|m| m == mode).unwrap_or(true);
    if same {
        return Ok(false);
    }
    if write {
        if let Some(dir) = at.parent() {
            fs::create_dir_all(dir)?;
        }
        let name = at.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let tmp = at.with_file_name(format!(".{name}.new"));
        fs::write(&tmp, data)?;
        set_mode(&tmp, mode)?;
        // a link or a directory in the way is replaced; rename alone would refuse a directory
        if fs::symlink_metadata(at).map(|m| m.is_dir()).unwrap_or(false) {
            fs::remove_dir_all(at)?;
        }
        fs::rename(&tmp, at)?;
    }
    Ok(true)
}

fn link(at: &Path, target: &str, write: bool) -> io::Result<bool> {
    if fs::read_link(at).map(|t| t == Path::new(target)).unwrap_or(false) {
        return Ok(false);
    }
    if write {
        if let Some(dir) = at.parent() {
            fs::create_dir_all(dir)?;
        }
        if fs::symlink_metadata(at).is_ok() {
            fs::remove_file(at)?;
        }
        symlink(target, at)?;
    }
    Ok(true)
}

fn remove(at: &Path, write: bool) -> io::Result<bool> {
    if fs::symlink_metadata(at).is_err() {
        return Ok(false);
    }
    if write {
        fs::remove_file(at)?;
    }
    Ok(true)
}

#[cfg(unix)]
fn mode_of(at: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(at).ok().map(|m| m.permissions().mode() & 0o7777)
}
#[cfg(not(unix))]
fn mode_of(_: &Path) -> Option<u32> {
    None
}
#[cfg(unix)]
fn set_mode(at: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(at, fs::Permissions::from_mode(mode))
}
#[cfg(not(unix))]
fn set_mode(_: &Path, _: u32) -> io::Result<()> {
    Ok(())
}
#[cfg(unix)]
fn symlink(target: &str, at: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}
#[cfg(not(unix))]
fn symlink(_: &str, _: &Path) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "symbolic links are made on the tablet only"))
}

/// One line of `/proc/.../mountinfo`: the mount point and whether this mount is read-only.
#[derive(Debug, PartialEq)]
pub struct Mount {
    pub point: String,
    pub read_only: bool,
}

/// The mounts of a mountinfo text, in order.
pub fn mounts(info: &str) -> Vec<Mount> {
    info.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(' ').collect();
            let point = unescape(f.get(4)?);
            let read_only = f.get(5)?.split(',').any(|o| o == "ro");
            Some(Mount { point, read_only })
        })
        .collect()
}

/// mountinfo writes space, tab, newline and backslash as octal escapes.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The mount points at or under `/etc`, deepest first: the ones a private view detaches.
pub fn over_etc(mounts: &[Mount]) -> Vec<String> {
    let mut points: Vec<String> =
        mounts.iter().filter(|m| m.point == "/etc" || m.point.starts_with("/etc/")).map(|m| m.point.clone()).collect();
    points.sort_by(|a, b| b.len().cmp(&a.len()).then(b.cmp(a)));
    points.dedup();
    points
}

/// Whether the root mount is read-only: the last mount of `/` wins.
pub fn root_read_only(mounts: &[Mount]) -> bool {
    mounts.iter().rev().find(|m| m.point == "/").map(|m| m.read_only).unwrap_or(false)
}

/// Whether a lasting change needs the private view: something is mounted on `/etc`, or the root is read-only.
pub fn needs_private_view(mounts: &[Mount]) -> bool {
    !over_etc(mounts).is_empty() || root_read_only(mounts)
}

/// Whether a path lives under `/etc`, where the running system reads its own (overlay) copy.
pub fn in_etc(path: &str) -> bool {
    path == "/etc" || path.starts_with("/etc/")
}

/// What a change did, or would do: the paths that change lastingly, and those that change in the running system.
#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    pub lasting: Vec<String>,
    pub running: Vec<String>,
}

impl Outcome {
    pub fn changed(&self) -> bool {
        !self.lasting.is_empty() || !self.running.is_empty()
    }
}

/// Makes `ops` hold on the tablet, lastingly and in the running system (or says what would change, when `write` is
/// false).
#[cfg(target_os = "linux")]
pub fn change(ops: &[Op], write: bool) -> io::Result<Outcome> {
    let info = fs::read_to_string("/proc/self/mountinfo")?;
    if !needs_private_view(&mounts(&info)) {
        let changed = apply(Path::new("/"), ops, write)?;
        return Ok(Outcome { lasting: changed.clone(), running: changed });
    }
    let lasting = private::in_private_view(write, || apply(Path::new("/"), ops, write))??;
    // the running system reads /etc through its overlay; elsewhere (/usr, /home) it reads the same files
    let etc: Vec<&Op> = ops.iter().filter(|op| in_etc(op.path())).collect();
    let mut running = Vec::new();
    for op in etc {
        running.extend(apply(Path::new("/"), std::slice::from_ref(op), write)?);
    }
    for path in &lasting {
        if !in_etc(path) && !running.contains(path) {
            running.push(path.clone());
        }
    }
    Ok(Outcome { lasting, running })
}

#[cfg(target_os = "linux")]
mod private {
    use super::{mounts, over_etc, root_read_only};
    use std::ffi::CString;
    use std::io;
    use std::ptr;

    fn check(rc: libc::c_int, what: &str) -> io::Result<()> {
        if rc == 0 {
            Ok(())
        } else {
            let e = io::Error::last_os_error();
            Err(io::Error::new(e.kind(), format!("{what}: {e}")))
        }
    }

    fn c(s: &str) -> CString {
        CString::new(s).expect("a path without NUL")
    }

    /// Runs `f` on a thread of its own, in a private mount namespace where nothing is mounted on `/etc` and, when
    /// `writable`, the root partition is writable; the partition is read-only again afterwards when it was before.
    pub fn in_private_view<R: Send>(writable: bool, f: impl FnOnce() -> R + Send) -> io::Result<R> {
        std::thread::scope(|s| s.spawn(move || -> io::Result<R> { inside(writable, f) }).join())
            .map_err(|_| io::Error::other("the private view's thread panicked"))?
    }

    fn inside<R>(writable: bool, f: impl FnOnce() -> R) -> io::Result<R> {
        // SAFETY: plain system calls on this thread with valid C strings; the namespace ends with the thread
        unsafe {
            check(libc::unshare(libc::CLONE_NEWNS | libc::CLONE_FS), "unshare the mount namespace")?;
            let root = c("/");
            check(
                libc::mount(ptr::null(), root.as_ptr(), ptr::null(), libc::MS_REC | libc::MS_PRIVATE, ptr::null()),
                "make the private view's mounts private",
            )?;
            // a mount can hide another at the same point, so this goes on until none is left
            for _ in 0..16 {
                let info = std::fs::read_to_string("/proc/thread-self/mountinfo")?;
                let points = over_etc(&mounts(&info));
                if points.is_empty() {
                    break;
                }
                for p in points {
                    let cp = c(&p);
                    check(libc::umount2(cp.as_ptr(), libc::MNT_DETACH), &format!("detach {p} in the private view"))?;
                }
            }
            let info = std::fs::read_to_string("/proc/thread-self/mountinfo")?;
            let was_read_only = root_read_only(&mounts(&info));
            if writable && was_read_only {
                check(
                    libc::mount(ptr::null(), root.as_ptr(), ptr::null(), libc::MS_REMOUNT, ptr::null()),
                    "make the root partition writable",
                )?;
            }
            let out = f();
            if writable && was_read_only {
                libc::sync();
                if let Err(e) = check(
                    libc::mount(ptr::null(), root.as_ptr(), ptr::null(), libc::MS_REMOUNT | libc::MS_RDONLY, ptr::null()),
                    "make the root partition read-only again",
                ) {
                    eprintln!("warning: {e}; it is read-only again after the next restart");
                }
            }
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRO: &str = "\
22 1 179:2 / / ro,relatime shared:1 - ext4 /dev/root ro
30 22 0:25 / /var/volatile rw,relatime shared:9 - tmpfs tmpfs rw
31 22 0:26 / /etc rw,relatime shared:10 - overlay overlay rw,lowerdir=/etc,upperdir=/var/volatile/etc
40 31 254:1 /root/.ssh /etc/dropbear rw,relatime shared:20 - ext4 /dev/mapper/home rw
41 31 0:40 / /etc/systemd/system/xochitl.service.d rw,relatime shared:21 - tmpfs tmpfs rw
42 22 254:1 / /home rw,relatime shared:22 - ext4 /dev/mapper/home rw
43 22 0:41 / /my\\040dir rw,relatime - tmpfs tmpfs rw
";
    const RM2: &str = "\
17 1 179:2 / / rw,relatime shared:1 - ext4 /dev/root rw
18 17 179:4 / /home rw,relatime shared:2 - ext4 /dev/mmcblk2p4 rw
";

    #[test]
    fn reads_the_mounts_of_a_paper_pro_and_of_a_remarkable_2() {
        let pro = mounts(PRO);
        assert!(root_read_only(&pro));
        assert_eq!(over_etc(&pro), ["/etc/systemd/system/xochitl.service.d", "/etc/dropbear", "/etc"]);
        assert!(needs_private_view(&pro));
        assert_eq!(pro.last().unwrap().point, "/my dir");
        let rm2 = mounts(RM2);
        assert!(!root_read_only(&rm2) && over_etc(&rm2).is_empty() && !needs_private_view(&rm2));
        assert!(in_etc("/etc/hosts") && in_etc("/etc") && !in_etc("/etcetera") && !in_etc("/usr/local/x"));
    }

    fn tree() -> (PathBuf, impl Drop) {
        struct Gone(PathBuf);
        impl Drop for Gone {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("persist-test-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        (dir.clone(), Gone(dir))
    }

    #[test]
    fn applies_each_kind_of_change_once_and_says_what_changed() {
        let (root, _gone) = tree();
        let ops = vec![
            Op::Put { path: "/etc/systemd/system/a.service", data: b"[Unit]\n".to_vec(), mode: 0o644 },
            Op::Edit { path: "/etc/hosts", edit: Box::new(|old: &str| format!("{old}127.0.0.1 x\n")) },
            Op::Remove { path: "/etc/gone" },
        ];
        fs::create_dir_all(root.join("etc")).unwrap();
        fs::write(root.join("etc/hosts"), "127.0.0.1 localhost\n").unwrap();
        fs::write(root.join("etc/gone"), "x").unwrap();
        // a dry run changes nothing and says everything would change
        assert_eq!(apply(&root, &ops, false).unwrap(), ["/etc/systemd/system/a.service", "/etc/hosts", "/etc/gone"]);
        assert!(root.join("etc/gone").exists());
        assert_eq!(apply(&root, &ops, true).unwrap().len(), 3);
        assert_eq!(fs::read_to_string(root.join("etc/hosts")).unwrap(), "127.0.0.1 localhost\n127.0.0.1 x\n");
        assert!(!root.join("etc/gone").exists());
        // an edit that is not idempotent still changes; the put and remove hold
        let again = apply(&root, &ops[..1], true).unwrap();
        assert!(again.is_empty());
        assert!(apply(&root, &[Op::Remove { path: "/etc/gone" }], true).unwrap().is_empty());
        // an edit to nothing of a missing file leaves it missing
        let none = [Op::Edit { path: "/etc/none", edit: Box::new(|_: &str| String::new()) }];
        assert!(apply(&root, &none, true).unwrap().is_empty() && !root.join("etc/none").exists());
    }

    #[cfg(unix)]
    #[test]
    fn links_and_modes_hold() {
        let (root, _gone) = tree();
        let ops = vec![
            Op::Link { path: "/etc/x.wants/a.service", target: "/etc/a.service" },
            Op::Put { path: "/bin/tool", data: b"#!/bin/sh\n".to_vec(), mode: 0o755 },
        ];
        assert_eq!(apply(&root, &ops, true).unwrap().len(), 2);
        assert_eq!(fs::read_link(root.join("etc/x.wants/a.service")).unwrap(), Path::new("/etc/a.service"));
        assert!(apply(&root, &ops, true).unwrap().is_empty());
        let other = [Op::Put { path: "/bin/tool", data: b"#!/bin/sh\n".to_vec(), mode: 0o700 }];
        assert_eq!(apply(&root, &other, true).unwrap(), ["/bin/tool"]);
    }
}
