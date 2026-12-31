<div align="center">
  <img src="https://raw.githubusercontent.com/MasterKPG/rust-glass/main/media/header.png" alt="rust-glass" width="100%">
</div>

<h3 align="center">Liquid Glass controls for Rust, drawn on the GPU</h3>

<div align="center">

[![Crates.io][crates-badge]][crates-url]
[![Docs.rs][docs-badge]][docs-url]
[![License][license-badge]][license-url]
[![Tests][tests-badge]][tests-url]

**[Glass Studio](#glass-studio) · [Guide][guide] · [API docs][docs-url] · [Roadmap][roadmap] · [Changelog][changelog]**

</div>

[crates-badge]: https://img.shields.io/crates/v/rust-glass.svg
[crates-url]: https://crates.io/crates/rust-glass
[docs-badge]: https://img.shields.io/docsrs/rust-glass
[docs-url]: https://docs.rs/rust-glass
[license-badge]: https://img.shields.io/crates/l/rust-glass.svg
[license-url]: #license
[tests-badge]: https://img.shields.io/github/actions/workflow/status/MasterKPG/rust-glass/release.yml?branch=main&label=tests
[tests-url]: https://github.com/MasterKPG/rust-glass/actions/workflows/release.yml
[guide]: https://github.com/MasterKPG/rust-glass/blob/main/crates/rust-glass/GUIDE.md
[roadmap]: https://github.com/MasterKPG/rust-glass/blob/main/ROADMAP.md
[changelog]: https://github.com/MasterKPG/rust-glass/blob/main/CHANGELOG.md

rust-glass is a UI framework that draws controls in the style of Apple's Liquid Glass. Glass bends, blurs and tints whatever is behind it, including other glass, and every control moves on springs. The API is immediate mode, like egui. It runs on Windows, macOS and Linux through wgpu.

**The project is early. Expect breaking changes between minor versions.**

The tab bar selection lifts into a clear blob while you drag it:

![Dragging the tab bar selection](https://raw.githubusercontent.com/MasterKPG/rust-glass/main/preview/tabs.gif)

A button pinches into a drop that swells into its menu, and the menu flows back into it:

![A menu flowing out of its button and back](https://raw.githubusercontent.com/MasterKPG/rust-glass/main/preview/menu.gif)

The slider thumb turns into a lens and stretches with the motion:

![Dragging a slider](https://raw.githubusercontent.com/MasterKPG/rust-glass/main/preview/slider.gif)

The + button splits into drops that pull apart and fuse again:

![The + button splitting into drops](https://raw.githubusercontent.com/MasterKPG/rust-glass/main/preview/split.gif)

More pictures are in the [preview folder](https://github.com/MasterKPG/rust-glass/tree/main/preview).

## Glass Studio

Glass Studio is the companion app of rust-glass. Try every component live, copy the code that draws it, and design your own glass.

```bash
git clone https://github.com/MasterKPG/rust-glass
cd rust-glass
cargo run --release -p glass-studio
```

It needs Rust 1.92 or newer.

**Browse the components.** Every one has a tile that is drawn live, sorted into groups, with a search field above them.

![The components of rust-glass as live tiles in Glass Studio](https://raw.githubusercontent.com/MasterKPG/rust-glass/main/preview/glass-studio.jpg)

**Copy the code.** A tile opens on the component at full size, ready to use in light and dark, with desktop and touch behavior. Below it are the code that draws it, to select or copy, and a list of its modifiers.

![A button in Glass Studio above the code that draws it](https://raw.githubusercontent.com/MasterKPG/rust-glass/main/preview/glass-studio-code.jpg)

**Design the glass.** The studio page has a slider for every number of the glass materials and the settings of the theme, and shows each change on real controls. It exports the result as a Rust file for your project, and loads such a file back.

![The studio page with a clear lens and the sliders of its material](https://raw.githubusercontent.com/MasterKPG/rust-glass/main/preview/lab-clear.jpg)

## Features

- Glass that samples what is drawn below it, other glass included, and bends, blurs, tints and splits the colors of it at the edge
- Shapes in one glass container that merge like drops of water, split off each other and part with a ripple
- Every value on a spring: animations can be interrupted at any time and look the same at any frame rate
- Thumbs that stretch with their speed, menus that grow out of their button and flow back into it, and elements that morph from one view into another
- Small glass that measures what is behind it and turns light or dark
- The iOS 27 transparency setting, from clear to tinted, and settings for reduced transparency, reduced motion and increased contrast
- Desktop and touch idioms from one API: 44 point touch targets and long press with the touch idiom, dialog buttons in the order of the platform
- Draws only the parts of the window that changed; an idle window uses no CPU
- Large blurred glass drawn at half resolution, and glass quality that steps down by itself when the GPU cannot keep up
- A frame budget checked in CI on every push to the development branch
- Keyboard focus and screen readers through [AccessKit](https://accesskit.dev)
- Text fields with undo, redo and input methods
- Date and time pickers with names in any language, a week that starts on any day, and 24 or 12 hours
- Drag and drop, and reorderable lists
- Lists of any length that only lay out the visible rows
- A window minimum size worked out from the content, so nothing is pushed out of its panel

Widgets: buttons, button groups, split button, slider, stepper, drag value, switch, checkbox, radio button, segmented control, tab bar, page dots, text fields, menus, combo box, context menu, color picker, wheel picker, date and time pickers, progress bar, gauge, spinner, tooltip, toast, alert, modal, sheet, window, panel, navigation list, settings row, swipe actions, scroll area, drag source, drop zone, reorderable list, collapsing section, table, card, image and link.

## Performance

Measured with `--bench` on an Intel UHD integrated GPU (i5-1345U, Vulkan) at 1770 by 1170 pixels:

| | |
|---|---|
| UI code of a frame | 0.14 to 0.40 ms |
| A page drawn in full | 3.4 to 4.8 ms of GPU time, in 3 passes |
| A frame with nothing new on screen | about 0.5 ms of GPU time |
| A menu opening | 2.4 ms of GPU time per frame on average |
| A sheet opening | 4.9 ms of GPU time per frame on average |
| Heap allocations of the UI code in a frame | 8 to 32 |
| An idle window | no frames drawn and no CPU used |

## Learn rust-glass

- [Set up a project](https://github.com/MasterKPG/rust-glass/blob/main/crates/rust-glass/GUIDE.md#set-up-a-project) and [the app loop](https://github.com/MasterKPG/rust-glass/blob/main/crates/rust-glass/GUIDE.md#the-app-loop)
- [Layout](https://github.com/MasterKPG/rust-glass/blob/main/crates/rust-glass/GUIDE.md#layout), [widgets](https://github.com/MasterKPG/rust-glass/blob/main/crates/rust-glass/GUIDE.md#widgets) and [menus, dialogs and windows](https://github.com/MasterKPG/rust-glass/blob/main/crates/rust-glass/GUIDE.md#menus-dialogs-and-windows)
- [Theme](https://github.com/MasterKPG/rust-glass/blob/main/crates/rust-glass/GUIDE.md#theme), [materials](https://github.com/MasterKPG/rust-glass/blob/main/crates/rust-glass/GUIDE.md#materials) and [how the glass is drawn](https://github.com/MasterKPG/rust-glass/blob/main/crates/rust-glass/GUIDE.md#how-the-glass-is-drawn)
- [Your own widgets](https://github.com/MasterKPG/rust-glass/blob/main/crates/rust-glass/GUIDE.md#custom-painting-and-your-own-widgets) and [animation](https://github.com/MasterKPG/rust-glass/blob/main/crates/rust-glass/GUIDE.md#animation-and-repainting)
- [Testing without a window](https://github.com/MasterKPG/rust-glass/blob/main/crates/rust-glass/GUIDE.md#testing-without-a-window)
- [Glass Studio](#glass-studio), with every component next to its code
- The [API reference](https://docs.rs/rust-glass) on docs.rs

## Install

You need Rust 1.90 or newer and a GPU with Vulkan, DirectX 12 or Metal.

```bash
cargo add rust-glass
```

To try the version in development: `cargo add rust-glass --git https://github.com/MasterKPG/rust-glass --branch dev`.

## Example

```rust
use rust_glass::prelude::*;

struct Hello {
    volume: f32,
    wifi: bool,
}

impl App for Hello {
    fn update(&mut self, ctx: &mut Context, _: &FrameInfo) {
        // Glass needs something behind it to bend.
        let screen = ctx.screen;
        ctx.background().gradient(screen.expand(64.0), 0.0, Color::INDIGO, Color::ORANGE, vec2(0.5, 0.5));

        let panel = Rect::from_center_size(screen.center(), vec2(360.0, 220.0));
        Panel::new("main", panel).padding(22.0).show(ctx, |ui| {
            ui.heading("Hello");
            ui.slider(&mut self.volume, 0.0..=1.0);
            ui.toggle(&mut self.wifi, "Wi-Fi");
            if ui.prominent_button("Reset").clicked() {
                self.volume = 0.5;
            }
        });
    }
}

fn main() -> Result<(), String> {
    run(Options::default(), Hello { volume: 0.3, wifi: true })
}
```

## Showcase

The showcase puts the components to work: pages of controls, lists and settings, a music player, an inbox and a calendar.

```bash
cargo run --release -p showcase
```

Pick a wallpaper in the sidebar, or drop an image on the window to use it. The flags below work for both apps. To render every page to PNG without a window and print timings, run `cargo run --release -p showcase -- --capture captures`. `--bench FILE` writes the frame budget of every page and of a set of interactions, and `--compare BASE HEAD` fails when HEAD is over the limits: 25 percent for the time of all pages, 40 percent for a single page, 60 percent for captured pixels and 15 percent for the other counts.

## Platforms

- Windows: tested by hand on Vulkan and DirectX 12.
- macOS (Metal) and Linux (Vulkan): every push runs the tests and renders every page in CI. The renders match Windows except for the text, which uses each platform's own font.
- Screen readers: tested with Windows UI Automation. VoiceOver and Orca have not been tried yet.

A renderer that draws egui apps with glass widgets is planned, see the [roadmap](https://github.com/MasterKPG/rust-glass/blob/main/ROADMAP.md#egui-integration).

Contributions are not open.

## License

MIT or Apache-2.0, at your option: [LICENSE-MIT](https://github.com/MasterKPG/rust-glass/blob/main/LICENSE-MIT), [LICENSE-APACHE](https://github.com/MasterKPG/rust-glass/blob/main/LICENSE-APACHE).

The photo wallpapers of the example apps come from Unsplash under the Unsplash License, credited in [examples/support/wallpapers/CREDITS.md](https://github.com/MasterKPG/rust-glass/blob/main/examples/support/wallpapers/CREDITS.md). They are not part of the crate.

rust-glass is an independent project, not affiliated with Apple. It contains no Apple code, fonts, icons or images.
