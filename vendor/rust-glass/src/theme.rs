//! Appearance and accessibility settings shared by every widget.

use crate::color::Color;
use crate::material::Material;
use crate::platform::{ButtonOrder, Idiom, Platform};
use crate::text::{TextStyle, Weight};
use crate::widgets::date_picker::DateStyle;

/// Appearance and accessibility settings. Change them through
/// [`Context::theme`](crate::Context::theme) at any time.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// Dark appearance of content and glass.
    pub dark: bool,
    /// Color of prominent buttons, selections and focus rings.
    pub accent: Color,
    /// How tinted glass is, from 0 (clearest) to 1 (fully tinted). This is
    /// the system wide transparency setting of iOS 27. The material presets
    /// are tuned for [`Theme::DEFAULT_GLASS_TINT`].
    pub glass_tint: f32,
    /// Lets small glass elements switch between light and dark with what is
    /// behind them. Off by default: the glass of iOS 27 follows the appearance.
    pub adaptive: bool,
    /// Makes glass nearly opaque.
    pub reduce_transparency: bool,
    /// Replaces bouncy springs with short, calm ones and turns off stretching.
    pub reduce_motion: bool,
    /// Strengthens outlines and edges.
    pub increase_contrast: bool,

    /// The platform whose conventions widgets follow.
    /// [`Theme::set_platform`] also fills in the settings that depend on it.
    pub platform: Platform,
    /// The kind of input the app is made for.
    pub idiom: Idiom,
    /// Where the primary button of an alert goes.
    pub button_order: ButtonOrder,
    /// How long a press is held before it opens a context menu, in seconds.
    pub long_press: f32,
    /// Names of the months and days, the first day of the week and the clock
    /// of the date and time pickers.
    pub dates: DateStyle,

    /// Material of controls and bars.
    pub regular: Material,
    /// Material of clear buttons over media.
    pub clear: Material,
    /// Material of menus, sheets, windows and panels.
    pub thick: Material,
    /// Material of a lifted slider, switch or segment thumb.
    pub lens: Material,
    /// Material of the lifted tab bar selection.
    pub blob: Material,
    /// Material that bends the tab labels under the lifted selection.
    pub blob_labels: Material,

    /// Height of buttons and fields, in points.
    pub control_height: f32,
    /// Default gap between widgets, in points.
    pub spacing: f32,
    /// Font size of body text.
    pub body_size: f32,
    /// Font size of captions.
    pub caption_size: f32,
    /// Font size of headings.
    pub title_size: f32,
    /// Fonts of large titles and bars.
    pub typography: Typography,
}

/// Fonts of large titles and bars. Sizes and places follow iOS 27; the
/// weights are yours to choose. The defaults were measured on an iPhone with
/// Bold Text turned on, so they are about one step heavier than iOS without
/// it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Typography {
    /// The [`LargeTitle`](crate::prelude::LargeTitle).
    pub large_title: TextStyle,
    /// The line below a large title.
    pub large_subtitle: TextStyle,
    /// The title in a navigation bar.
    pub bar_title: TextStyle,
    /// The line below the title in a navigation bar.
    pub bar_subtitle: TextStyle,
    /// Text on bar buttons.
    pub bar_label: TextStyle,
    /// The hint in a search field on a bar.
    pub search_hint: TextStyle,
}

impl Typography {
    /// The weights measured on iOS 27 with Bold Text on.
    pub const DEFAULT: Typography = Typography {
        large_title: TextStyle::new(34.0).weight(Weight::Heavy),
        large_subtitle: TextStyle::new(15.0),
        bar_title: TextStyle::new(17.0).weight(Weight::Bold),
        bar_subtitle: TextStyle::new(12.0),
        bar_label: TextStyle::new(17.0).weight(Weight::Semibold),
        search_hint: TextStyle::new(17.0).weight(Weight::Medium),
    };
}

impl Default for Typography {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            dark: false,
            accent: Color::BLUE,
            glass_tint: Theme::DEFAULT_GLASS_TINT,
            adaptive: false,
            reduce_transparency: false,
            reduce_motion: false,
            increase_contrast: false,
            platform: Platform::current(),
            idiom: Idiom::current(),
            button_order: Platform::current().button_order(),
            long_press: Theme::DEFAULT_LONG_PRESS,
            dates: DateStyle::DEFAULT,
            regular: Material::REGULAR,
            clear: Material::CLEAR,
            thick: Material::THICK,
            lens: Material::LENS,
            blob: Material::BLOB,
            blob_labels: Material::BLOB_LABELS,
            control_height: 36.0,
            spacing: 10.0,
            body_size: 14.0,
            caption_size: 12.0,
            title_size: 24.0,
            typography: Typography::DEFAULT,
        }
    }
}

impl Theme {
    /// The default of [`Theme::glass_tint`], between clear and tinted.
    pub const DEFAULT_GLASS_TINT: f32 = 0.35;
    /// The default of [`Theme::long_press`]: the 0.5 seconds of
    /// `UILongPressGestureRecognizer`, also used by Flutter.
    pub const DEFAULT_LONG_PRESS: f32 = 0.5;

