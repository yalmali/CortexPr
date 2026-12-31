//! Commands in a unit of systemd: with a time limit, ended with everything
//! they started, and shut out of what they must not see.
//!
//! A command that only looks cannot change anything, whatever it says: the
//! file system is read-only for it, it has no network and no sockets (so it
//! cannot ask another program to do something), and it cannot signal or trace
//! other programs. Therefore it needs no approval.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::account::as_owner;

pub const UNITS: &str = "cortex-act-";

const PROGRAM: &str = "systemd-run";

/// What a command that only looks is shut out of.
const LOOK: [&str; 14] = [
    "ProtectSystem=strict",
    "ProtectHome=read-only",
    "ReadOnlyPaths=/proc",
    "ReadOnlyPaths=/sys",
    // The real /tmp stays readable; programs get another place for their files.
    "TemporaryFileSystem=/var/tmp:mode=1777,size=64M",
    // Disks could be read there without asking the file system.
    "PrivateDevices=yes",
    "PrivateNetwork=yes",
    "SystemCallArchitectures=native",
    // No sockets of any kind. `RestrictAddressFamilies=none` says the same, but
    // `systemd-run` of systemd 262 cannot pass it on, and then nothing runs.
    "SystemCallFilter=~socket kill tkill tgkill pidfd_send_signal rt_sigqueueinfo rt_tgsigqueueinfo \
     io_uring_setup @debug",
    "SystemCallErrorNumber=EPERM",
    "LockPersonality=yes",
    "RestrictSUIDSGID=yes",
    "RestrictNamespaces=yes",
    "ProtectKernelTunables=yes",
];

pub struct Order<'a> {
    pub id: &'a str,
    pub script: &'a str,
    pub seconds: u64,
    /// Folder to start in.
    pub folder: &'a Path,
    /// Files and folders that do not exist for the command.
    pub hidden: &'a [String],
}

pub fn unit(id: &str) -> String {
    format!("{UNITS}{id}.service")
}

/// Safe as a part of names of units and files.
pub fn is_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// `systemd-run`, up to the options that differ.
fn start(order: &Order, mut command: Command) -> Command {
    command
        .args(["--quiet", "--pipe", "--wait", "--collect"])
        .arg(format!("--unit={}", unit(order.id)))
        .arg("--service-type=exec")
        .arg(format!("--working-directory={}", order.folder.display()));
    for property in [
        &format!("RuntimeMaxSec={}", order.seconds),
        "MemoryMax=60%",
        "TasksMax=1024",
        "CPUWeight=50",
        "OOMPolicy=kill",
    ] {
        command.args(["-p", property]);
    }
    for variable in [
        "LC_ALL=C.UTF-8",
        "TERM=dumb",
        "PAGER=cat",
        "SYSTEMD_PAGER=cat",
        "GIT_PAGER=cat",
        "GIT_TERMINAL_PROMPT=0",
        // Package programs must not wait for answers that nobody gives.
        "DEBIAN_FRONTEND=noninteractive",
        "NEEDRESTART_MODE=l",
    ] {
        command.arg(format!("--setenv={variable}"));
    }
    command.stdin(Stdio::null());
    command
}

fn hide(command: &mut Command, hidden: &[String]) {
    for path in hidden {
        // `-`: one that is not there is no error.
        command.args(["-p", &format!("InaccessiblePaths=\"-{path}\"")]);
    }
}

/// Code of other people that is spoken to: its input stays open, and what it
/// writes beside its answers is kept apart. `secrets` are names of variables
/// that the caller has to set for this command; their values are never a part
/// of a command line, which every user of the computer can read.
pub fn talking(order: &Order, shelter: &Shelter, secrets: &[String]) -> Command {
    let mut command = shut_in(order, shelter);
    for name in secrets {
        command.arg(format!("--setenv={name}"));
    }
    command.args(["--", "/bin/sh", "-c", order.script]);
    command
}

fn finish(mut command: Command, script: &str) -> Command {
    // Both outputs in the order in which they were written.
    let script = format!("exec 2>&1\n{script}");
    command.args(["--", "/bin/sh", "-c", &script]);
    command
}

/// What a command of the agent can reach.
#[derive(Clone, Copy, PartialEq)]
pub enum Reach {
    /// It can only look.
    Look,
    /// It can change what the user can, but has no network.
    Offline,
    All,
}

