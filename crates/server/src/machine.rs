//! What the machine does: read from the kernel and the tools of the system when
//! somebody looks, never in the background.
//!
//! Nothing here changes anything, and nothing needs administrator rights. What
//! can not be read is left out and never shown as zero or as healthy.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use cortex_privd::account::as_owner;
use serde::Serialize;
use serde_json::{Value, json};

/// Long enough for a number that means something, short enough to wait for.
const MEASURED: Duration = Duration::from_millis(400);
const MAX_PROCESSES: usize = 12;
const MAX_LINES: usize = 300;
const MAX_LINE: usize = 2000;
const SLOWEST_TOOL: Duration = Duration::from_secs(10);
const MAX_OUTPUT: u64 = 8 * 1024 * 1024;
/// Names under which the kernel reports the temperature of the processor.
const PROCESSOR_SENSORS: [&str; 5] = ["coretemp", "k10temp", "k8temp", "zenpower", "cpu_thermal"];

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    pub name: String,
    pub system: String,
    pub kernel: String,
    pub up_seconds: u64,
    /// Percent of all processors together.
    pub busy: f64,
    pub processors: usize,
    pub load: Vec<f64>,
    pub memory: u64,
    pub memory_used: u64,
    pub swap: u64,
    pub swap_used: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// Bytes in a second, over all real networks.
    pub received: u64,
    pub sent: u64,
    pub disks: Vec<Disk>,
    pub processes: Vec<Process>,
    /// What the owner should look at, as codes with a detail.
    pub attention: Vec<Attention>,
}

#[derive(Debug, Serialize)]
pub struct Attention {
    pub code: &'static str,
    pub detail: String,
}

#[derive(Debug, Serialize, Clone)]
pub struct Disk {
    pub folder: String,
    pub device: String,
    pub kind: String,
    pub size: u64,
    pub free: u64,
}

#[derive(Debug, Serialize)]
pub struct Process {
    pub id: u32,
    pub name: String,
    pub busy: f64,
    pub memory: u64,
}

fn read(path: impl AsRef<Path>) -> String {
    // Names of processes and disks can be any bytes.
    let data = fs::read(path).unwrap_or_default();
    String::from_utf8_lossy(&data).into_owned()
}

/// Counters that only mean something as a difference.
struct Counters {
    at: Instant,
    /// Time of all processors, and how much of it was idle.
    all: u64,
    idle: u64,
    received: u64,
    sent: u64,
    /// Time and name of each process.
    processes: HashMap<u32, (u64, String)>,
}

/// Total and idle time of `/proc/stat`.
fn processor_time(stat: &str) -> (u64, u64) {
    let first = stat.lines().next().unwrap_or_default();
    let times: Vec<u64> = first
        .split_whitespace()
        .skip(1)
        // Time of guests is counted in the first two already.
        .take(8)
        .filter_map(|t| t.parse().ok())
        .collect();
    let idle = times.get(3).unwrap_or(&0) + times.get(4).unwrap_or(&0);
    (times.iter().sum(), idle)
}

/// Time and name of `/proc/ID/stat`. The name can contain spaces and brackets.
fn process_time(stat: &str) -> Option<(u64, String)> {
    let (start, rest) = stat.rsplit_once(')')?;
    let name = start.split_once('(')?.1.to_string();
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let time = |i: usize| fields.get(i)?.parse::<u64>().ok();
    Some((time(11)? + time(12)?, name))
}

impl Counters {
    fn now() -> Self {
        let (all, idle) = processor_time(&read("/proc/stat"));
        let (mut received, mut sent) = (0, 0);
        for line in read("/proc/net/dev").lines().skip(2) {
            let Some((name, numbers)) = line.split_once(':') else {
                continue;
            };
            // Bridges and tunnels would count the same bytes twice.
            if !Path::new("/sys/class/net")
                .join(name.trim())
                .join("device")
                .exists()
            {
                continue;
            }
            let number = |i| numbers.split_whitespace().nth(i)?.parse::<u64>().ok();
            received += number(0).unwrap_or(0);
            sent += number(8).unwrap_or(0);
        }
        let ids = fs::read_dir("/proc").into_iter().flatten().flatten();
        let processes = ids
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter_map(|id| Some((id, process_time(&read(format!("/proc/{id}/stat")))?)))
            .collect();
        Self {
            at: Instant::now(),
            all,
            idle,
            received,
            sent,
            processes,
        }
    }
}

