//! How the server is reached, so that a change that cuts it off can be taken
//! back: firewall, addresses, and whether SSH runs.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::systemctl;

/// A mistake in these can lock the owner out.
const ABOUT: [&str; 14] = [
    "/etc/ssh",
    "/etc/pam.d",
    "/etc/security",
    "/etc/sudoers",
    "/etc/sudoers.d",
    "/etc/nftables.conf",
    "/etc/nftables",
    "/etc/iptables",
    "/etc/ufw",
    "/etc/firewalld",
    "/etc/netplan",
    "/etc/network",
    "/etc/NetworkManager",
    "/etc/systemd/network",
];
const SSH: [&str; 4] = ["ssh.service", "sshd.service", "ssh.socket", "sshd.socket"];

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Network {
    /// Rules of nftables, without its counters.
    rules: String,
    addresses: Vec<String>,
    routes: String,
    ssh: Vec<String>,
}

pub fn is_about(path: &Path) -> bool {
    // Files that come and go by themselves.
    let own = path.starts_with("/etc/NetworkManager/system-connections")
        && path.extension().is_none_or(|e| e != "nmconnection");
    !own && ABOUT
        .iter()
        .any(|a| path.starts_with(a) && path != Path::new(a))
        || path == Path::new("/etc/sudoers")
        || path == Path::new("/etc/nftables.conf")
}

fn output(program: &str, args: &[&str]) -> String {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null());
    let out = command.output().ok().filter(|o| o.status.success());
    out.map_or(String::new(), |o| {
        String::from_utf8_lossy(&o.stdout).into_owned()
    })
}

impl Network {
    pub fn now() -> Self {
        let addresses = output("ip", &["-br", "address", "show", "scope", "global"]);
        // Containers and virtual machines bring theirs along.
        let passing = ["veth", "br-", "docker", "virbr", "vnet", "cni", "podman"];
        let lasting = |line: &&str| !passing.iter().any(|p| line.starts_with(p));
        Self {
            rules: output("nft", &["-s", "list", "ruleset"]),
            addresses: addresses
                .lines()
                .filter(lasting)
                .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
                .collect(),
            routes: output("ip", &["route", "show", "default"]),
            ssh: SSH
                .iter()
                .filter(|unit| systemctl(&["is-active", unit]))
                .map(|unit| unit.to_string())
                .collect(),
        }
    }

    /// After the files `changed` are back: bring the running system to them.
    pub fn restore(&self, changed: &[PathBuf]) {
        let now = Self::now();
        let within = |folder: &str| changed.iter().any(|p| p.starts_with(folder));
        if !changed.is_empty() {
            systemctl(&["daemon-reload"]);
        }
        if now.rules != self.rules {
            self.restore_rules();
        }
        let other_address = now.addresses != self.addresses || now.routes != self.routes;
        if within("/etc/netplan") {
            let _ = Command::new("netplan").arg("apply").status();
        }
        for (folder, unit) in [
            ("/etc/NetworkManager", "NetworkManager.service"),
            ("/etc/systemd/network", "systemd-networkd.service"),
            ("/etc/network", "networking.service"),
        ] {
            if (within(folder) || other_address) && systemctl(&["is-enabled", unit]) {
                systemctl(&["restart", unit]);
            }
        }
        for unit in &self.ssh {
            if within("/etc/ssh") || !now.ssh.contains(unit) {
                systemctl(&["restart", unit]);
            }
        }
    }

    fn restore_rules(&self) {
        use std::io::Write;
        let file = tempfile::NamedTempFile::new().and_then(|mut file| {
            write!(file, "flush ruleset\n{}", self.rules)?;
            Ok(file)
        });
        let loaded = file.is_ok_and(|file| {
            let mut command = Command::new("nft");
            command.arg("-f").arg(file.path());
            command.status().is_ok_and(|s| s.success())
        });
        // Rules of the older iptables cannot be loaded this way; their own
        // service builds them again from its files.
        if !loaded {
            for unit in ["ufw", "firewalld", "nftables", "iptables", "docker"] {
                if systemctl(&["is-active", unit]) || systemctl(&["is-enabled", unit]) {
                    systemctl(&["restart", unit]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_can_lock_out_counts() {
        for (path, about) in [
            ("/etc/ssh/sshd_config", true),
            ("/etc/sudoers", true),
            ("/etc/sudoers.d/x", true),
            ("/etc/nftables.conf", true),
            ("/etc/hosts", false),
            ("/etc/sshguard.conf", false),
            ("/etc/passwd", false),
        ] {
            assert_eq!(is_about(Path::new(path)), about, "{path}");
        }
    }
}
