//! The platform an app runs on and the kind of input it is made for.
//!
//! [`Theme`](crate::Theme) starts from [`Platform::current`] and
//! [`Idiom::current`]. Change them, or the settings they fill in, to preview
//! another platform or to follow a different convention.

/// The desktop platform whose conventions widgets follow, such as the order of
/// dialog buttons. Other Unix-like systems use
/// [`Platform::Linux`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Platform {
    /// Microsoft Windows.
    Windows,
    /// Apple macOS.
    MacOs,
    /// Linux and other Unix-like desktops.
    Linux,
}

impl Platform {
    /// Returns the platform the app was built for.
    pub const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        }
    }

    /// Returns where the primary button of a dialog goes. Windows puts it
    /// first, as in WinUI's `ContentDialog`, and macOS last, as in Apple's
    /// guidelines. On Linux it follows the desktop the app runs in: first in
    /// a KDE Plasma session, as Qt's `KdeLayout` does, and last everywhere
    /// else, as in the GNOME guidelines. The desktop comes from
    /// `XDG_CURRENT_DESKTOP` and `KDE_FULL_SESSION`.
    pub fn button_order(self) -> ButtonOrder {
        match self {
            Platform::Windows => ButtonOrder::PrimaryFirst,
            Platform::MacOs => ButtonOrder::PrimaryLast,
            Platform::Linux => {
                let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
                let kde_session = std::env::var_os("KDE_FULL_SESSION").is_some();
                linux_button_order(desktop.as_deref(), kde_session)
            }
        }
    }
}

/// The button order of a Linux desktop, from the value of
/// `XDG_CURRENT_DESKTOP`, a list of names separated by colons, and whether
/// `KDE_FULL_SESSION` is set.
fn linux_button_order(desktop: Option<&str>, kde_session: bool) -> ButtonOrder {
    let kde =
        kde_session || desktop.is_some_and(|d| d.split(':').any(|name| name.eq_ignore_ascii_case("kde")));
    if kde { ButtonOrder::PrimaryFirst } else { ButtonOrder::PrimaryLast }
}

/// The kind of input an app is made for. It decides how large the area is
/// that reacts to a tap, and whether a long press opens a context menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Idiom {
    /// A pointer and a keyboard. Controls react within their drawn shape, and
    /// a secondary click, or a long press of a touch screen, opens a context
    /// menu.
    Desktop,
    /// Fingers. Every control reacts within at least [`Idiom::min_target`],
    /// and any long press opens a context menu.
    Touch,
}

impl Idiom {
    /// Returns the idiom of the target: touch on Android and iOS, desktop
    /// everywhere else.
    pub const fn current() -> Self {
        if cfg!(any(target_os = "android", target_os = "ios")) { Idiom::Touch } else { Idiom::Desktop }
    }

    /// Returns the smallest side of the area that reacts to a press, in
    /// points. Touch uses 44 points, the default control size of iOS in
    /// Apple's guidelines.
    pub const fn min_target(self) -> f32 {
        match self {
            Idiom::Desktop => 0.0,
            Idiom::Touch => 44.0,
        }
    }
}

/// Where the primary button of a dialog goes in its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ButtonOrder {
    /// The primary button comes first and the cancel button last, as on
    /// Windows and KDE.
    PrimaryFirst,
    /// The cancel button comes first and the primary button last, as on macOS
    /// and GNOME.
    PrimaryLast,
}

impl ButtonOrder {
    /// Returns the order in which to lay out `n` buttons listed from the
    /// cancel button to the primary one, as indices into the list.
    pub fn layout(self, n: usize) -> impl Iterator<Item = usize> {
        let reverse = self == ButtonOrder::PrimaryFirst;
        (0..n).map(move |i| if reverse { n - 1 - i } else { i })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_first_reverses_the_row() {
        let order: Vec<_> = ButtonOrder::PrimaryFirst.layout(3).collect();
        assert_eq!(order, [2, 1, 0]);
        let order: Vec<_> = ButtonOrder::PrimaryLast.layout(3).collect();
        assert_eq!(order, [0, 1, 2]);
        assert_eq!(ButtonOrder::PrimaryFirst.layout(1).collect::<Vec<_>>(), [0]);
    }

    #[test]
    fn kde_puts_the_primary_button_first() {
        assert_eq!(linux_button_order(Some("KDE"), false), ButtonOrder::PrimaryFirst);
        assert_eq!(linux_button_order(Some("X-Cinnamon:kde"), false), ButtonOrder::PrimaryFirst);
        assert_eq!(linux_button_order(None, true), ButtonOrder::PrimaryFirst);
        assert_eq!(linux_button_order(Some("ubuntu:GNOME"), false), ButtonOrder::PrimaryLast);
        assert_eq!(linux_button_order(Some("KDEish"), false), ButtonOrder::PrimaryLast);
        assert_eq!(linux_button_order(None, false), ButtonOrder::PrimaryLast);
    }
}
