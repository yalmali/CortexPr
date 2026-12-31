//! Uses the window as a person with a screen reader does: finds buttons and
//! fields by their names, presses them, and reads what is on the screen.

use std::time::{Duration, Instant};

use cortex_core::CorePaths;
use rust_glass::accessibility::{Action, Node, Role};
use rust_glass::input::Event;

use super::Screen;
use crate::shell::{Page, Shell};

pub struct Hand {
    pub head: Screen,
    pub shell: Shell,
    pub folder: tempfile::TempDir,
}

fn is_field(role: Role) -> bool {
    use Role::{MultilineTextInput, PasswordInput, SearchInput, TextInput};
    matches!(
        role,
        MultilineTextInput | PasswordInput | SearchInput | TextInput
    )
}

impl Hand {
    /// None, and a line that says so, where there is no graphics card.
    pub fn new(page: Page) -> Option<Self> {
        let folder = tempfile::tempdir().unwrap();
        let mut head = Screen::new()?;
        let mut shell = Shell::new(CorePaths::new(folder.path().join("cortex")), page).unwrap();
        super::choose_text(&mut shell);
        super::speak();
        shell.downloads = folder.path().to_path_buf();
        head.ctx.set_accessibility(true);
        rust_glass::App::setup(&mut shell, &mut head.ctx);
        Some(Self {
            head,
            shell,
            folder,
        })
    }

    pub fn step(&mut self, events: &[Event]) {
        self.head.step(&mut self.shell, 1.0 / 60.0, events);
    }

    fn all(&self) -> String {
        let nodes = self.head.ctx.access_nodes();
        nodes
            .iter()
            .map(|n| format!("{:?} {:?} {:?}\n", n.role, n.label, n.value))
            .collect()
    }

    /// What is drawn last lies on top, so that is looked at first.
    fn until<T>(&mut self, what: &str, find: impl Fn(&Node) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            self.step(&[]);
            if let Some(found) = self.head.ctx.access_nodes().iter().rev().find_map(&find) {
                return found;
            }
            assert!(Instant::now() < end, "{what} is not there:\n{}", self.all());
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    /// What somebody who cannot see it, or cannot point well, would miss: a
    /// thing to use without a name, or one smaller than 24 by 24 points
    /// (WCAG 2.2, 4.1.2 and 2.5.8).
    pub fn faults(&self, place: &str) -> Vec<String> {
        const LEAST: f32 = 23.9;
        let nodes = self.head.ctx.access_nodes();
        let used = nodes
            .iter()
            .filter(|n| n.role.clickable() || is_field(n.role) || n.role == Role::Slider);
        let mut faults = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for node in used {
            if !seen.insert(node.id) {
                faults.push(format!("{place}: two things are {:?}", node.label));
            }
            let size = node.rect.size();
            let what = format!("{place}: {:?} {:?} {size:?}", node.role, node.label);
            if node.label.trim().is_empty() {
                faults.push(format!("{what} has no name"));
            }
            // A link stands in a line of text, which the rule leaves out.
            if node.role != Role::Link && (size.x < LEAST || size.y < LEAST) {
                faults.push(format!("{what} is too small"));
            }
        }
        faults
    }

    /// Wait until this text is somewhere on the screen.
    pub fn sees(&mut self, text: &str) {
        self.until(text, |n| {
            let value = n.value.as_deref().unwrap_or("");
            (n.label.contains(text) || value.contains(text)).then_some(())
        });
    }

    pub fn is_seen(&self, text: &str) -> bool {
        let mut nodes = self.head.ctx.access_nodes().iter();
        nodes.any(|n| n.label.contains(text))
    }

    /// Wait until this text is gone.
    pub fn misses(&mut self, text: &str) {
        let end = Instant::now() + Duration::from_secs(20);
        while self.is_seen(text) {
            assert!(
                Instant::now() < end,
                "{text} is still there:\n{}",
                self.all()
            );
            self.step(&[]);
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    /// What is still read would move the button between looking and pressing.
    /// Some work, such as an answer that is being written, takes longer.
    fn settles(&mut self) {
        let end = Instant::now() + Duration::from_secs(1);
        while self.shell.work.is_busy() && Instant::now() < end {
            self.step(&[]);
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    pub fn press(&mut self, name: &str) {
        self.settles();
        let id = self.until(name, |n| {
            let can = !matches!(n.role, Role::Label | Role::Heading);
            let can = can && !is_field(n.role);
            (n.label == name && can && !n.disabled).then_some(n.id)
        });
        self.step(&[Event::Access(id, Action::Click)]);
        self.step(&[]);
    }

    pub fn types(&mut self, field: &str, text: &str) {
        let id = self.until(field, |n| {
            (n.label == field && is_field(n.role)).then_some(n.id)
        });
        self.step(&[Event::Access(id, Action::SetValue(text.into()))]);
        self.step(&[]);
    }
}
