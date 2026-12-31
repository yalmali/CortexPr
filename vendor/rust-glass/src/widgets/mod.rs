//! Built in widgets, one module per component. The
//! [`prelude`](crate::prelude) exports all of them.

pub mod bars;
pub mod button;
pub mod checkbox;
pub mod collapsing;
pub mod color_picker;
pub mod container;
pub mod date_picker;
pub mod dialog;
pub mod drag_drop;
pub mod image;
pub mod list;
pub mod menu;
pub(crate) mod merge;
pub mod page_dots;
pub mod panel;
pub mod popup;
pub mod press;
pub mod progress;
pub mod scroll;
pub mod segmented;
pub mod sheet;
pub mod slider;
mod submenu;
pub mod swipe;
pub mod tab_bar;
pub mod text_edit;
pub(crate) mod thumb;
pub mod thumbnail;
pub mod toast;
pub mod toggle;
pub mod wheel_picker;
pub mod window;

#[cfg(test)]
mod tests {
    use crate::geometry::{rect, vec2};
    use crate::paint::GLYPH;
    use crate::prelude::*;

    /// The left and right edge of every glyph `f` draws in a column from 40
    /// to 200.
    fn glyphs(f: impl Fn(&mut Ui)) -> Vec<(f32, f32)> {
        let mut ctx = Context::new();
        for i in 0..90 {
            ctx.begin_frame(vec2(240.0, 400.0), 1.0, i as f64 / 60.0, &[]);
            region(&mut ctx, "column", rect(40.0, 40.0, 160.0, 320.0), &f);
            ctx.end_frame();
        }
        let glyphs = ctx.paint.data.shapes.iter().filter(|s| s.kind == GLYPH);
        glyphs.map(|s| (s.rect[0].max(s.clip[0]), s.rect[2].min(s.clip[2]))).collect()
    }

    #[test]
    fn long_labels_end_inside_their_widget() {
        const LONG: &str = "A label far too long for the narrow column it is in";
        type Case = (&'static str, fn(&mut Ui));
        let cases: [Case; 7] = [
            ("toggle", |ui| {
                ui.add(Toggle::new(&mut true).label(LONG));
            }),
            ("checkbox", |ui| {
                ui.add(Checkbox::new(&mut true, LONG));
            }),
            ("collapsing", |ui| {
                Collapsing::new(LONG).show(ui, |_| {});
            }),
            ("menu item", |ui| {
                ui.add(MenuItem::new(LONG).icon(Icon::Star).shortcut("Ctrl N").checked(true).chevron());
            }),
            ("menu button", |ui| {
                MenuButton::new(LONG).chevron().show(ui, |_| {});
            }),
            ("nav list", |ui| {
                nav_list(ui, &mut 0, &[(Icon::Star, LONG)]);
            }),
            ("table", |ui| table(ui, &["One", LONG], &[vec![LONG.into(), LONG.into(), LONG.into()]])),
        ];
        for (name, f) in cases {
            let all = glyphs(f);
            assert!(all.len() > 3, "{name} drew no label");
            assert!(all.iter().all(|g| g.0 > 38.0 && g.1 < 202.0), "{name}: {all:?}");
        }
        // The columns of a table are 80 wide with room between them.
        let cells = glyphs(cases[6].1);
        assert!(cells.iter().all(|g| g.1 < 111.0 || g.0 > 117.0), "{cells:?}");
    }

    #[test]
    fn long_titles_stay_in_windows_and_toasts() {
        let long = "A title far too long for the window it is the title of, and longer still";
        let mut ctx = Context::new();
        for i in 0..60 {
            ctx.begin_frame(vec2(300.0, 300.0), 1.0, i as f64 / 60.0, &[]);
            Window::new(long).pos(vec2(20.0, 20.0)).width(200.0).show(&mut ctx, |_| {});
            if i == 0 {
                ctx.toast(Some(Icon::Check), long);
            }
            ctx.end_frame();
        }
        let shapes = &ctx.paint.data.shapes;
        let glyphs: Vec<_> = shapes.iter().filter(|s| s.kind == GLYPH).map(|s| s.rect).collect();
        // The title sits at the top of the window, the toast further down or
        // above it, both inside the screen.
        assert!(glyphs.len() > 10);
        assert!(glyphs.iter().all(|r| r[0] > 20.0 && r[2] < 280.0), "{glyphs:?}");
    }
}
