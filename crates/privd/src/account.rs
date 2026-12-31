//! The system user of the server.
//!
//! Without administrator rights the server simply runs as its owner. With them
//! that would be too open: every other program of the owner could take the key
//! of the server, or the socket of the helper, and be root. So the server then
//! gets a system user of its own. Its process still opens files as the owner
//! (the effective user), but it is not the owner's (the real user): no other
//! program can look into it or steer it. Its data lies where only the group of
//! that system user gets in.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

/// Name of the system user and of its group.
pub const NAME: &str = "cortex-server";
/// Belongs to root, so nobody can put another folder in place of these.
pub const PLACE: &str = "/var/lib/cortex-server";
/// Only for the server: its lists, keys and the shared projects.
pub const DATA: &str = "/var/lib/cortex-server/data";
/// What commands of others work in. They run as the owner.
pub const WORK: &str = "/var/lib/cortex-server/work";
/// Id of the owner.
pub const OWNER: &str = "/var/lib/cortex-server/owner";
pub const SERVICE: &str = "cortex-server.service";

/// The owner, if the server of this computer has a system user.
pub fn owner() -> Option<u32> {
    std::fs::read_to_string(OWNER).ok()?.trim().parse().ok()
}

/// Whether this process has the identity of such a server.
pub fn is_apart() -> bool {
    rustix::process::getuid() != rustix::process::geteuid()
}

fn said(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program).args(args).output();
    let out = out.with_context(|| format!("{program} is missing"))?;
    if !out.status.success() {
        bail!("{program}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn number(program: &str, args: &[&str]) -> Result<u32> {
    let text = said(program, args)?;
    text.parse().with_context(|| format!("{program}: {text}"))
}

/// Name and home folder of a user.
pub fn entry(user: u32) -> Result<(String, String)> {
    let line = said("getent", &["passwd", &user.to_string()])?;
    let parts: Vec<&str> = line.split(':').collect();
    match parts[..] {
        [name, _, _, _, _, home, ..] if home.starts_with('/') => {
            Ok((name.to_string(), home.to_string()))
        }
        _ => bail!("user {user} has no home folder"),
    }
}

/// From root: a command with the identity of the server. With `apart` false it
/// is the owner's in every way, and has no part in the server.
pub fn command(owner: u32, apart: bool, program: &Path) -> Result<Command> {
    let (name, home) = entry(owner)?;
    let id = owner.to_string();
    let group = number("id", &["-g", &id])?.to_string();
    let mut groups = said("id", &["-G", &id])?.replace(' ', ",");
    let (mut real_user, mut real_group) = (id.clone(), group.clone());
    if apart {
        real_user = number("id", &["-u", NAME])?.to_string();
        real_group = number("id", &["-g", NAME])?.to_string();
        groups = format!("{groups},{real_group}");
    }
    let mut command = Command::new("/usr/bin/setpriv");
    command
        .arg(format!("--ruid={real_user}"))
        .arg(format!("--euid={id}"))
        .arg(format!("--rgid={real_group}"))
        .arg(format!("--egid={group}"))
        .arg(format!("--groups={groups}"))
        .arg("--no-new-privs")
        .arg("--")
        .arg(program)
        .env_clear()
        .env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin")
        .env("HOME", &home)
        .env("USER", &name)
        .env("LOGNAME", &name)
        .env("XDG_RUNTIME_DIR", format!("/run/user/{owner}"))
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path=/run/user/{owner}/bus"),
        );
    for kept in ["LANG", "LC_ALL", "TERM", "NO_COLOR", "TZ"] {
        if let Some(value) = std::env::var_os(kept) {
            command.env(kept, value);
        }
    }
    Ok(command)
}

/// A program that speaks to the services of the owner. These only answer to
/// one whose real user is the owner too. The group stays that of the server,
/// so other programs of the owner cannot look into it either.
pub fn as_owner(program: &str) -> Command {
    if !is_apart() {
        return Command::new(program);
    }
    let owner = rustix::process::geteuid().as_raw();
    let group = rustix::process::getgid().as_raw();
    let mut command = Command::new("/usr/bin/setpriv");
    command
        .arg(format!("--reuid={owner}"))
        .arg(format!("--regid={group}"))
        .args(["--keep-groups", "--", program]);
    command
}

/// Only root may write what root runs.
pub fn is_safe(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    path.ancestors()
        .all(|p| std::fs::metadata(p).is_ok_and(|m| m.uid() == 0 && m.mode() & 0o022 == 0))
}

/// Where a program is copied to that lies in a folder others can write to.
pub fn copy_of(name: &str) -> PathBuf {
    Path::new("/usr/local/lib/cortex").join(name)
}

/// This program, or its copy that only root can change.
pub fn safe_program(name: &str) -> Result<PathBuf> {
    let own = std::env::current_exe()?;
    let copy = copy_of(name);
    if is_safe(&own) || !copy.is_file() {
        return Ok(own);
    }
    Ok(copy)
}

/// Called at the very start, before there is a second thread: give up the last
/// part of the owner's identity that starting a program leaves behind. After
/// that the owner's other programs cannot end this one and take its port.
pub fn settle() -> Result<()> {
    use rustix::process::{getgid, getuid};
    use rustix::thread::{set_thread_res_gid, set_thread_res_uid};
    if is_apart() {
        set_thread_res_gid(None, None, getgid())?;
        set_thread_res_uid(None, None, getuid())?;
    }
    Ok(())
}
