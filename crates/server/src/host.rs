//! What the program sets up on this computer, all in the home folder and
//! without administrator rights: an entry in the application menu and a
//! service that starts with the computer.

#[cfg(feature = "page")]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use cortex_privd::SOCKET;
use cortex_privd::account::{self, is_apart};
use cortex_privd::ask::ask;
use serde_json::json;

pub const UNIT: &str = "cortex-server.service";
const ENTRY: &str = "cortex-server.desktop";
#[cfg(feature = "page")]
pub(crate) const ICON: &[u8] = include_bytes!("../../gui/icons/128x128.png");

#[derive(Clone)]
pub struct Host {
    /// `~/.local/share`
    data: PathBuf,
    /// `~/.config`
    config: PathBuf,
    program: PathBuf,
}

fn base(variable: &str, fallback: &str) -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os(variable).map(PathBuf::from)
        && dir.is_absolute()
    {
        return Ok(dir);
    }
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(Path::new(&home).join(fallback))
}

impl Host {
    pub fn from_env() -> Result<Self> {
        Ok(Self::new(
            base("XDG_DATA_HOME", ".local/share")?,
            base("XDG_CONFIG_HOME", ".config")?,
            std::env::current_exe()?,
        ))
    }

    pub fn new(data: PathBuf, config: PathBuf, program: PathBuf) -> Self {
        Self {
            data,
            config,
            program,
        }
    }

    /// Where programs of this user keep data.
    pub fn data(&self) -> &Path {
        &self.data
    }

    /// Where the file manager begins.
    pub fn home(&self) -> Option<PathBuf> {
        std::env::var_os("HOME").map(PathBuf::from)
    }

    /// What the owner types to give the agent administrator rights. The helper
    /// lies beside this program.
    pub fn admin_command(&self) -> String {
        let helper = self.program.with_file_name("cortex-privd");
        let helper = helper.display().to_string();
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"/._-".contains(&b);
        if helper == "/usr/bin/cortex-privd" {
            "sudo cortex-privd on".into()
        } else if helper.bytes().all(plain) {
            format!("sudo {helper} on")
        } else {
            format!("sudo '{}' on", helper.replace('\'', "'\\''"))
        }
    }

    /// The program with the windows, where it was installed too.
    #[cfg(feature = "page")]
    fn window(&self) -> Option<PathBuf> {
        let beside = self.program.with_file_name("cortex-app");
        // A package keeps it here, so that it can lie next to the package of
        // the desktop, which has the same program.
        let own = self.program.parent()?.parent()?;
        let own = own.join("lib/cortex-server/cortex-app");
        [beside, own].into_iter().find(|path| path.is_file())
    }

    /// Open the window on this server. False when there is none, or when it
    /// cannot be drawn here, for example without a graphics card. `key` is
    /// passed on where the window cannot read it itself.
    #[cfg(feature = "page")]
    pub fn open_window(&self, data: &Path, port: u16, key: Option<&str>) -> bool {
        // It ends within this time when it finds no way to draw.
        const LOOKS: u32 = 30;
        const PAUSE: std::time::Duration = std::time::Duration::from_millis(100);
        let Some(window) = self.window() else {
            return false;
        };
        let started = Command::new(window)
            .arg("--server")
            .env("CORTEX_SERVER_DATA", data)
            .env("CORTEX_SERVER_PORT", port.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut window) = started else {
            return false;
        };
        // Not as a variable or an argument: other programs can read these.
        if let Some(mut input) = window.stdin.take()
            && input.write_all(key.unwrap_or_default().as_bytes()).is_err()
        {
            return false;
        }
        for _ in 0..LOOKS {
            match window.try_wait() {
                Ok(None) => std::thread::sleep(PAUSE),
                Ok(Some(end)) => return end.success(),
                Err(_) => return false,
            }
        }
        true
    }

    pub fn default_data_dir(&self) -> PathBuf {
        if account::owner().is_some() {
            return account::DATA.into();
        }
        self.data.join("cortex-server")
    }

    fn unit_path(&self) -> PathBuf {
        self.config.join("systemd/user").join(UNIT)
    }

    fn entry_path(&self) -> PathBuf {
        self.data.join("applications").join(ENTRY)
    }

    /// Desktops run what is here when their user logs in.
    fn autostart_path(&self) -> PathBuf {
        self.config.join("autostart").join(ENTRY)
    }

    fn icon_path(&self) -> PathBuf {
        self.data
            .join("icons/hicolor/128x128/apps/cortex-server.png")
    }

    /// Path of the program for the two files below, which both read `%` and
    /// quotes in their own way. An unusual path is refused, not guessed.
    fn quoted_program(&self) -> Result<String> {
        let path = self.program.to_str().context("program path is not text")?;
        if path.contains(['"', '\\', '%', '$', '`']) || path.contains(char::is_control) {
            bail!("move the program to a folder without special characters: {path}");
        }
        Ok(format!("\"{path}\""))
    }

    /// Put the program into the application menu.
    #[cfg(feature = "page")]
    pub fn add_menu_entry(&self) -> Result<PathBuf> {
        let entry = menu_entry(&self.quoted_program()?);
        write(&self.icon_path(), ICON)?;
        write(&self.entry_path(), entry.as_bytes())?;
        Ok(self.entry_path())
    }

