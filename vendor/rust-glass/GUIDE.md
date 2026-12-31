# Guide

How to build an app with rust-glass. Every Rust block on this page is compiled by `cargo test`.

To see each component live next to its code and its options, run Glass Studio from a clone of the [repository](https://github.com/MasterKPG/rust-glass): `cargo run --release -p glass-studio`.

- [Set up a project](#set-up-a-project)
- [The app loop](#the-app-loop)
- [Put things on screen](#put-things-on-screen)
- [Layout](#layout)
- [Scrolling and long lists](#scrolling-and-long-lists)
- [Drag and drop](#drag-and-drop)
- [Widgets](#widgets)
- [Menus, dialogs and windows](#menus-dialogs-and-windows)
- [Images and wallpaper](#images-and-wallpaper)
- [Theme](#theme)
- [Materials](#materials)
- [How the glass is drawn](#how-the-glass-is-drawn)
- [Custom painting and your own widgets](#custom-painting-and-your-own-widgets)
- [Animation and repainting](#animation-and-repainting)
- [Keyboard, clipboard and links](#keyboard-clipboard-and-links)
- [Accessibility](#accessibility)
- [Testing without a window](#testing-without-a-window)
- [Common problems](#common-problems)

## Set up a project

You need Rust 1.90 or newer and a GPU with Vulkan, DirectX 12 or Metal.

```bash
cargo new hello-glass
cd hello-glass
cargo add rust-glass
```

Replace `src/main.rs` with:

```rust,no_run
use rust_glass::prelude::*;

struct Hello {
    volume: f32,
    wifi: bool,
}

impl App for Hello {
    fn update(&mut self, ctx: &mut Context, _: &FrameInfo) {
        // Something colorful for the glass to bend.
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
    let options = Options { title: "Hello".into(), size: (640.0, 420.0), ..Default::default() };
    run(options, Hello { volume: 0.3, wifi: true })
}
```

Run it with `cargo run --release`. For debug builds, let Cargo optimize the dependencies. Loading the system fonts and shaping text is slow without it:

```toml
[profile.dev.package."*"]
opt-level = 3
```

## The app loop

Implement `App` for your state and pass it to `run`.

- `setup(&mut self, ctx)` runs once before the first frame. Upload images and change the theme here.
- `images_lost(&mut self, ctx)` runs after the graphics device was reset, for example by a driver update. The window recovers by itself; add your images again here and keep their new ids.
- `update(&mut self, ctx, info)` runs for every frame. It reads input, changes your state and describes the whole screen. When the size of something had to be guessed, it runs again for the same frame without input.
- `file_dropped(&mut self, ctx, path)` runs when a file is dropped on the window.
- `close_requested(&mut self, ctx)` runs when the user closes the window. Return `false` to keep running, for example after `ctx.hide_window()` for an app that lives in the tray. `ctx.show_window()` brings it back.
- `window_created(&mut self, window)` runs once with the `winit` window, for platform calls rust-glass does not make itself. The crate re-exports `winit`.

The API is immediate mode: widgets take a reference to your data, draw it, and return a `Response`. There are no widget objects to keep around and no callbacks.

```rust
use rust_glass::prelude::*;

fn counter(ui: &mut Ui, n: &mut i32) {
    ui.label(&format!("Count: {n}"));
    if ui.button("Add one").clicked() {
        *n += 1;
    }
}
```

The fields of `Options` are `title` and `size` in points, `min_size`, which is `None` to take the minimum size from the content, `vsync`, `low_power`, which prefers the integrated GPU on machines with two, `visible` (false starts the app hidden), `icon` for the window and task bar, and `title_bar_follows_theme` and `title_bar_colors` for the title bar on Windows.

`FrameInfo` holds timings of recent frames (`ui_ms`, `encode_ms`, `gpu`, `interval_ms`) in case you want to show them. These are smoothed, so one slow frame barely moves them. `info.last` has the last frame as measured and `info.peak` the slowest values of the last two seconds, which is what to look at for a hitch. `gpu.gpu_ms` is `None` where the GPU cannot measure time. `gpu.redrawn_px` tells how much of the window the last frame drew again.

Set the environment variable `RUST_GLASS_TRACE` to a file name to have every frame written there, with its timings and the time from input to the frame on screen:

```text
t=46.676 frame ui 0.21 encode 0.70 gpu 1.45 interval 16.6 ms, 3 passes, 486 kpx redrawn, 486 kpx captured, press to present 4.3 ms
```

All lengths are in points. `ctx.screen` is the window, `ctx.pixels_per_point` the number of pixels per point.

## Put things on screen

`ctx` is the window. A `Ui` is a region that hands out space to widgets. You get a `Ui` from one of these:

- `region(ctx, id, rect, |ui| ...)`: a part of the window without a surface of its own. Use it for page content.
- `Panel::new(id, rect).show(ctx, |ui| ...)`: a floating glass panel. Use it for sidebars and toolbars.
- `Window::new(title).show(ctx, |ui| ...)`: a glass window the user can drag and fold.
- `popup`, `modal`, `sheet` and `context_menu`, covered below.

`TabBar::new(..).show_at(ctx, id, center)` places a floating tab bar directly.

Layers are stacked by `Order`: background, content, bars, windows, modals, popups, toasts, tooltips. Within one order, the layer that was clicked last is on top.

Glass shows whatever is drawn below it, so put content in a region and float controls above it. A typical screen is a scrolling page with bars on top:

```rust
use rust_glass::prelude::*;

#[derive(Default)]
struct Mail {
    tab: usize,
    folder: usize,
}

impl App for Mail {
    fn update(&mut self, ctx: &mut Context, _: &FrameInfo) {
        let screen = ctx.screen;
        let side = rect(14.0, 14.0, 220.0, screen.height() - 28.0);
        let main = Rect { min: vec2(side.max.x + 14.0, 0.0), max: screen.max };

        region(ctx, "page", main.shrink2(vec2(20.0, 0.0)), |ui| {
            // Content scrolls below the tab bar and ends above it.
            ScrollArea::new().insets(24.0, 110.0).show(ui, |ui| {
                ui.heading("Inbox");
                for i in 1..=30 {
                    ui.label(&format!("Message {i}"));
                    ui.separator();
                }
            });
        });

        Panel::new("side", side).show(ctx, |ui| {
            nav_list(ui, &mut self.folder, &[(Icon::Mail, "Inbox"), (Icon::Trash, "Trash")]);
        });

        let tabs = [(Icon::Mail, "Mail"), (Icon::Calendar, "Calendar"), (Icon::Search, "Search")];
        let center = vec2(main.center().x, screen.max.y - 60.0);
        TabBar::new(&mut self.tab, &tabs).show_at(ctx, Id::new("tabs"), center);
    }
}
```

A button placed on a glass panel draws as a plain fill, because glass on glass muddies both. For blocks of text or groups of controls inside a page, use `ui.card` instead of glass.

## Layout

A `Ui` places widgets from top to bottom. These change that:

```rust
use rust_glass::prelude::*;

fn layout(ui: &mut Ui) {
    // Side by side, centered vertically.
    ui.horizontal(|ui| {
        ui.button("One");
        ui.button("Two");
    });
    // A row in the middle, and one at the right edge.
    ui.horizontal_centered(|ui| ui.button("Middle"));
    ui.horizontal_right(|ui| ui.button("Right"));

    // Three columns of the same width.
    ui.grid(3, 16.0, |ui, column| {
        ui.label(&format!("Column {column}"));
    });

    // A column of fixed width inside a row.
    ui.horizontal(|ui| {
        ui.vertical(180.0, |ui| {
            ui.strong("Title");
            ui.secondary("Subtitle");
        });
        ui.button("Open");
    });

    ui.padded(vec2(20.0, 10.0), |ui| ui.label("Inset"));
    ui.card(|ui| ui.label("On a card"));
    section(ui, "Title", |ui| {
        ui.label("On a card under a title");
    });
    ui.space(12.0);
    ui.separator();

    // Gap between widgets, from here on in this region.
    ui.spacing = 6.0;
}
```

Flexible items share what is left of a row, or of a column with a fixed height:

```rust
use rust_glass::prelude::*;

fn bar(ui: &mut Ui, query: &mut String) {
    ui.horizontal(|ui| {
        ui.add(Button::icon_only(Icon::ChevronLeft));
        // Takes the room the buttons leave, between 120 and 400 points.
        Fill::new().min(120.0).max(400.0).show(ui, |ui| {
            ui.add(TextEdit::new(query));
        });
        // Pushes the last button to the end of the row.
        ui.spacer();
        ui.add(Button::icon_only(Icon::Share));
    });
}
```

Each flexible item gets an equal share within its own limits. The share is measured in the frame before, and the frame is laid out again before it is shown whenever that measure changes.

### When the window gets smaller

Layout works the way Apple's does: a layout offers each widget the width it has, and the widget takes what it needs within it. Nothing has to be done per widget:

- A widget gets at most the width of its row or column. A button whose label does not fit ends it in an ellipsis, and a segmented control shares what it gets among its segments.
- A row made with `ui.horizontal` goes on in a new line when the next widget does not fit, like SwiftUI's `ViewThatFits` falling back to a layout that fits. Rows in a fixed rectangle, such as `ui.row_in_rect`, stay on one line.
- Text wraps in a column and in a row that goes on in new lines, and ends in an ellipsis in a row of a fixed height. `TextStyle::truncate(width)` keeps any text to one line of that width.
- A `SettingsRow` puts its controls under the title when they do not fit beside it, as iOS does at large text sizes.
- `NavigationBar` and `Toolbar` put the items that do not fit into an overflow menu, and a toolbar search field without room for its hint becomes a round search button.
- Cards, glass panels and `Panel` clip what still does not fit, so nothing reaches past their edges.

`ui.bottom(|ui| ...)` pins content to the bottom of a layout and leaves the space above it to what comes next, so a footer and a list above it never cover each other. Put the list in a `ScrollArea` for windows that are too short for it.

The window takes its minimum size from its content, as macOS does. Every layout adds up the smallest size its widgets take with nothing going out of it, `ui.minimum()`: a button down to its first letter and an ellipsis, wrapping text down to its longest word, a slider down to 80 points, a scroll area down to one row along the way it scrolls. `Panel` and `region` report theirs, and the window works out the smallest size that keeps every one of them at its minimum. It learns from each resize how a panel follows the window, so a sidebar of a fixed width, a page that grows beside it and a bar pinned to the bottom each count as they are.

Set the minimum of a container yourself with `Panel::min_size(size)` or `ui.min_size(size)` inside it. A widget of your own that still works when it gets narrower takes its space with `ui.allocate_min(size, min)`, and one that cannot get narrower with `ui.allocate_fixed(size)`; `ui.allocate(size)` counts only its height. `Options::min_size` replaces all of this with a fixed minimum, and `ctx.report_container(id, rect, min)` adds a container of your own that follows the window.

```rust
use rust_glass::prelude::*;

fn sidebar(ui: &mut Ui, page: &mut usize) {
    ui.bottom(|ui| {
        ui.caption("Footer");
    });
    ScrollArea::new().show(ui, |ui| {
        nav_list(ui, page, &[(Icon::Music, "Player"), (Icon::Mail, "Inbox")]);
    });
}
```

`ui.concentric(rect, minimum)` returns corners for a shape inside a card, a glass panel or a `Panel` that share their center with the corners around it, so nested rounded shapes run parallel. Each corner is worked out on its own: a row across the top of a panel is round where it meets the panel's corners and takes `minimum` at the bottom, as `Corner::Each`. `ui.container_shape(rect, corner)` sets that shape for your own containers.

`ui.available_width()` and `ui.available_height()` tell how much room is left. `ui.in_rect(id, rect, |ui| ...)` ignores the flow and lays out in a rectangle you choose. `ui.align = Align::Center` centers the widgets of a vertical layout.

`ui.add_enabled(condition, |ui| ...)` dims everything inside and blocks input while the condition is false.

Most widgets get their identity from their position in the layout. If widgets come and go, give the changing part its own `in_rect` with a stable id, or the state of the widgets after it moves along (a running animation, keyboard focus, an open menu).

## Scrolling and long lists

`ScrollArea::new()` scrolls vertically, `ScrollArea::horizontal()` sideways and `ScrollArea::both()` on two axes. An area fills the remaining height unless you call `.height(h)`. Two scroll areas in one `Ui` need different ids.

The wheel, a touchpad and a finger on a touch screen all scroll. With `.refresh(&mut refreshing)` a finger can pull the content down to check for something new: `refreshing` turns `true`, a spinner shows, and the content goes back up when you set it to `false`. Offer a key or a button as well, since a mouse cannot pull.

```rust
use rust_glass::prelude::*;

fn scrolling(ui: &mut Ui, photos: &[String], rows: &[String]) {
    // A row of cards. Children sit side by side.
    ScrollArea::horizontal().id("photos").height(140.0).fade_sides(24.0, 24.0).show(ui, |ui| {
        for p in photos {
            ui.button(p);
        }
    });

    // A table wider and taller than the view.
    ScrollArea::both().id("table").height(300.0).content_width(1600.0).show(ui, |ui| {
        ui.label("Wide content");
    });

    // A long list: only the rows in view are laid out.
    ScrollArea::new().id("rows").height(400.0).show_rows(ui, 28.0, rows.len(), |ui, range| {
        for i in range {
            ui.label(&rows[i]);
        }
    });
}
```

The wheel scrolls the innermost area under the pointer that scrolls on that axis. A horizontal row inside a page leaves the vertical wheel to the page and takes sideways swipes. Shift with the wheel scrolls sideways.

`show_rows` takes the height of one row and the number of rows, and calls your closure with the range that is visible, plus one row on each side. Each row has to be exactly that tall. The cost of a frame then depends on the height of the view, not on the length of the list, so a hundred thousand rows scroll as smoothly as ten.

`.fade(top, bottom)` and `.fade_sides(left, right)` dissolve content at the edges, `.insets(top, bottom)` keeps room for floating bars, and `scroll_offset` and `set_scroll_offset` in `widgets::scroll` save and restore the position.

For a readable column in a wide window, give a vertical area the full width and `.content_width(w)`. The column is centered and the scroll bar stays at the edge of the window. `.bar_inset(d)` moves the bar away from the edge. Outside a scroll area, `ui.with_max_width(w, ...)` centers a column the same way.

A widget of your own that scrolls registers its rectangle with `ui.scroll_wheel(id, rect, x, y)`, which cuts it to the clip of the `Ui` and returns the wheel movement it receives.

## Drag and drop

`ui.drag_source(id, payload, |ui| ...)` makes its content draggable. A press lifts the content onto a glass plate and its place in the layout fades. Once the pointer moves a few points, the plate follows it. When the button is let go, the plate keeps the speed it had, flies on to the place of the item and sets down there; the item in the list stays hidden until it has landed. An item that can move from one list to another needs the same id in both, so it lands from where it was let go: give it one with `ui.drag_source_id(Id::new(key), payload, |ui| ...)`, which uses the id as it is. `ui.drop_zone::<P, _>(id, min_size, |ui| ...)` lights up while a payload of type `P` is over it and returns the payload in the frame it is dropped. Escape cancels a drag.

```rust
use rust_glass::prelude::*;

struct Board {
    todo: Vec<String>,
    done: Vec<String>,
}

fn board(ui: &mut Ui, b: &mut Board) {
    ui.horizontal(|ui| {
        ui.vertical(240.0, |ui| {
            for (i, task) in b.todo.iter().enumerate() {
                // The id must follow the item, not its position.
                ui.drag_source(("task", task.as_str()), i, |ui| {
                    ui.button(task);
                });
            }
        });
        let (_, dropped) = ui.drop_zone::<usize, _>("done", vec2(240.0, 200.0), |ui| {
            for task in &b.done {
                ui.label(task);
            }
        });
        if let Some(i) = dropped {
            b.done.push(b.todo.remove(i));
        }
    });
}

fn tasks(ui: &mut Ui, list: &mut Vec<String>) {
    // Drag items up and down to change the order. The others make room.
    ui.reorder("tasks", list, |ui, task| {
        ui.label(task);
    });
}
```

The payload can be any type that is `Clone` and `'static`. Zones only react to their own type, so a list of files and a list of colors on one screen do not mix. For your own drop targets, `ctx.dragged::<P>()`, `ctx.drag_over::<P>(rect)` and `ctx.take_drop::<P>(rect)` are the parts the zone is built from.

Files dropped on the window from outside arrive in `App::file_dropped`.

## Widgets

Most widgets have a short form on `Ui` and a builder with more options, added with `ui.add`.

```rust
use rust_glass::prelude::*;

#[derive(Default)]
struct Form {
    name: String,
    password: String,
    notes: String,
    query: String,
    volume: f32,
    steps: f32,
    balance: f32,
    size: f32,
    count: i32,
    wifi: bool,
    agree: bool,
    choice: usize,
    range: usize,
    quality: usize,
    page: usize,
    row: usize,
    tags: usize,
}

fn form(ui: &mut Ui, f: &mut Form, color: &mut Color, date: &mut Date, time: &mut Time) {
    // Text
    ui.heading("Heading");
    ui.subheading("Subheading");
    ui.label("Body text. Wraps at the width of the region.");
    ui.secondary("Less important");
    ui.caption("Small");

    // Buttons
    ui.horizontal(|ui| {
        ui.button("Regular");
        ui.prominent_button("Primary");
        ui.add(Button::new("Clear").clear());
        ui.add(Button::new("Plain").plain());
        ui.add(Button::new("Delete").icon(Icon::Trash).tinted(Color::RED));
        ui.add(Button::new("Large").large());
        ui.icon_button(Icon::Plus).on_hover_text(ui, "New item");
    });
    if let Some(i) = ButtonGroup::new(&[(Icon::Share, "Share"), (Icon::Copy, "Copy")]).show(ui) {
        println!("clicked {i}");
    }
    let drops = [(Icon::Camera, Color::ORANGE), (Icon::Photo, Color::GREEN)];
    if let Some(i) = SplitButton::new(Icon::Plus, &drops).show(ui) {
        println!("picked {i}");
    }

    // Values
    ui.slider(&mut f.volume, 0.0..=1.0);
    ui.add(Slider::new(&mut f.steps, 0.0..=8.0).step(1.0).width(300.0).tint(Color::PURPLE));
    ui.add(Slider::new(&mut f.balance, -1.0..=1.0).ticks(3));
    ui.add(Stepper::new(&mut f.count, 0..=10));
    ui.add(DragValue::new(&mut f.size).range(0.0..=100.0).speed(0.5).suffix(" pt"));
    ui.color_picker(color);

    // Choices
    ui.toggle(&mut f.wifi, "Wi-Fi");
    ui.checkbox(&mut f.agree, "Agree");
    ui.radio(&mut f.choice, 0, "First");
    ui.radio(&mut f.choice, 1, "Second");
    ui.segmented(&mut f.range, &["Day", "Week", "Month"]);
    ui.add(Segmented::new(&mut f.tags, &["All", "Photos", "Links"]).fit());
    ComboBox::new(&mut f.quality, &["Low", "High"]).width(160.0).show(ui);
    ui.add(PageDots::new(&mut f.page, 4));
    ui.add(WheelPicker::new().column(WheelColumn::new(&mut f.row, 24, |i| format!("{i:02}")).wraps()));

    // Dates and times
    DateTimeRow::new("Starts").date(date).time(time).minute_step(5).show(ui);
    ui.add(DatePicker::new(date));
    ui.add(TimePicker::new(time));

    // Text input
    ui.text_edit(&mut f.name, "Name");
    ui.search_field(&mut f.query, "Search");
    ui.add(TextEdit::new(&mut f.password).hint("Password").password());
    ui.add(TextEdit::new(&mut f.notes).hint("Notes").rows(4).width(400.0));

    // Status
    ui.progress(0.4);
    ui.add(ProgressBar::new(0.4).height(4.0).tint(Color::GREEN).track(Color::gray(0.8)));
    // The label shrinks until it fits inside the ring with the padding to spare.
    ui.add(Gauge::new(0.7, "Battery").size(80.0).thickness(8.0).label_padding(8.0));
    ui.spinner();

    // Grouping
    section(ui, "Network", |ui| {
        SettingsRow::new("Wi-Fi").icon(Icon::Wifi, Color::BLUE).show(ui, |ui| {
            ui.add(Toggle::new(&mut f.wifi));
        });
    });
    ui.collapsing("Details", |ui| {
        ui.label("Hidden until opened");
    });
    table(ui, &["Name", "Size"], &[vec!["readme".into(), "4 KB".into()]]);
}
```

A `Response` tells what happened: `clicked()`, `changed()`, `hovered()`, and fields such as `held`, `double_clicked`, `secondary_clicked`, `delta` and `rect`.

`Icon::ALL` lists the built in icons. They are vectors and stay sharp at any size.

## Bars

`TabBar` can keep an accessory, such as a mini player, and minimize while content scrolls down, as tab bars do on iOS 27. `accessory(height)` keeps room above the bar, and `TabBarResponse::accessory` says where to draw it this frame. `minimize_on_scroll(offset)` shrinks the bar into a round button with the icon of the current tab once the content has scrolled down a little over 70 points, drops the accessory into the row beside it, and expands it again when the content scrolls back up or reaches the top. `search_tab()` makes the last tab a search tab that splits off into a round button at the other end. `search(&mut query, hint)` keeps the search out of the tabs: a round button beside the bar turns into a field over it, and while `TabBarResponse::searching` is `true` you show results in place of the content. Draw a compact form of the accessory once `TabBarResponse::minimized` is past one half.

```rust
use rust_glass::prelude::*;
use rust_glass::widgets::scroll::scroll_offset;

const TABS: [(Icon, &str); 3] = [(Icon::Home, "Home"), (Icon::Music, "Library"), (Icon::Search, "Search")];

fn music(ctx: &mut Context, screen: Rect, tab: &mut usize) {
    let mut offset = 0.0;
    region(ctx, "music", screen, |ui| {
        offset = scroll_offset(ui, "songs").y;
        ScrollArea::new().id("songs").show(ui, |ui| {
            ui.label("Songs");
        });
    });
    let bar = TabBar::new(tab, &TABS)
        .search_tab()
        .accessory(60.0)
        .minimize_on_scroll(offset)
        .show(ctx, Id::new("tabs"), vec2(screen.center().x, screen.max.y - 60.0));
    if let Some(rect) = bar.accessory {
        let compact = bar.minimized > 0.5;
        // Draw the mini player in `rect`, without the skip buttons when compact.
        let _ = (rect, compact);
    }
}
```

`NavigationBar` sits at the top of a screen with a round back button, buttons at the trailing edge and a title. Put a `LargeTitle` first in the scroll area below it and pass its rectangle on: the bar shows its own title once the large title has scrolled under the bar buttons, and a frosted scroll edge in the color of your content covers what scrolls beneath it. `Toolbar` puts round buttons, capsules and a search field along the bottom, each its own piece of glass. Both are measured on iOS 27 Mail. Draw them after the content. In a wide window, `Toolbar::max_width` keeps the row centered at the width you give. `Toolbar::search(&mut query)` turns the search item into a field that opens across the bar with a close button, as in iOS 27 Mail; while `BarResponse::searching` is true, show results instead of your content.

The fonts of large titles and bars come from `ctx.theme.typography`. Sizes follow iOS; choose the weights for your app, for example `ctx.theme.typography.large_title = TextStyle::new(34.0).weight(Weight::Bold)`. The defaults are a step heavier, as measured on a phone with Bold Text on.

```rust
use rust_glass::prelude::*;

const TRAILING: [BarItem<'static>; 2] = [BarItem::Text("Select"), BarItem::Icon(Icon::Ellipsis)];
const TOOLS: [BarItem<'static>; 3] =
    [BarItem::Icon(Icon::Filter), BarItem::Search("Search"), BarItem::Icon(Icon::Compose)];

fn inbox(ctx: &mut Context, screen: Rect) {
    let mut title = Rect::NOTHING;
    region(ctx, "inbox", screen, |ui| {
        // Content starts below the bar buttons and ends above the toolbar.
        ScrollArea::new().insets(16.0 + 44.0, 28.0 + 48.0 + 16.0).show(ui, |ui| {
            title = ui.add(LargeTitle::new("Inbox").subtitle("4 Unread")).rect;
            ui.label("First message");
        });
    });
    let bar = NavigationBar::new("inbox").back(true).title("Inbox").trailing(&TRAILING).large_title(title).show(ctx, screen);
    if bar.clicked == Some(0) {
        // Select was clicked.
    }
    let tools = Toolbar::new("inbox", &TOOLS).show(ctx, screen);
    if tools.clicked == Some(0) {
        // Filter.
    }
}
```

`group` puts several items on one piece of glass, on both bars. The index of each item stays the same:

```rust
use rust_glass::prelude::*;

const VIEW: [BarItem<'static>; 3] =
    [BarItem::Icon(Icon::Layers), BarItem::Icon(Icon::Search), BarItem::Icon(Icon::Plus)];

fn calendar(ctx: &mut Context, screen: Rect) {
    NavigationBar::new("calendar").title("November").trailing(&VIEW).group(0..3).show(ctx, screen);
}
```

## Menus, dialogs and windows

`MenuButton` turns into its menu when clicked. Items do not close it on their own, so close it when one was chosen:

```rust
use rust_glass::prelude::*;

fn options(ui: &mut Ui, sort: &mut usize) {
    let mut close = false;
    let menu = MenuButton::new("Options").icon(Icon::Sliders).show(ui, |ui| {
        for (i, name) in ["Sort by name", "Sort by date"].iter().enumerate() {
            if ui.add(MenuItem::new(name).checked(*sort == i)).clicked() {
                *sort = i;
                close = true;
            }
        }
        ui.separator();
        close |= ui.add(MenuItem::new("Delete").icon(Icon::Trash).destructive()).clicked();
    });
    if close {
        ui.ctx.set_popup(menu.id, false);
    }
}
```

The other overlays take a `&mut bool` that says whether they are open. Call them every frame, also while closed, so they can animate out:

```rust
use rust_glass::prelude::*;

#[derive(Default)]
struct Overlays {
    confirm: bool,
    details: bool,
    inspector: bool,
}

fn overlays(ctx: &mut Context, o: &mut Overlays) {
    // Listed from cancel to primary; the alert lays them out in the
    // platform's order.
    let buttons = ["Cancel", "Delete"];
    let picked = alert(ctx, Id::new("confirm"), &mut o.confirm, "Delete file?", "It is gone for good.", &buttons);
    if picked == Some(1) {
        ctx.toast(Some(Icon::Check), "Deleted");
    }

    // Rises from the bottom edge and can be flicked away.
    sheet(ctx, Id::new("details"), &mut o.details, 460.0, 320.0, |ui| {
        ui.heading("Details");
    });

    Window::new("Inspector").pos(vec2(300.0, 120.0)).width(260.0).open(&mut o.inspector).show(ctx, |ui| {
        ui.label("Drag me by the title. Double click to fold.");
    });
}
```

`modal` is an `alert` with your own content. Escape closes menus, alerts, modals and sheets.

A sheet follows a drag from its grip: a short flick down or a pull past a quarter of its height closes it, and a flick up keeps it open.

`Sheet` is the builder behind `sheet`, with more options: `within(rect)` puts it at the bottom of an area such as a phone sized screen, `gap(0.0)` attaches it to the edge, `opaque()` fills it with a solid color as iOS does at full height, and `from(source)` grows it out of the button that opened it. A toolbar or navigation bar gives the glass of each button with `BarResponse::source`. The glass of the button swells into a card that shows the content of the sheet at a small scale, grows into the sheet, and flows back into the button when the sheet closes, as the New Message sheet does in iOS 27 Mail. The button leaves out its glass and icon while the sheet holds them, and the content takes input once the sheet is in place.

```rust
use rust_glass::prelude::*;

const TOOLS: [BarItem<'static>; 2] = [BarItem::Search("Search"), BarItem::Icon(Icon::Compose)];

fn compose(ctx: &mut Context, screen: Rect, open: &mut bool) {
    let tools = Toolbar::new("inbox", &TOOLS).show(ctx, screen);
    if tools.clicked == Some(1) {
        *open = true;
    }
    let mut sheet = Sheet::new("compose").size(screen.width(), screen.height() - 60.0).within(screen).gap(0.0).opaque();
    if let Some(source) = tools.source(1) {
        sheet = sheet.from(source);
    }
    sheet.show(ctx, open, |ui| {
        ui.heading("New Message");
    });
}
```

`detents` lets a sheet stop at several sizes, as the sheet of iOS 27 Maps does. Drag it from any free spot; a flick goes on to the next size. A small sheet floats over the content, which still takes input. At `Detent::Large` the sheet meets the edges, turns solid and dims what is behind it. The index of the current size is yours to read and set, and `persistent()` keeps the sheet from being dragged away:

```rust
use rust_glass::prelude::*;

const STOPS: [Detent; 3] = [Detent::Height(62.0), Detent::Medium, Detent::Large];

fn places(ctx: &mut Context, open: &mut bool, stop: &mut usize) {
    let bar = *stop == 0;
    Sheet::new("places").detents(&STOPS, stop).persistent().show(ctx, open, |ui| {
        ui.heading("Places");
        if !bar {
            ui.label("Home");
        }
    });
}
```

`confirmation` asks before an action, in a glass panel that grows out of the button that asked, as the delete button of iOS 27 Photos does: the glass of the button pinches into a drop that swells into the panel, with a message above a button for each action, and it flows back into the button when it closes. Open it with `ctx.set_popup(id, true)` and call it every frame. It returns the index of the chosen action; a press outside or Escape closes it without one. `Action::destructive` shows the label in red.

```rust
use rust_glass::prelude::*;

const TOOLS: [BarItem<'static>; 3] = [BarItem::Icon(Icon::Share), BarItem::Spacer, BarItem::Icon(Icon::Trash)];

fn photo_tools(ctx: &mut Context, screen: Rect) {
    let bar = Toolbar::new("photo", &TOOLS).show(ctx, screen);
    let id = Id::new("delete photo");
    if bar.clicked == Some(2) {
        ctx.set_popup(id, true);
    }
    if let Some(trash) = bar.source(2) {
        let message = "This photo will be deleted from the library.";
        if confirmation(ctx, id, trash, message, &[Action::destructive("Delete Photo")]) == Some(0) {
            // Delete it.
        }
    }
}
```

`BarItem::Spacer` pushes the items around it apart, so a toolbar can have a button at each end and one in the middle.

A control of your own can lend its glass to such an overlay: describe it in a `GlassSource` and leave out its glass and content while `ctx.glass_taken(id)` is true. An overlay of your own takes the glass with `ctx.take_glass(id)` in every frame it draws it.

`SwipeActions` puts actions behind a row. A sideways drag or a touchpad uncovers them, a long swipe picks the first one, and a click elsewhere closes the row. Give each row a key that stays with its item. An action marked `destructive` closes the gap once your list leaves the row out.

```rust
use rust_glass::prelude::*;

fn tasks(ui: &mut Ui, tasks: &mut Vec<(String, bool)>) {
    let done = [SwipeAction::new(Icon::Check, "Done").tint(Color::GREEN)];
    let delete = [SwipeAction::new(Icon::Trash, "Delete").destructive()];
    let mut deleted = None;
    for (i, (name, is_done)) in tasks.iter_mut().enumerate() {
        let row = SwipeActions::new(&*name).leading(&done).trailing(&delete);
        let picked = row.show(ui, |ui, _| {
            ui.label(name);
        });
        *is_done |= picked.leading == Some(0);
        if picked.trailing == Some(0) {
            deleted = Some(i);
        }
    }
    if let Some(i) = deleted {
        tasks.remove(i);
    }
}
```

`context_menu(ui.ctx, &response, width, |ui| ...)` opens a menu on a right click on the widget that returned `response`. It grows at the pointer out of a small drop and shrinks back into it. A right click elsewhere on the widget while it is open closes it where it is and opens a new one at the new place, so the content closure is an `FnMut` that may run twice in a frame while the old menu leaves. `response.on_hover_text(ui, "text")` shows a tooltip.

`ContextMenu` is the builder behind `context_menu`. With `preview(size, draw)` a secondary click or a long press lifts the target into a larger preview, as iOS 27 Photos does for a long press on a photo: the window behind dims, the preview flies to a place where it and the menu fit, and the menu grows in below it from its corner. With `lift(draw)` the target itself rises out of the page a little larger, as the address bar of iOS 27 Safari does, with the menu centered below it, or above it near the bottom of the window. Leave the target out while `ContextMenu::shown(ctx, &response)` is true, since the menu draws it meanwhile, and call `ContextMenu::close` when an item was chosen. `MenuPalette` puts a row of icon buttons with captions at the top of a menu, `MenuItem::submenu` opens a menu inside the menu, `MenuItem::chevron` marks an item that opens a sheet or a page with more choices, and `ui.separator()` divides the menu into sections.

```rust
use rust_glass::prelude::*;

fn photo(ui: &mut Ui, image: ImageId) {
    let r = ui.allocate_response(vec2(120.0, 120.0), Sense::Click);
    if !ContextMenu::shown(ui.ctx, &r) {
        ui.painter().image(r.rect, 0.0, image, rect(0.0, 0.0, 1.0, 1.0), Color::WHITE);
    }
    let mut chosen = false;
    ContextMenu::new(&r)
        .preview(vec2(180.0, 390.0), |p, at| p.image(at, 23.0, image, rect(0.0, 0.0, 1.0, 1.0), Color::WHITE))
        .show(ui.ctx, |ui| {
            let actions = [(Icon::Copy, "Copy"), (Icon::Share, "Share"), (Icon::Eye, "Hide")];
            chosen |= MenuPalette::new(&actions).show(ui).is_some();
            ui.separator();
            MenuItem::new("Add To").icon(Icon::Folder).submenu(ui, |ui| {
                for album in ["Favorites", "Holidays"] {
                    chosen |= ui.add(MenuItem::new(album)).clicked();
                }
            });
            ui.separator();
            chosen |= ui.add(MenuItem::new("Delete").icon(Icon::Trash).destructive()).clicked();
        });
    if chosen {
        ContextMenu::close(ui.ctx, &r);
    }
}
```

A control of your own can open a menu that grows out of its glass with `popup_from`. Pass `PopupFrom::Glass` with the shape, corners, material, darkness and press glow of the control: the glass first pinches into a small round drop, the drop swells round and stretches into the menu, and the menu flows back into the control when it closes, and its content stays inside its rounded shape. Skip painting the control's glass while `popup_shown(ctx, id)` is true, so there is only ever one piece of glass. `PopupFrom::Fill` lifts a control drawn as a fill, such as a button on a glass card, into the glass of the menu: fade the fill by `1.0 - popup_cover(ctx, id)`. `PopupFrom::Point` grows from a point. `PopupFrom::Source` grows out of the glass of another control, such as a toolbar button from `BarResponse::source`, and takes the glass over through `ctx.take_glass`.

Popups flow like a drop of liquid, fitted frame by frame to the menus of iOS 27. The press throws the glass out of the control, the volume pours in ahead of the outline so the drop first swells round, and it then stretches into the menu and pulls its short side back. On the way home the outline pulls in first, the side bulges, and the drop drains into the control and lands with a small give. The motion is `animation::Liquid`, with `Flow::GROW` and `Flow::SHRINK`; use it for glass of your own that changes shape. With `Theme::reduce_motion` it moves without bulges or overshoot.

## Images and wallpaper

`ctx.add_image(width, height, rgba)` uploads 8 bit RGBA pixels and returns an `ImageId`. Upload each image once, for example in `setup`, add it again in `images_lost`, and free it with `ctx.remove_image(id)` when it is no longer needed. rust-glass does not decode files. The `image` crate does.

```rust
use rust_glass::prelude::*;

struct Gallery {
    photo: ImageId,
}

impl App for Gallery {
    fn setup(&mut self, ctx: &mut Context) {
        let (w, h) = (64, 64);
        let pixels = (0..w * h).flat_map(|i| [(i % w * 4) as u8, (i / w * 4) as u8, 160, 255]).collect();
        self.photo = ctx.add_image(w, h, pixels);
    }

    fn update(&mut self, ctx: &mut Context, _: &FrameInfo) {
        // Wallpaper. The scene is a bit larger than the window, so cover that too.
        let whole = rect(0.0, 0.0, 1.0, 1.0);
        let screen = ctx.screen.expand(64.0);
        ctx.background().image(screen, 0.0, self.photo, whole, Color::WHITE);

        region(ctx, "page", ctx.screen.shrink(40.0), |ui| {
            ui.image(self.photo, vec2(160.0, 160.0), 18.0);
        });
    }
}
```

`Thumbnail` draws a whole window in miniature, for an overview of pages or documents. Its content gets a `Context` with a window of its own, so bars, menus and sheets place themselves inside it, and it is laid out again only in the frames that show it. It takes no input. Sense clicks on the area around it.

```rust
use rust_glass::prelude::*;

fn overview(ui: &mut Ui) {
    let card = ui.allocate_response(vec2(240.0, 150.0), Sense::Click);
    Thumbnail::new("notes", vec2(480.0, 300.0)).corner(16.0).show(ui, card.rect, |ctx| {
        let screen = ctx.screen;
        let page = ctx.theme.background_color();
        ctx.background().fill(screen, 0.0, page);
        region(ctx, "page", screen.shrink(24.0), |ui| ui.heading("Notes"));
    });
}
```

## Theme

`ctx.theme` is a plain struct. Change it in `setup` or at any time in `update`.

```rust
use rust_glass::prelude::*;

fn configure(ctx: &mut Context) {
    ctx.theme.dark = true;
    ctx.theme.accent = Color::PINK;
    ctx.theme.glass_tint = 0.2;
    ctx.theme.body_size = 15.0;
}
```

| Field | Default | Meaning |
| --- | --- | --- |
| `dark` | `false` | Dark content and dark glass. |
| `accent` | `Color::BLUE` | Prominent buttons, links, focus rings. |
| `glass_tint` | `0.35` | 0 is the clearest glass, 1 is fully tinted. Sets how much haze lies over the backdrop, how solid the glass is, and how clear the lifted lenses are. |
| `adaptive` | `false` | Small glass switches between light and dark with its backdrop, instead of following `dark`. |
| `reduce_transparency` | `false` | Denser surfaces. |
| `reduce_motion` | `false` | No overshoot. |
| `increase_contrast` | `false` | Stronger edges. |
| `platform` | `Platform::current()` | Windows, macOS or Linux conventions. `set_platform` also sets `button_order`. |
| `idiom` | `Idiom::current()` | `Desktop` for a pointer, `Touch` for fingers: every control reacts within 44 points and any long press opens a context menu. |
| `button_order` | from the platform | `PrimaryFirst` on Windows, `PrimaryLast` on macOS and Linux. |
| `long_press` | `0.5` | Seconds a press is held before it opens a context menu. |
| `dates` | `DateStyle::DEFAULT` | Names of the months and days, the first day of the week, and the 24 or 12 hour clock of the date and time pickers. |
| `regular`, `clear`, `thick`, `lens`, `blob`, `blob_labels` | presets | Materials used by the widgets. |
| `control_height`, `spacing` | `36`, `10` | Sizes in points. |
| `body_size`, `caption_size`, `title_size` | `14`, `12`, `24` | Font sizes. |

A long press of a touch screen opens context menus with either idiom, as on Windows. To preview another platform, switch it in `setup`:

```rust
use rust_glass::prelude::*;

fn preview(ctx: &mut Context) {
    ctx.theme.set_platform(Platform::Windows);
    ctx.theme.idiom = Idiom::Touch;
}
```

The date and time pickers write dates in English, with weeks from Monday and 24 hours. `theme.dates` changes that for all of them, and its `months`, `short_months` and `weekdays` take names in any language:

```rust
use rust_glass::prelude::*;

fn american(ctx: &mut Context) {
    ctx.theme.dates = DateStyle { first_weekday: 6, twelve_hour: true, ..DateStyle::DEFAULT };
    assert_eq!(ctx.theme.dates.time(Time::new(17, 5)), "5:05 PM");
}
```

Text uses the interface font of the platform. `ctx.text.add_font(bytes)` registers a font file, and `ctx.text.sans = "Family".into()` switches to it.

## Materials

A `Material` holds every parameter of the glass. Presets: `REGULAR` for controls and bars, `CLEAR` for controls over photos and video, `THICK` for menus and panels, `LENS` for lifted thumbs, `BLOB` for the tab bar selection.

Start from a preset and change what you need. The studio page of Glass Studio edits every number live and exports the result as Rust.

```rust
use rust_glass::prelude::*;

const ICE: Material = Material { blur: 1.5, refraction: 30.0, depth: 22.0, ..Material::CLEAR };

fn toolbar(ctx: &mut Context) {
    let r = rect(40.0, 40.0, 300.0, 60.0);
    Panel::new("bar", r).corner(Corner::Capsule).material(ICE).adaptive().show(ctx, |ui| {
        ui.label("Over a photo");
    });

    // Colored glass. The alpha is the strength.
    let tint = Material::REGULAR.tinted(Color::TEAL.alpha(0.6));
    Panel::new("teal", rect(40.0, 120.0, 300.0, 60.0)).material(tint).show(ctx, |ui| {
        ui.label("Teal");
    });

    // Used by every widget from now on.
    ctx.theme.regular.dispersion = 0.2;
}
```

Parameters that change the look the most:

- `refraction` and `depth`: how far the edge bends light, and how wide the bent zone is.
- `dispersion`: color fringes, as a fraction of the bend. Bars and buttons have none at rest, as on iOS 27; the drop held over a tab bar has the rainbow.
- `blur`: blur radius of the backdrop.
- `haze` and `haze_radius`: how much of a second, widely blurred picture lies over the backdrop, and how wide its blur is. The haze takes away the contrast so labels stay readable, while the sharp picture still shows the bend at the edge.
- `light_range` and `dark_range`: the brightness range the backdrop is mapped into. A narrow range near white keeps dark text legible over anything.
- `range_slope`: how fast the brightness follows the backdrop within that range, for light and dark glass. A steep slope gives dark content the contrast, a gentle one bright content, and 0 fills the range evenly.
- `saturation`: how much of the color behind the glass passes through. 1 is all of it.
- `rim`, `dark_edge`, `inner_glow`: light on the edge.
- `shadow`, `shadow_radius`, `shadow_tint`: the shadow, and how much color it carries.
- `shadow_hollow`: how far the shadow is a ring cast by the edge alone, as under the clear thumb of a slider. The ring also shows inside the glass.
- `glass_tint_response`: how much the `glass_tint` setting applies. Set it to 0 for a lens that sits above its own label, or the label turns milky.
- `liquidity`: how liquid the glass feels in motion, from 0 (rigid) to 1. Thumbs read it from `theme.lens`, the tab bar from `theme.blob`. Liquid glass stretches more as it speeds up and slows down, and wobbles longer before it settles.

A press lights the glass where it touches, the way iOS does. Buttons get it through `PressEffect::apply`; for your own glass, set `glass.glow = Some((position, strength))` or call `.glow(position, strength)`.

Glass is light or dark with `theme.dark`, over any backdrop. `Glass::darkness` sets it for one piece. With `theme.adaptive`, buttons, bars and panels with `.adaptive()` switch with what is behind them instead. Keep that for small panels.

### Glass containers

Glass drawn inside a `GlassContainer` is drawn as one surface. At rest every piece keeps its own shape, however close it is to the next. When a press or an animation brings two pieces closer than half the spacing, they flow together into one drop and stay one drop until motion pulls them apart. Then the drop splits, and the sides that let go spring back with a ripple. Glass that comes or goes within the spacing splits off its neighbour or springs back into it. Glass further away forms and fades on its own. Icons and labels on the glass move and fade with it.

```rust
use rust_glass::prelude::*;

fn tools(ui: &mut Ui, editing: bool) {
    GlassContainer::new("tools").spacing(20.0).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add(Button::icon_only(Icon::Pencil));
            if editing {
                ui.add(Button::icon_only(Icon::Trash));
            }
            // One piece of glass around both buttons, at any distance.
            GlassContainer::union(ui, "nav", |ui| {
                ui.add(Button::icon_only(Icon::ChevronLeft));
                ui.add(Button::icon_only(Icon::ChevronRight));
            });
        });
    });
}
```

Glass keeps its identity from frame to frame through the id its widget gives it. Set `Glass::id` on glass you paint yourself, and add glass that comes and goes after the glass that stays, so the ids of the rest stay the same.

## How the glass is drawn

1. The scene is drawn into a texture. Before a pass with glass, the area behind the glass is copied and scaled down into a chain of smaller copies for blurring.
2. A shader computes the distance to the outline of each glass shape. Shapes of one element blend into each other only where their outlines face each other, so they stay round until they come close.
3. Near the outline the shader samples the backdrop further inwards, along the curve of a rounded bevel. Where the material has dispersion, red bends a little more than blue.
4. Blur mixes two levels of the scaled copies, so its radius can animate smoothly. The haze of bars and buttons mixes in a wider blur from the last levels. Large blurred glass draws its inside at half resolution.
5. Rim light, edge, glow and shadow come from the same distance.
6. Draws that do not overlap share a pass, so a page with dozens of glass elements needs only a few passes.
7. Only the parts of the window that changed are drawn again, in up to four areas. The backdrops of every pass are kept for the next frame.

## Custom painting and your own widgets

`ui.painter()` draws into the current region. A widget is a struct with a `ui` method:

```rust
use rust_glass::prelude::*;

struct Stars<'a> {
    rating: &'a mut usize,
}

impl Widget for Stars<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let mut r = ui.allocate_response(vec2(150.0, 30.0), Sense::Click);
        if r.clicked()
            && let Some(p) = r.pointer
        {
            *self.rating = (((p.x - r.rect.min.x) / 30.0) as usize + 1).min(5);
            r.changed = true;
        }
        let off = ui.surface.strong_fill_color();
        let mut p = ui.painter();
        for i in 0..5 {
            let center = vec2(r.rect.min.x + 15.0 + 30.0 * i as f32, r.rect.center().y);
            let color = if i < *self.rating { Color::YELLOW } else { off };
            p.icon(center, 24.0, Icon::Star, color);
        }
        r
    }
}

fn rate(ui: &mut Ui, rating: &mut usize) {
    if ui.add(Stars { rating }).changed() {
        ui.ctx.toast(None, format!("{rating} stars"));
    }
}
```

The painter has `fill`, `gradient`, `stroke`, `shadow`, `line`, `arc`, `image`, `icon`, `text`, `text_centered`, `glass` and `blur`. `blur` softens what is already painted in a rectangle, for content that comes into focus as it appears. `ui.surface` gives the text and fill colors that fit what the widget is drawn on.

For a glass element of your own, `ui.glass` measures the backdrop and returns the surface to pick the label color from:

```rust
use rust_glass::prelude::*;

fn badge(ui: &mut Ui, text: &str) {
    let layout = ui.layout_text(text, &TextStyle::new(13.0).weight(Weight::Semibold));
    let r = ui.allocate(layout.size + vec2(28.0, 14.0));
    let id = ui.next_id();
    let material = ui.ctx.theme.regular;
    let surface = ui.glass(id, r, Corner::Capsule, material, true);
    ui.painter().text_centered(r, &layout, surface.text_color(), 1.0);
}

// Two shapes in one element fuse like drops.
fn drops(ui: &mut Ui, gap: f32) {
    let r = ui.allocate(vec2(200.0, 60.0));
    let left = GlassShape::new(rect(r.min.x, r.min.y, 60.0, 60.0), Corner::Capsule);
    let right = GlassShape::new(rect(r.min.x + 60.0 + gap, r.min.y, 60.0, 60.0), Corner::Capsule);
    let mut glass = Glass::group(vec![left, right], ui.ctx.theme.regular).fuse(20.0);
    let id = ui.next_id();
    ui.ctx.prepare_glass(id, &mut glass, true);
    ui.painter().glass(&glass);
}
```

`ctx.get`, `ctx.try_get` and `ctx.set` store small state for a widget under its id and type. State of a widget that is no longer drawn is dropped after a while, so keep anything that matters in your own struct.

## Animation and repainting

The window draws only when there is input or something asked for another frame. `ctx.animate` stores a spring under an id and asks for frames until it settles. A value that comes back into view starts at its target:

```rust
use rust_glass::prelude::*;

fn bar(ui: &mut Ui, open: bool) {
    let id = ui.make_id("bar");
    let width = ui.ctx.animate(id, if open { 240.0 } else { 80.0 }, Tuning::PRESS);
    let r = ui.allocate(vec2(240.0, 40.0));
    let r = Rect::from_min_size(r.min, vec2(width, r.height()));
    let accent = ui.ctx.theme.accent;
    ui.painter().fill(r, Corner::Capsule, accent);
}
```

Tunings: `SNAP` (no overshoot), `SMOOTH`, `PRESS` and `BOUNCY`, or `Tuning::new(response, damping)`, with the same meaning as a SwiftUI spring.

A spring stops, and the window goes idle, once the rest of its motion stays within `Spring::PRECISION` (0.002) of the target: half a step of an 8 bit color for opacity, a few thousandths of a pixel for a position in points. A spring you keep yourself whose units are larger, such as a speed in points per second, can stop sooner with `step_within`:

```rust
use rust_glass::prelude::*;

fn settle_speed(speed: &mut Spring, dt: f32) -> bool {
    // A tenth of a point per second makes no visible difference.
    speed.step_within(0.0, Tuning::SMOOTH, dt, 0.1)
}
```

`ctx.morph(key, view, rect)` moves an element from one view to another, such as a cover that grows from a grid into a detail page. Call it from whichever view draws the element, with the same key, and draw the element at the rectangle it returns. While the view stays the same the result is `rect`, so scrolling and layout changes follow at once. When the target moves during the trip, the element moves along with it. `ctx.is_morphing(key)` is true while the element is on its way, for example to draw it above the rest of the page.

Call `ctx.request_repaint()` in every frame while something else moves, such as a video. `ctx.dt` is the time since the last frame in seconds and `ctx.time` the time since start.

Something that changes now and then, such as a level meter, a clock or a blinking caret, asks for one frame later with `ctx.request_repaint_after(duration)`. The window sleeps until then. A background thread wakes the window with a `Waker`:

```rust
use rust_glass::prelude::*;
use std::time::Duration;

fn meter(ui: &mut Ui, level: f32) {
    ui.progress(level);
    // 25 readings a second, and no frames in between.
    ui.ctx.request_repaint_after(Duration::from_millis(40));
}

fn start_download(ctx: &Context) {
    let waker = ctx.waker();
    std::thread::spawn(move || {
        // ... the work ...
        if let Some(w) = waker {
            w.wake();
        }
    });
}
```

Only the part of the window that changed is drawn again. Glass keeps the backdrop it captured as long as nothing under it changed, so a meter that moves next to glass redraws the meter and the glass that sees it, not the window. `RUST_GLASS_FULL_REDRAW=1` draws every frame in full, for comparison.

Large blurred glass, such as a sidebar, a sheet or a page that blurs as it appears, draws its smooth inside at half resolution and scales it up. Only the edge, where the glass bends and catches the light, is drawn at full size. The picture stays the same within one step of 8 bit color. `RUST_GLASS_NO_HALF=1` turns it off.

On a GPU that cannot keep up, a window lowers the quality of its glass by itself, and raises it again once there is room. `ctx.quality` sets how far it may go:

```rust
use rust_glass::prelude::*;

fn configure(ctx: &mut Context) {
    // Never simplify, whatever the GPU.
    ctx.quality = Quality::Full;
}

fn status(ui: &mut Ui, info: &FrameInfo) {
    if info.gpu.quality != Quality::Full {
        ui.caption("Glass simplified to keep up");
    }
}
```

| Value | Meaning |
| --- | --- |
| `Auto` | The default for windows. Full quality, one step lower after six large frames in a row over `Quality::AUTO_BUDGET_MS` (14 ms) of GPU time, and back up after 120 frames with plenty of room. The first frames after the window was idle do not count, as the GPU is still clocking up. Needs a GPU that can time frames. |
| `Full` | Always full quality. `Headless` starts with it. |
| `Reduced` | Glass casts no shadow, so it covers only its body. On integrated GPUs glass costs by the pixels it covers, so this saves the most: about 12 percent of a 4K frame on Intel UHD Graphics, and a fifth of opening a menu or a sheet. |
| `Low` | Also no rainbow edges, no light spilled onto edges, and plain filtered blur. |

`info.gpu.quality` is the step a frame was drawn with.

Widgets that select, such as the rows of `nav_list`, react when the button goes down (`Sense::Press`), not when it is released. When input changes state that was already drawn earlier in the same frame, for example the page next to a sidebar drawn before it, call `ctx.request_relayout()`: the frame runs again before it is shown. `nav_list` does that for you.

To have a page ready before it is shown, draw it inside `ctx.hidden(...)` with the same ids as when it is shown. Text is shaped and widget state is kept, but nothing is painted, nothing reacts and nothing asks for frames:

```rust
use rust_glass::prelude::*;

fn settings_page(ui: &mut Ui) {
    ui.heading("Settings");
}

fn warm_up(ctx: &mut Context, area: Rect) {
    ctx.hidden(|ctx| region(ctx, "settings", area, settings_page));
}
```

The state of widgets that are not drawn is kept for five minutes and 1200 frames, whichever is later (`ctx.set_retention`). Shaped text is kept for 30 seconds and 240 frames (`ctx.text.set_retention`). A window that draws all the time therefore keeps a page it left a moment ago, scroll position included.

## Keyboard, clipboard and links

Tab and Shift+Tab move the focus, and scroll areas scroll to show the focused widget. Space and Enter press, arrow keys move sliders, segments, tabs and the color area of a color picker.

Up or Down opens a focused menu button. In a menu, a combo box or a confirmation, the arrow keys, Home and End move between the rows, and typing goes to the row that starts with it. The focus stays in the popup and returns to its button when it closes. In an alert, Enter presses the primary button.

```rust
use rust_glass::input::Key;
use rust_glass::prelude::*;

fn shortcuts(ctx: &mut Context, saved: &mut bool) {
    // Control on Windows and Linux, Command on macOS.
    if ctx.input.modifiers.command && ctx.input.take_key(Key::Char('s')) {
        *saved = true;
        ctx.toast(Some(Icon::Check), "Saved");
    }
}

fn links(ui: &mut Ui) {
    ui.hyperlink("Source code", "https://github.com/MasterKPG/rust-glass");
    if ui.button("Copy").clicked() {
        ui.ctx.copy_text("text for the clipboard");
    }
}

fn quit(ctx: &mut Context) {
    // Handled by the window after this frame.
    ctx.host_commands.push(rust_glass::context::HostCommand::Close);
}
```

`take_key` consumes the press, so a widget drawn later does not see it. A held key repeats; `key_once` is for actions that should happen once per press. `ctx.input` also has the pointer position, buttons, scroll and typed text.

Text fields undo with Ctrl+Z and redo with Ctrl+Shift+Z or Ctrl+Y (Command on macOS). Typing undoes a word at a time, while paste, cut and deleting a selection are steps of their own. When the app changes the text itself, the history of that field starts over.

Input methods for Chinese, Japanese, Korean and other scripts work in every text field. The text being composed shows underlined at the caret, and the candidate window of the system opens next to it.

## Accessibility

Screen readers see every built in widget with its role, name, value and state, and can operate it: press buttons, flip switches, move sliders, pick tabs and segments, and set the text of fields. The tree goes to the platform through [AccessKit](https://accesskit.dev). It is built only while a screen reader listens, so an app without one pays nothing.

It has been checked with Windows UI Automation. VoiceOver on macOS and Orca on Linux have not been tried yet.

Widgets without text of their own, such as a slider, need a name:

```rust
use rust_glass::prelude::*;

fn volume(ui: &mut Ui, v: &mut f32) {
    let r = ui.slider(v, 0.0..=1.0);
    ui.ctx.access_label(r.id, "Volume");
}
```

`SettingsRow` names the controls at its end after its title, so a settings list needs nothing extra. Your own widgets describe themselves with `ui.access`, which returns `None` while no screen reader listens:

```rust
use rust_glass::accessibility::Role;
use rust_glass::prelude::*;

fn star(ui: &mut Ui, on: &mut bool) {
    let r = ui.allocate_response(vec2(28.0, 28.0), Sense::Click);
    if r.clicked {
        *on = !*on;
    }
    if let Some(n) = ui.access(r.id, Role::CheckBox, r.rect) {
        n.label("Favorite").toggled(*on);
    }
    ui.ctx.focusable(r.id);
    ui.painter().icon(r.rect.center(), 20.0, Icon::Star, Color::YELLOW.fade(if *on { 1.0 } else { 0.3 }));
}
```

A click from a screen reader arrives through `Response::clicked` like any other. Steps on sliders arrive as arrow keys. New text for a field arrives through `ctx.take_access_text(id)`, which `TextEdit` handles. In tests, `ctx.set_accessibility(true)` turns the tree on, `ctx.access_nodes()` lists what was described and `Event::Access` sends a request.

## Testing without a window

`Headless` runs an app with scripted input and fixed time steps, and returns pixels. It needs a GPU but no window:

```rust,no_run
use rust_glass::headless::Headless;
use rust_glass::input::Event;
use rust_glass::prelude::*;

fn screenshot(app: &mut impl App) -> Result<Vec<u8>, String> {
    let mut h = Headless::new(1280, 800, 1.0)?;
    app.setup(&mut h.ctx);
    h.settle(app, 2.0);
    h.step(app, 1.0 / 60.0, &[Event::PointerMoved(vec2(100.0, 100.0))]);
    h.step(app, 1.0 / 60.0, &[Event::PointerDown]);
    h.step(app, 1.0 / 60.0, &[Event::PointerUp]);
    h.settle(app, 2.0);
    Ok(h.pixels()) // RGBA, 1280 * 800 * 4 bytes
}
```

`h.set_full_redraw(true)` draws every frame in full, so `h.info.gpu` times the whole window rather than the part that changed. `Headless` draws at `Quality::Full`, so renders are the same on every machine; set `h.ctx.quality` to render another step, and `h.set_half_resolution(false)` to draw large blurred glass at full size everywhere.

For logic only, drive a `Context` with `begin_frame` and `end_frame`. That needs no GPU. [tests/interaction.rs](https://github.com/MasterKPG/rust-glass/blob/main/crates/rust-glass/tests/interaction.rs) does it for the built in widgets.

## Common problems

**The glass looks like a flat gray sheet.** There is nothing behind it. Put an image, a gradient or scrolling content below.

**Glass near the window border looks wrong.** The scene is larger than the window, so glass at the border has something to bend. Extend the wallpaper with `ctx.screen.expand(64.0)`.

**A menu stays open after a click on an item.** Close it with `ui.ctx.set_popup(menu.id, false)`.

**Two panels share their state.** Their ids are equal. Ids of panels, regions and overlays have to be unique in the window. Windows use their title.

**A dialog disappears without an animation.** It is called only while open. Call it every frame and let the `bool` decide.

**An animation stops halfway.** Nothing asks for the next frame. Use `ctx.animate` or call `ctx.request_repaint()`.

**The page shows the old selection for one frame after a click.** The page is drawn before the control that changed it. Call `ctx.request_relayout()` when the selection changes, or draw the control first.

**Something lingers on screen that should be gone.** Run with `RUST_GLASS_FULL_REDRAW=1`. If that fixes it, the part of the window drawn again missed it; please report it with the steps.

**Glass lost its shadow on a slow machine.** The window stepped down its quality to keep up. Set `ctx.quality = Quality::Full` to keep the full look at any frame rate.

**A screen reader reads a control without a name.** It has no text of its own. Name it with `ui.ctx.access_label(response.id, "Name")`.

**A dragged item jumps back to another one.** Its `drag_source` id comes from its position. Use something that belongs to the item, such as its name or key.

**`run` returns an error about the adapter or the surface.** The driver offers none of Vulkan, DirectX 12 and Metal, or the window cannot be drawn to. Update the GPU driver.