fn disk_name(field: &str) -> String {
    // The kernel writes spaces and others as octal numbers.
    let mut out = Vec::new();
    let bytes = field.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let octal = bytes.get(i + 1..i + 4).and_then(|d| {
            let text = std::str::from_utf8(d).ok()?;
            u8::from_str_radix(text, 8).ok()
        });
        match octal {
            Some(byte) if bytes[i] == b'\\' => {
                out.push(byte);
                i += 4;
            }
            _ => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Real disks, each once, however often it is mounted.
pub fn disks() -> Vec<Disk> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for line in read("/proc/self/mounts").lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let [device, folder, kind, ..] = fields.as_slice() else {
            continue;
        };
        let network = matches!(*kind, "nfs" | "nfs4" | "cifs" | "smb3");
        let real = device.starts_with("/dev/") && !device.starts_with("/dev/loop");
        // One that does not answer would hold up everything else.
        if network || !(real || *kind == "zfs") || !seen.insert(device.to_string()) {
            continue;
        }
        let folder = disk_name(folder);
        let Ok(space) = rustix::fs::statvfs(folder.as_str()) else {
            continue;
        };
        if space.f_blocks == 0 {
            continue;
        }
        found.push(Disk {
            folder,
            device: disk_name(device),
            kind: kind.to_string(),
            // As `df` counts: without what only the administrator may use.
            size: (space.f_blocks - space.f_bfree + space.f_bavail) * space.f_frsize,
            free: space.f_bavail * space.f_frsize,
        });
    }
    found
}

fn temperature() -> Option<f64> {
    let sensors = fs::read_dir("/sys/class/hwmon").ok()?.flatten();
    let processor = sensors
        .map(|s| s.path())
        .find(|p| PROCESSOR_SENSORS.contains(&read(p.join("name")).trim()))?;
    let value: f64 = read(processor.join("temp1_input")).trim().parse().ok()?;
    // Some boards report zero for a sensor that is not there.
    (value > 0.0).then_some((value / 100.0).round() / 10.0)
}

/// Bytes of `/proc/meminfo`.
fn memory(text: &str) -> BTreeMap<&str, u64> {
    text.lines()
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            let number: u64 = value.split_whitespace().next()?.parse().ok()?;
            Some((name, number * 1024))
        })
        .collect()
}

pub fn system_name() -> String {
    let text = read("/etc/os-release");
    let name = text.lines().find_map(|l| l.strip_prefix("PRETTY_NAME="));
    name.unwrap_or("Linux").trim_matches('"').to_string()
}

pub fn host_name() -> String {
    read("/proc/sys/kernel/hostname").trim().to_string()
}