    pub fn has_user_services(&self) -> bool {
        if is_apart() {
            return true;
        }
        // Fails where systemd does not run, for example in most containers.
        systemctl(&["show-environment"]).is_ok()
    }

    pub fn has_service(&self) -> bool {
        self.unit_path().is_file()
    }

    pub fn starts_at_boot(&self) -> bool {
        if account::owner().is_some() {
            let mut asked = Command::new("systemctl");
            return run(asked.args(["is-enabled", account::SERVICE])).is_ok();
        }
        self.has_service() && systemctl(&["is-enabled", UNIT]).is_ok()
    }

    /// The service file is written in both cases: it also says that the choice
    /// was made, so a server that was told not to start by itself stays so.
    pub fn set_start_at_boot(&self, on: bool) -> Result<()> {
        if is_apart() {
            if !on {
                self.set_page_at_start(false)?;
            }
            let asked = json!({ "do": "autostart", "on": on });
            let answer = ask(Path::new(SOCKET), &asked, |_| {})?;
            return match answer["error"].as_str() {
                Some(why) => bail!("{why}"),
                None => Ok(()),
            };
        }
        write(&self.unit_path(), self.unit()?.as_bytes())?;
        systemctl(&["daemon-reload"])?;
        if !on {
            self.set_page_at_start(false)?;
            return systemctl(&["disable", UNIT]);
        }
        systemctl(&["enable", UNIT])?;
        // Without this the service would wait for the owner to log in.
        // systemd lets everybody set it for themselves.
        run(Command::new("loginctl").arg("enable-linger"))
            .context("the service starts when you log in, but not before")
    }

    fn unit(&self) -> Result<String> {
        let program = self.quoted_program()?;
        Ok(format!(
            "[Unit]\n\
             Description=Cortex Server\n\
             ConditionPathExists={}\n\n\
             [Service]\n\
             ExecStart={program} serve\n\
             Restart=on-failure\n\
             RestartSec=5\n\
             MemoryMax=512M\n\
             NoNewPrivileges=yes\n\
             LockPersonality=yes\n\
             RestrictRealtime=yes\n\
             UMask=0077\n\n\
             [Install]\n\
             WantedBy=default.target\n",
            program.trim_matches('"')
        ))
    }

    /// The program was moved, or replaced by the other package.
    pub fn refresh_service(&self) -> Result<()> {
        let unit = self.unit()?;
        if std::fs::read_to_string(self.unit_path())? != unit {
            write(&self.unit_path(), unit.as_bytes())?;
            systemctl(&["daemon-reload"])?;
        }
        Ok(())
    }

    pub fn opens_page_at_start(&self) -> bool {
        self.autostart_path().is_file()
    }

    /// Whether the page opens when the owner logs in on this computer. The
    /// service itself never opens anything.
    pub fn set_page_at_start(&self, on: bool) -> Result<()> {
        if !on {
            return remove_file(&self.autostart_path());
        }
        if !cfg!(feature = "page") {
            bail!("this server was installed without its page");
        }
        if !self.starts_at_boot() {
            bail!("the server does not start with the computer");
        }
        let entry = menu_entry(&self.quoted_program()?);
        write(&self.autostart_path(), entry.as_bytes())
    }

    pub fn start_service(&self) -> Result<()> {
        systemctl(&["start", UNIT])
    }

    pub fn stop_service(&self) -> Result<()> {
        systemctl(&["stop", UNIT])
    }

    /// From now on it does not start with the computer.
    pub fn remove_service(&self) -> Result<()> {
        if self.has_service() {
            systemctl(&["disable", "--now", UNIT])?;
            remove_file(&self.unit_path())?;
            let _ = systemctl(&["daemon-reload"]);
        }
        Ok(())
    }

    /// Take everything back that this type has set up. The data stays.
    pub fn remove(&self) -> Result<()> {
        self.remove_service()?;
        for path in [self.autostart_path(), self.entry_path(), self.icon_path()] {
            remove_file(&path)?;
        }
        let _ = systemctl(&["daemon-reload"]);
        Ok(())
    }
}

/// Text of the entry in the application menu.
pub fn menu_entry(program: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Cortex Server\n\
         Comment=Start the Cortex server and open it\n\
         Comment[tr]=Cortex sunucusunu başlatır ve açar\n\
         Exec={program} open\n\
         Icon=cortex-server\n\
         Terminal=false\n\
         Categories=Development;\n"
    )
}

fn remove_file(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| format!("cannot remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

fn write(path: &Path, content: &[u8]) -> Result<()> {
    let dir = path.parent().context("no folder")?;
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let file = tempfile::Builder::new().tempfile_in(dir)?;
    std::fs::write(file.path(), content)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o644))?;
    file.persist(path)
        .with_context(|| format!("cannot write {}", path.display()))?;
    Ok(())
}

fn systemctl(args: &[&str]) -> Result<()> {
    run(Command::new("systemctl").arg("--user").args(args))
}

fn run(command: &mut Command) -> Result<()> {
    let output = command
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("cannot run {}", command.get_program().display()))?;
    if !output.status.success() {
        bail!(
            "{}: {}",
            command.get_program().display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// Whether a browser can be shown to the person who runs this.
pub fn has_desktop() -> bool {
    ["WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .any(|v| std::env::var_os(v).is_some_and(|v| !v.is_empty()))
}

pub fn open_browser(address: &str) -> Result<()> {
    run(Command::new("xdg-open").arg(address))
}