/// As the user of the server, who calls this. All but `Look` is for a command
/// that was approved or needs no approval by the owner's choice.
pub fn as_user(order: &Order, reach: Reach) -> Command {
    let mut command = start(order, as_owner(PROGRAM));
    command.args(["--user", "-p", "NoNewPrivileges=yes"]);
    hide(&mut command, order.hidden);
    match reach {
        Reach::Look => {
            for property in LOOK {
                command.args(["-p", property]);
            }
            command.arg("--setenv=TMPDIR=/var/tmp");
        }
        Reach::Offline => {
            command.args(["-p", "PrivateNetwork=yes"]);
        }
        Reach::All => {}
    }
    finish(command, order.script)
}

/// From the helper: may read every file. It runs as a user of its own: one with
/// the id of somebody else could reach, through `/proc`, what the processes of
/// that user see, and so what is hidden here.
pub fn look_everywhere(order: &Order) -> Command {
    let mut command = start(order, Command::new(PROGRAM));
    for property in [
        "DynamicUser=yes",
        "BindReadOnlyPaths=/tmp",
        "AmbientCapabilities=CAP_DAC_READ_SEARCH",
        "CapabilityBoundingSet=CAP_DAC_READ_SEARCH",
        "NoNewPrivileges=yes",
    ] {
        command.args(["-p", property]);
    }
    for property in LOOK {
        command.args(["-p", property]);
    }
    command.arg("--setenv=TMPDIR=/var/tmp");
    hide(&mut command, order.hidden);
    finish(command, order.script)
}

/// From the helper, with all rights. Nothing is hidden: a file system that the
/// command mounts has to appear for the whole system.
pub fn as_root(order: &Order) -> Command {
    let mut command = start(order, Command::new(PROGRAM));
    command.arg("--setenv=HOME=/root");
    finish(command, order.script)
}

/// What a command that belongs to somebody else may use.
pub struct Shelter<'a> {
    /// Folders that it may change; everything else of the user is not there.
    pub writes: &'a [&'a Path],
    pub reads: &'a [String],
    /// Its home folder, one of `writes`.
    pub home: &'a Path,
    pub network: bool,
    /// Give it processes of its own. Systems before systemd 257 cannot; there
    /// it must not send signals at all.
    pub own_processes: bool,
}

/// For code of other people, as the user of the server: without the files of
/// the user, without the programs of the user, and usually without a network.
pub fn sheltered(order: &Order, shelter: &Shelter) -> Command {
    finish(shut_in(order, shelter), order.script)
}

fn shut_in(order: &Order, shelter: &Shelter) -> Command {
    let mut command = start(order, as_owner(PROGRAM));
    let hidden = order.hidden.iter().map(|path| {
        // In a folder there can be one that it may use after all.
        if Path::new(path).is_dir() {
            format!("TemporaryFileSystem=\"{path}:ro\"")
        } else {
            format!("InaccessiblePaths=\"-{path}\"")
        }
    });
    let bound = |kind: &str, path: &str| format!("{kind}=\"{path}\"");
    let writes = shelter
        .writes
        .iter()
        .map(|p| bound("BindPaths", &p.display().to_string()));
    let reads = shelter
        .reads
        .iter()
        .map(|p| bound("BindReadOnlyPaths", &format!("-{p}")));
    let mut properties: Vec<String> = [
        "NoNewPrivileges=yes",
        "ProtectSystem=strict",
        "ProtectHome=tmpfs",
        "PrivateTmp=yes",
        "PrivateDevices=yes",
        "ProtectKernelTunables=yes",
        "ProtectControlGroups=yes",
        "RestrictSUIDSGID=yes",
        "RestrictNamespaces=yes",
        "LockPersonality=yes",
        "SystemCallArchitectures=native",
        "SystemCallErrorNumber=EPERM",
        "TimeoutStopSec=5",
    ]
    .map(str::to_string)
    .into();
    properties.extend(hidden);
    properties.extend(writes);
    properties.extend(reads);
    properties.push(if shelter.own_processes {
        "PrivatePIDs=yes".into()
    } else {
        "SystemCallFilter=~kill tkill tgkill pidfd_send_signal rt_sigqueueinfo rt_tgsigqueueinfo"
            .into()
    });
    if !shelter.network {
        properties.push("PrivateNetwork=yes".into());
    }
    command.arg("--user");
    for property in &properties {
        command.args(["-p", property]);
    }
    command.arg(format!("--setenv=HOME={}", shelter.home.display()));
    command
}