/// Measures for a moment.
pub fn look() -> Machine {
    let before = Counters::now();
    std::thread::sleep(MEASURED);
    let after = Counters::now();
    let time = after.all.saturating_sub(before.all).max(1) as f64;
    let seconds = after.at.duration_since(before.at).as_secs_f64();
    let percent = |part: u64| (part as f64 / time * 1000.0).round() / 10.0;
    let each_second = |now: u64, then: u64| (now.saturating_sub(then) as f64 / seconds) as u64;
    let page = rustix::param::page_size() as u64;
    let mut processes: Vec<Process> = after
        .processes
        .iter()
        .map(|(id, (now, name))| {
            let then = before.processes.get(id).map_or(*now, |(then, _)| *then);
            let pages = read(format!("/proc/{id}/statm"));
            let pages = pages.split(' ').nth(1).and_then(|p| p.parse::<u64>().ok());
            Process {
                id: *id,
                name: name.clone(),
                busy: percent(now.saturating_sub(then)),
                memory: pages.unwrap_or(0) * page,
            }
        })
        .collect();
    processes.sort_by(|a, b| {
        b.busy
            .total_cmp(&a.busy)
            .then_with(|| b.memory.cmp(&a.memory))
    });
    processes.truncate(MAX_PROCESSES);
    let info = read("/proc/meminfo");
    let info = memory(&info);
    let bytes = |name: &str| info.get(name).copied().unwrap_or(0);
    let mut machine = Machine {
        name: host_name(),
        system: system_name(),
        kernel: read("/proc/sys/kernel/osrelease").trim().to_string(),
        up_seconds: read("/proc/uptime")
            .split('.')
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        busy: 100.0 - percent(after.idle.saturating_sub(before.idle)).min(100.0),
        processors: std::thread::available_parallelism().map_or(1, usize::from),
        load: read("/proc/loadavg")
            .split(' ')
            .take(3)
            .filter_map(|l| l.parse().ok())
            .collect(),
        memory: bytes("MemTotal"),
        memory_used: bytes("MemTotal").saturating_sub(bytes("MemAvailable")),
        swap: bytes("SwapTotal"),
        swap_used: bytes("SwapTotal").saturating_sub(bytes("SwapFree")),
        temperature: temperature(),
        received: each_second(after.received, before.received),
        sent: each_second(after.sent, before.sent),
        disks: disks(),
        processes,
        attention: Vec::new(),
    };
    machine.attention = attention(&machine);
    machine
}

fn attention(machine: &Machine) -> Vec<Attention> {
    let mut found = Vec::new();
    let mut add = |code, detail: String| found.push(Attention { code, detail });
    for disk in &machine.disks {
        // Small ones like /boot are nearly full by design.
        if disk.free * 10 < disk.size && disk.size > 2 << 30 {
            add("disk", disk.folder.clone());
        }
    }
    if machine.memory_used * 100 > machine.memory * 92 {
        add("memory", String::new());
    }
    if machine.temperature.is_some_and(|t| t >= 85.0) {
        add("hot", String::new());
    }
    for service in services().unwrap_or_default() {
        if service.active == "failed" {
            add("service", service.name);
        }
    }
    if needs_restart() {
        add("restart", String::new());
    }
    found
}

/// An update waits for a restart.
fn needs_restart() -> bool {
    let kernel = read("/proc/sys/kernel/osrelease");
    let modules = Path::new("/usr/lib/modules");
    Path::new("/run/reboot-required").exists()
        // Arch removes the modules of the running kernel with the update.
        || (modules.is_dir() && !modules.join(kernel.trim()).is_dir())
}