    /// Switches to the conventions of `platform`, including its
    /// [`Theme::button_order`].
    pub fn set_platform(&mut self, platform: Platform) {
        self.platform = platform;
        self.button_order = platform.button_order();
    }

    /// How tinted glass is with the current settings, from 0 to 1.
    pub(crate) fn tint_amount(&self) -> f32 {
        if self.reduce_transparency { 1.0 } else { tint_amount(self.glass_tint) }
    }

    /// How milky the lifted tab bar selection is, from 0 to 1. It is clear
    /// over the lower half of the setting, as other glass keeps its color
    /// there.
    pub(crate) fn tab_blob_veil(&self) -> f32 {
        if self.reduce_transparency { 1.0 } else { self.tint_amount() * 0.75 }
    }

    /// Returns the color of text on the window background.
    pub fn text_color(&self) -> Color {
        if self.dark { Color::gray(0.97) } else { Color::gray(0.04) }
    }
    /// Returns the window background color.
    pub fn background_color(&self) -> Color {
        if self.dark { Color::gray(0.07) } else { Color::gray(0.95) }
    }
}

/// How tinted glass is at a value of [`Theme::glass_tint`], from 0 to 1. As
/// on iOS 27, the lower half of the setting only changes the blur, and the
/// brightness and color of glass change over the upper half.
pub(crate) fn tint_amount(setting: f32) -> f32 {
    (setting * 2.0 - 1.0).clamp(0.0, 1.0)
}

/// How much white the track of a control adds in the dark appearance.
const DARK_TRACK: f32 = 0.083;

/// What a widget is drawn on. It decides the colors of labels and fills.
///
/// Read it from [`Ui::surface`](crate::Ui::surface) when you draw your own
/// widget, so it looks right on content and on glass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Surface {
    /// Directly on app content.
    Content {
        /// The content has the dark appearance.
        dark: bool,
    },
    /// On a glass element.
    Glass {
        /// How dark the glass is, from 0 (light) to 1 (dark).
        dark: f32,
    },
}

impl Surface {
    /// Returns how dark the surface is, from 0 (light) to 1 (dark).
    pub fn darkness(&self) -> f32 {
        match self {
            Surface::Content { dark } => *dark as u32 as f32,
            Surface::Glass { dark } => *dark,
        }
    }
    /// Returns `true` on glass.
    pub fn is_glass(&self) -> bool {
        matches!(self, Surface::Glass { .. })
    }
    /// Returns the color of primary text.
    pub fn text_color(&self) -> Color {
        Color::gray(0.04).lerp(Color::gray(0.99), self.darkness())
    }
    /// Returns the color of less important text.
    pub fn secondary_color(&self) -> Color {
        Color::black(0.52).lerp(Color::white(0.62), self.darkness())
    }
    /// Returns the color of hints and disabled text.
    pub fn tertiary_color(&self) -> Color {
        Color::black(0.30).lerp(Color::white(0.36), self.darkness())
    }
    /// Returns the fill of wells and hovered rows.
    pub fn fill_color(&self) -> Color {
        Color::black(0.085).lerp(Color::white(0.13), self.darkness())
    }
    /// Returns a stronger fill, for selections.
    pub fn strong_fill_color(&self) -> Color {
        Color::black(0.15).lerp(Color::white(0.22), self.darkness())
    }
    /// Returns the color of the empty part of sliders and progress bars. On
    /// content it is fainter than the strong fill: iOS 27 Settings draws 224 on
    /// a white card and 45 on a card of 26.
    pub fn track_color(&self) -> Color {
        match self {
            Surface::Content { dark: true } => Color::white(DARK_TRACK),
            Surface::Content { dark: false } => Color::black(0.122),
            Surface::Glass { .. } => self.strong_fill_color(),
        }
    }
    /// Returns the track of a switch that is off. iOS 27 Calendar draws 189 on
    /// a white card, and white at 0.236 on a dark one.
    pub(crate) fn switch_off_color(&self) -> Color {
        match self {
            Surface::Content { dark: true } => Color::white(0.236),
            Surface::Content { dark: false } => Color::black(0.26),
            Surface::Glass { .. } => self.strong_fill_color(),
        }
    }
    /// Returns the track of a segmented control and its thumb at rest. Both
    /// are clear layers that show what is behind them. The light track is the
    /// tertiary fill of iOS. The light thumb lies on the page itself, with no
    /// track below it: iOS 27 Safari draws 230 on a page of 201. The dark one
    /// lies on the track: 66 on a track of 42 and a page of 26.
    pub(crate) fn segment_colors(&self) -> (Color, Color) {
        let dark = self.darkness();
        let track = Color::rgb(118.0 / 255.0, 118.0 / 255.0, 128.0 / 255.0).alpha(0.12);
        (track.lerp(Color::white(DARK_TRACK), dark), Color::white(0.54).lerp(Color::white(0.11), dark))
    }
    /// Returns the color of separator lines.
    pub fn separator_color(&self) -> Color {
        Color::black(0.10).lerp(Color::white(0.14), self.darkness())
    }
    /// Returns the color of a thumb at rest.
    pub fn thumb_color(&self) -> Color {
        Color::WHITE
    }
}
