//! Setting the helper up, and taking it back. With it the server gets a system
//! user of its own; `account` says why.

use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use cortex_privd::SOCKET;
use cortex_privd::account::{self, NAME, OWNER, PLACE, SERVICE, copy_of, is_safe};

use crate::{DATA, systemctl};

const UNITS: &str = "/etc/systemd/system";
const USERS: &str = "/etc/sysusers.d/cortex-server.conf";

fn units(helper: &str, server: &str, owner: u32) -> [(&'static str, String); 4] {
    [
        (
            "cortex-privd.socket",
            format!(
                "[Unit]\nDescription=Administrator rights for the Cortex server\n\n\
                 [Socket]\nListenStream={SOCKET}\nSocketGroup={NAME}\nSocketMode=0660\n\
                 Accept=yes\nRemoveOnStop=yes\nMaxConnections=16\n\n[Install]\nWantedBy=sockets.target\n"
            ),
        ),
        (
            "cortex-privd@.service",
            format!(
                "[Unit]\nDescription=A request of the Cortex server\n\
                 CollectMode=inactive-or-failed\n\n\
                 [Service]\nExecStart={helper} serve\nStandardInput=socket\n\
                 StandardOutput=socket\nStandardError=journal\nUMask=0077\n"
            ),
        ),
        (
            "cortex-privd-return.service",
            format!(
                "[Unit]\nDescription=Take back changes that nobody confirmed\n\
                 ConditionDirectoryNotEmpty={DATA}/waiting\nAfter=network.target\n\n\
                 [Service]\nType=oneshot\nExecStart={helper} return\nUMask=0077\n\n\
                 [Install]\nWantedBy=multi-user.target\n"
            ),
        ),
        (
            SERVICE,
            // It begins as root and at once takes the identity of the server.
            format!(
                "[Unit]\nDescription=Cortex Server\n\
                 Wants=user@{owner}.service cortex-privd.socket\n\
                 After=network.target user@{owner}.service cortex-privd.socket\n\n\
                 [Service]\nExecStart={server} serve\nRestart=on-failure\nRestartSec=5\n\
                 MemoryMax=512M\nNoNewPrivileges=yes\nLockPersonality=yes\n\
                 RestrictRealtime=yes\nUMask=0077\n\n\
                 [Install]\nWantedBy=multi-user.target\n"
            ),
        ),
    ]
}

fn needs_root() -> Result<()> {
    if !rustix::process::geteuid().is_root() {
        bail!("this needs administrator rights: sudo cortex-privd on");
    }
    if !Path::new("/run/systemd/system").exists() {
        bail!("this system does not run systemd");
    }
    Ok(())
}

/// Whose server it is: who called `sudo` or `pkexec`.
fn owner() -> Result<u32> {
    let owner = ["SUDO_UID", "PKEXEC_UID"]
        .iter()
        .find_map(|name| std::env::var(name).ok()?.parse().ok());
    let owner: u32 = owner.context("call this with sudo, as the user of the server")?;
    if owner == 0 {
        bail!("call this with sudo, as the user of the server");
    }
    Ok(owner)
}

/// A program where only root can change it. A package puts it into such a
/// place; from any other it is copied.
fn install(own: &Path, name: &str) -> Result<PathBuf> {
    if is_safe(own) {
        return Ok(own.to_path_buf());
    }
    let target = copy_of(name);
    let folder = target.parent().context("no folder")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(folder)?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    let mut from = fs::File::open(own).with_context(|| format!("{} is missing", own.display()))?;
    std::io::copy(&mut from, file.as_file_mut())?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(0o755))?;
    file.as_file().sync_all()?;
    file.persist(&target).map_err(|e| e.error)?;
    if !is_safe(&target) {
        bail!("others than root can write to {}", folder.display());
    }
    Ok(target)
}