/// What a tool of the system prints. None if it is not here, fails without a
/// word or takes too long.
fn tool(program: &str, args: &[&str]) -> Option<(String, String, i32)> {
    let mut child = as_owner(program)
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let reader = |out: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut data = Vec::new();
            if let Some(out) = out {
                let _ = out.take(MAX_OUTPUT).read_to_end(&mut data);
            }
            String::from_utf8_lossy(&data).into_owned()
        })
    };
    let out = reader(child.stdout.take().map(|o| Box::new(o) as _));
    let err = reader(child.stderr.take().map(|o| Box::new(o) as _));
    let started = Instant::now();
    let status = loop {
        match child.try_wait().ok()? {
            Some(status) => break status,
            None if started.elapsed() > SLOWEST_TOOL => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    Some((out.join().ok()?, err.join().ok()?, status.code()?))
}

#[derive(Debug, Serialize)]
pub struct Service {
    pub name: String,
    pub text: String,
    /// `active`, `inactive`, `failed` and others of systemd.
    pub active: String,
    pub detail: String,
    /// Belongs to the user of the server and not to the system.
    pub own: bool,
}

/// None on a system without systemd. Failed ones first.
pub fn services() -> Option<Vec<Service>> {
    let mut found = Vec::new();
    let mut any = false;
    for own in [false, true] {
        let scope = if own { "--user" } else { "--system" };
        let args = [
            scope,
            "list-units",
            "--type=service",
            "--all",
            "--output=json",
        ];
        let Some((out, _, 0)) = tool("systemctl", &args) else {
            continue;
        };
        any = true;
        let units: Vec<Value> = serde_json::from_str(&out).unwrap_or_default();
        found.extend(units.iter().filter_map(|unit| {
            let field = |name: &str| unit[name].as_str().unwrap_or_default().to_string();
            // Only named by another one, but not installed.
            (field("load") != "not-found").then(|| Service {
                name: field("unit"),
                text: field("description"),
                active: field("active"),
                detail: field("sub"),
                own,
            })
        }));
    }
    let rank = |s: &Service| match s.active.as_str() {
        "failed" => 0,
        "active" => 1,
        _ => 2,
    };
    found.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
    any.then_some(found)
}

/// The tool of the agent for what its shut-in commands cannot ask: systemd and
/// the kernel answer over sockets, which are closed to them.
pub const NAME: &str = "machine";

pub fn agent_tool() -> (&'static str, &'static str, Value, Value) {
    (
        NAME,
        "The services of this computer and the ports where it waits for connections. \
         `systemctl` and `ss` do not work in `look`; use this. `services` gives the failed and \
         the running ones, with a `name` the state and the last lines of that one.",
        json!({
            "show": { "type": "string", "enum": ["services", "ports"] },
            "name": { "type": "string", "description": "A service, such as ssh.service" },
        }),
        json!(["show"]),
    )
}

/// What the agent gets. It only reads.
pub fn for_agent(input: &Value) -> String {
    if input["show"] == "ports" {
        let line = |p: &Port| {
            let from = if p.outside {
                "from outside, too"
            } else {
                "only from here"
            };
            format!("{} {}: {from} {}", p.port, p.kind, p.program)
        };
        let all: Vec<_> = ports().iter().map(line).collect();
        return all.join("\n");
    }
    let name = input["name"].as_str().unwrap_or_default().trim();
    if !name.is_empty() {
        return one_service(name);
    }
    let Some(all) = services() else {
        return "This system has no systemd.".into();
    };
    let of = |state: &str| {
        let some = all.iter().filter(|s| s.active == state);
        let some = some.map(|s| {
            let own = if s.own { " (of the user)" } else { "" };
            format!("{}{own}: {}, {}", s.name, s.detail, s.text)
        });
        let some: Vec<_> = some.collect();
        let count = some.len();
        format!("{state}: {count}\n{}\n", some.join("\n"))
    };
    ["failed", "activating", "active"].map(of).join("\n")
}

fn one_service(name: &str) -> String {
    let name = if name.contains('.') {
        name.to_string()
    } else {
        format!("{name}.service")
    };
    if !is_unit(&name) {
        return "This is not the name of a service.".into();
    }
    let mut found = Vec::new();
    for scope in ["--system", "--user"] {
        let args = [scope, "status", "--no-pager", "--full", "--lines=20", &name];
        // 4: there is no such service.
        if let Some((out, _, code)) = tool("systemctl", &args)
            && code != 4
            && !out.trim().is_empty()
        {
            let whose = if scope == "--user" {
                "Of the user"
            } else {
                "Of the system"
            };
            found.push(format!("{whose}:\n{out}"));
        }
    }
    if found.is_empty() {
        return format!("There is no service {name}.");
    }
    found.join("\n")
}

/// A name of systemd, and no option of its commands.
pub fn is_unit(name: &str) -> bool {
    let known = |b: u8| b.is_ascii_alphanumeric() || b":-_.\\@".contains(&b);
    name.ends_with(".service")
        && name.len() <= 255
        && !name.starts_with('-')
        && name.bytes().all(known)
}

#[derive(Debug, Serialize)]
pub struct Line {
    /// Milliseconds since 1970.
    pub at: i64,
    pub from: String,
    pub text: String,
    /// 0 is the worst, 7 the least; 3 and below are errors.
    pub level: u8,
}

#[derive(Debug, Serialize)]
pub struct Log {
    pub lines: Vec<Line>,
    /// Lines of other users and of the system can not be read.
    pub limited: bool,
}

/// The newest lines, newest first; of one service, or only errors.
pub fn log(unit: Option<(&str, bool)>, only_errors: bool) -> Option<Log> {
    let count = format!("--lines={MAX_LINES}");
    let mut args = vec!["--output=json", "--reverse", "--no-pager", &count];
    if only_errors {
        args.push("--priority=err");
    }
    let of;
    if let Some((name, own)) = unit {
        let option = if own { "--user-unit" } else { "--unit" };
        of = format!("{option}={name}");
        args.push(&of);
    }
    let (out, hint, _) = tool("journalctl", &args)?;
    Some(Log {
        lines: out.lines().filter_map(log_line).collect(),
        limited: hint.contains("not seeing messages"),
    })
}

fn log_line(line: &str) -> Option<Line> {
    let entry: Value = serde_json::from_str(line).ok()?;
    let field = |name: &str| match &entry[name] {
        Value::String(text) => text.clone(),
        // Text that is not valid comes as numbers.
        Value::Array(bytes) => {
            let bytes = bytes.iter().filter_map(|b| b.as_u64()?.try_into().ok());
            String::from_utf8_lossy(&bytes.collect::<Vec<u8>>()).into_owned()
        }
        _ => String::new(),
    };
    let from = ["SYSLOG_IDENTIFIER", "_COMM", "_SYSTEMD_UNIT"].map(field);
    Some(Line {
        at: field("__REALTIME_TIMESTAMP").parse::<i64>().ok()? / 1000,
        from: from.into_iter().find(|f| !f.is_empty()).unwrap_or_default(),
        text: field("MESSAGE").chars().take(MAX_LINE).collect(),
        level: field("PRIORITY").parse().unwrap_or(6),
    })
}

#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Port {
    pub port: u16,
    pub kind: &'static str,
    /// Reachable from other computers and not only from this one.
    pub outside: bool,
    /// The program, if it may be known: only the administrator sees all.
    pub program: String,
}

/// Local port and socket of the lines that wait for somebody.
fn waiting(text: &str, state: &str) -> Vec<(u16, bool, String)> {
    let lines = text.lines().skip(1);
    lines
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let (address, port) = fields.get(1)?.rsplit_once(':')?;
            if *fields.get(3)? != state {
                return None;
            }
            // The kernel writes 127.0.0.1 turned round, and ::1 in four parts.
            let here = address.len() == 8 && address.ends_with("7F")
                || address == "00000000000000000000000001000000"
                || address.starts_with("0000000000000000FFFF0000") && address.ends_with("7F");
            let port = u16::from_str_radix(port, 16).ok()?;
            Some((port, !here, fields.get(9)?.to_string()))
        })
        .collect()
}

/// Ports where this machine waits for connections.
pub fn ports() -> Vec<Port> {
    let mut programs = HashMap::new();
    let ids = fs::read_dir("/proc").into_iter().flatten().flatten();
    for id in ids.map(|e| e.path()) {
        let open = fs::read_dir(id.join("fd")).into_iter().flatten().flatten();
        for file in open {
            let target = fs::read_link(file.path()).unwrap_or_default();
            let target = target.to_string_lossy();
            if let Some(socket) = target.strip_prefix("socket:[") {
                let name = read(id.join("comm")).trim().to_string();
                programs.insert(socket.trim_end_matches(']').to_string(), name);
            }
        }
    }
    let mut found = Vec::new();
    for (file, kind, state) in [
        ("tcp", "TCP", "0A"),
        ("tcp6", "TCP", "0A"),
        ("udp", "UDP", "07"),
        ("udp6", "UDP", "07"),
    ] {
        for (port, outside, socket) in waiting(&read(format!("/proc/net/{file}")), state) {
            let program = programs.get(&socket).cloned().unwrap_or_default();
            found.push(Port {
                port,
                kind,
                outside,
                program,
            });
        }
    }
    found.sort();
    found.dedup();
    found
}

#[derive(Debug, Serialize)]
pub struct Updates {
    /// Program that manages the packages, `pacman` for example.
    pub manager: &'static str,
    /// Name and new version.
    pub packages: Vec<(String, String)>,
    pub restart: bool,
}