fn succeeds(command: &mut Command) -> Result<()> {
    let out = command.stdin(Stdio::null()).output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Copy the data with the identity of the server, never as root: in the home
/// folder another program could put links in the way.
fn copy(owner: u32, script: &str, folders: [&Path; 3]) -> Result<()> {
    let mut command = account::command(owner, true, Path::new("/bin/sh"))?;
    // `-p`: a shell gives up an identity in two parts otherwise.
    command.args(["-p", "-c", script, "sh"]).args(folders);
    succeeds(&mut command).context("the data could not be copied")
}

const THERE: &str = "set -e; umask 077; cd \"$1\"
find . -mindepth 1 -maxdepth 1 ! -name checks ! -name tools ! -name packs ! -name lock \
    -exec cp -a --no-preserve=ownership -t \"$2\" {} +
for name in checks tools packs; do
    [ ! -d \"$name\" ] || cp -a --no-preserve=ownership -t \"$3\" \"$name\"
done";
const BACK: &str = "set -e; umask 077; mkdir -p \"$1\"
find \"$2\" \"$3\" -mindepth 1 -maxdepth 1 ! -name lock \
    -exec cp -a --no-preserve=ownership -t \"$1\" {} +";

fn folder(path: &str, user: Option<u32>, group: Option<u32>, mode: u32) -> Result<()> {
    fs::create_dir_all(path)?;
    chown(path, user, group)?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}

fn group_of_server() -> Result<u32> {
    let out = Command::new("id").args(["-g", NAME]).output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.trim().parse().context("the system user is missing")
}

fn usual_data(owner: u32) -> Result<PathBuf> {
    Ok(Path::new(&account::entry(owner)?.1).join(".local/share/cortex-server"))
}

/// The server of the owner becomes one with a system user. Gives whether it
/// started with the computer so far.
fn move_in(owner: u32, server: &Path) -> Result<bool> {
    fs::create_dir_all("/etc/sysusers.d")?;
    fs::write(USERS, format!("u {NAME} - \"Cortex server\"\n"))?;
    succeeds(Command::new("systemd-sysusers").arg(USERS))
        .context("the system user could not be made")?;
    let from = usual_data(owner)?;
    let mut leave = account::command(owner, false, server)?;
    let left = leave.arg("leave").stderr(Stdio::inherit()).output()?;
    if !left.status.success() {
        bail!("the running server could not be ended");
    }
    let at_start = String::from_utf8_lossy(&left.stdout).trim() != "off";
    folder(PLACE, Some(0), Some(0), 0o755)?;
    // Not the owner's: only the group gets in.
    folder(account::DATA, Some(0), Some(group_of_server()?), 0o770)?;
    folder(account::WORK, Some(owner), Some(0), 0o700)?;
    if from.is_dir() {
        let to = [Path::new(account::DATA), Path::new(account::WORK)];
        copy(owner, THERE, [&from, to[0], to[1]])?;
    }
    fs::write(OWNER, owner.to_string())?;
    if from.is_dir() {
        // Every program of the owner could read the keys in there.
        let mut away = account::command(owner, false, Path::new("/usr/bin/find"))?;
        away.arg(from.join("")).args(["-mindepth", "1", "-delete"]);
        if let Err(e) = succeeds(&mut away) {
            println!("Delete {} yourself: {e:#}", from.display());
        }
    }
    Ok(at_start)
}

pub fn on() -> Result<()> {
    needs_root()?;
    let owner = owner()?;
    let own = std::env::current_exe()?;
    let helper = install(&own, "cortex-privd")?;
    let server = install(&own.with_file_name("cortex-server"), "cortex-server")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(DATA)?;
    let before = account::owner();
    if before.is_some_and(|b| b != owner) {
        bail!("the server of this computer belongs to another user");
    }
    let at_start = if before.is_none() {
        match move_in(owner, &server) {
            Ok(at_start) => at_start,
            Err(e) => {
                // The data in the home folder is still there.
                let _ = fs::remove_dir_all(PLACE);
                return Err(e);
            }
        }
    } else {
        false
    };
    let name = account::entry(owner)?.0;
    succeeds(Command::new("loginctl").args(["enable-linger", &name]))?;
    let text = |path: &Path| path.to_str().map(str::to_string).context("no text");
    for (name, content) in units(&text(&helper)?, &text(&server)?, owner) {
        fs::write(Path::new(UNITS).join(name), content)?;
    }
    let ready = systemctl(&["daemon-reload"])
        && systemctl(&["enable", "cortex-privd-return.service"])
        && systemctl(&["enable", "cortex-privd.socket"])
        && systemctl(&["restart", "cortex-privd.socket"])
        && (!at_start || systemctl(&["enable", SERVICE]))
        && systemctl(&["restart", SERVICE]);
    if !ready {
        bail!("systemd did not accept it; see `journalctl -u {SERVICE} -u cortex-privd.socket`");
    }
    println!(
        "The Cortex server of {name} can use administrator rights now. Each use is recorded, and \
         by default you are asked before.\nIt runs under a system user of its own, so that your \
         other programs cannot use these rights. In the terminal its commands need sudo from now \
         on: sudo {} status\nTake the rights back with: sudo {} off",
        server.display(),
        helper.display()
    );
    Ok(())
}

/// The data goes back to the home folder, and the server runs as its owner.
fn move_out(owner: u32) -> Result<()> {
    systemctl(&["stop", SERVICE]);
    let to = usual_data(owner)?;
    if fs::read_dir(&to).is_ok_and(|mut items| items.next().is_some()) {
        bail!("{} is not empty; move it away first", to.display());
    }
    let from = [Path::new(account::DATA), Path::new(account::WORK)];
    copy(owner, BACK, [&to, from[0], from[1]])?;
    if !systemctl(&["is-enabled", SERVICE]) {
        let server = account::safe_program("cortex-server")?;
        let server = server.with_file_name("cortex-server");
        let mut stay = account::command(owner, false, &server)?;
        fs::remove_file(OWNER)?;
        let _ = succeeds(stay.args(["autostart", "off"]));
    }
    fs::remove_dir_all(PLACE)?;
    Ok(())
}

pub fn off() -> Result<()> {
    needs_root()?;
    if !crate::all_waiting()?.is_empty() {
        bail!("a change waits for your confirmation; confirm it or undo it first");
    }
    if let Some(owner) = account::owner() {
        move_out(owner)?;
    }
    systemctl(&["disable", "--now", "cortex-privd.socket"]);
    systemctl(&["disable", "cortex-privd-return.service"]);
    systemctl(&["disable", SERVICE]);
    for (name, _) in units("", "", 0) {
        remove(&Path::new(UNITS).join(name))?;
    }
    for name in ["cortex-privd", "cortex-server"] {
        remove(&copy_of(name))?;
    }
    // The version before the last update.
    let before = copy_of(".cortex-before");
    if before.is_dir() {
        fs::remove_dir_all(before)?;
    }
    if let Some(folder) = copy_of("cortex-privd").parent() {
        // Only if nothing else is in it.
        let _ = fs::remove_dir(folder);
    }
    if Path::new(USERS).exists() {
        remove(Path::new(USERS))?;
        succeeds(Command::new("userdel").arg(NAME))?;
    }
    systemctl(&["daemon-reload"]);
    println!(
        "The rights are taken back, and the server is a program of its owner again: \
         `cortex-server` starts it. The record and the earlier files stay in {DATA}."
    );
    Ok(())
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        done => Ok(done?),
    }
}