/// What the system knows to be newer, as of its last look: this does not go to
/// the network. None if no known package manager is here.
pub fn updates() -> Option<Updates> {
    // Codes with which each says "nothing" or "something".
    let known: [(&'static str, &[&str], &[i32]); 3] = [
        ("apt", &["list", "--upgradable"], &[0]),
        ("pacman", &["-Qu"], &[0, 1]),
        (
            "dnf",
            &["--cacheonly", "--quiet", "check-update"],
            &[0, 100],
        ),
    ];
    known.into_iter().find_map(|(manager, args, fine)| {
        let (out, _, code) = tool(manager, args)?;
        fine.contains(&code).then(|| Updates {
            manager,
            packages: out.lines().filter_map(|l| package(manager, l)).collect(),
            restart: needs_restart(),
        })
    })
}

fn package(manager: &str, line: &str) -> Option<(String, String)> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    match (manager, fields.as_slice()) {
        // bash/stable 5.2-3 amd64 [upgradable from: 5.2-2]
        ("apt", [name, version, _, "[upgradable", ..]) => {
            let name = name.split('/').next()?;
            Some((name.to_string(), version.to_string()))
        }
        // bash 5.2-2 -> 5.2-3
        ("pacman", [name, _, "->", version, ..]) => Some((name.to_string(), version.to_string())),
        // bash.x86_64  5.2-3.fc43  updates
        ("dnf", [name, version, _]) => Some((name.to_string(), version.to_string())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_without_counting_guests_twice() {
        let stat = "cpu  10 2 3 80 5 0 0 0 7 1\ncpu0 1 1 1 1\n";
        assert_eq!(processor_time(stat), (100, 85));
        let odd = "42 (a) b (c)) S 1 1 1 0 -1 4 0 0 0 0 7 5 0 0 20 0 1 0 1 1 1";
        assert_eq!(process_time(odd), Some((12, "a) b (c)".to_string())));
    }

    #[test]
    fn a_disk_with_a_space_in_its_name_is_found() {
        assert_eq!(disk_name(r"/mnt/my\040disk"), "/mnt/my disk");
        assert_eq!(disk_name(r"/mnt/ş\\"), r"/mnt/ş\\");
    }

    #[test]
    fn only_ports_for_others_count_as_open_to_others() {
        let tcp = "head\n\
            0: 0100007F:0016 00000000:0000 0A 0:0 0:0 0 0 0 11 1\n\
            1: 00000000:01BB 00000000:0000 0A 0:0 0:0 0 0 0 12 1\n\
            2: 0100007F:1F90 0100007F:9999 01 0:0 0:0 0 0 0 13 1\n\
            3: 00000000000000000000000001000000:0050 0:0 0A 0:0 0:0 0 0 0 14 1\n";
        let found = waiting(tcp, "0A");
        let found: Vec<_> = found.iter().map(|(p, o, _)| (*p, *o)).collect();
        assert_eq!(found, [(22, false), (443, true), (80, false)]);
    }

    #[test]
    fn waiting_updates_are_read_from_each_manager() {
        let pair = |n: &str, v: &str| Some((n.to_string(), v.to_string()));
        let apt = "bash/stable 5.2-3 amd64 [upgradable from: 5.2-2]";
        assert_eq!(package("apt", apt), pair("bash", "5.2-3"));
        assert_eq!(package("apt", "Listing... Done"), None);
        assert_eq!(
            package("pacman", "bash 5.2-2 -> 5.2-3"),
            pair("bash", "5.2-3")
        );
        let dnf = "bash.x86_64    5.2-3.fc43    updates";
        assert_eq!(package("dnf", dnf), pair("bash.x86_64", "5.2-3.fc43"));
    }

    #[test]
    fn the_name_of_a_service_is_never_an_option() {
        assert!(is_unit("ssh.service") && is_unit("getty@tty1.service"));
        for wrong in ["--now.service", "a b.service", "ssh", "a;b.service", ""] {
            assert!(!is_unit(wrong), "{wrong}");
        }
    }
}
