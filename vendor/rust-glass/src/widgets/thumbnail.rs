//! A small live picture of a whole window.

use crate::context::{Context, Id};
use crate::geometry::{Rect, Vec2};
use crate::material::Corner;
use crate::paint::{Feather, Inset};
use crate::ui::Ui;

/// A window drawn at a small size inside this one, for an overview of pages,
/// documents or components.
///
/// The content is a window of its own: [`Context::screen`] is the size given
/// to [`Thumbnail::new`], and alerts, sheets, bars and menus open inside it.
/// It is drawn as it looks once everything in it has come to rest, with text
/// as sharp as at full size, and it takes no input. Its widgets keep state of
/// their own, so the same content can show at full size next to it.
///
/// ```
/// # use rust_glass::prelude::*;
/// # fn page(ui: &mut Ui) {}
/// # fn f(ui: &mut Ui) {
/// let window = vec2(800.0, 500.0);
/// let card = ui.allocate_response(vec2(240.0, 150.0), Sense::Click);
/// Thumbnail::new("settings", window).corner(14.0).show(ui, card.rect, |ctx| {
///     let screen = ctx.screen;
///     region(ctx, "page", screen, page);
/// });
/// if card.clicked() {
///     // Open the page.
/// }
/// # }
/// ```
pub struct Thumbnail {
    id: Id,
    window: Vec2,
    corner: Corner,
}

impl Thumbnail {
    /// Creates a thumbnail of a window of `window` points. `id` tells the
    /// thumbnails of an app apart.
    pub fn new(id: impl std::hash::Hash, window: Vec2) -> Self {
        Self { id: Id::new(("thumbnail", Id::new(id).0)), window, corner: Corner::Radius(0.0) }
    }

    /// Rounds the corners.
    pub fn corner(mut self, corner: impl Into<Corner>) -> Self {
        self.corner = corner.into();
        self
    }

    /// Draws the window in `rect`, scaled to its width. `f` draws the
    /// content. It runs again until everything is at rest, so it only draws
    /// and leaves actions to the window itself.
    pub fn show(self, ui: &mut Ui, rect: Rect, mut f: impl FnMut(&mut Context)) {
        let rect = rect.snap(ui.ctx.pixels_per_point);
        let clip = ui.clip.intersect(rect);
        if !clip.is_positive() || ui.opacity <= 0.0 {
            return;
        }
        let mut painter = ui.painter();
        let (layer, opacity) = (painter.layer, painter.opacity);
        let mask = match self.corner {
            Corner::Radius(r) if r <= 0.0 => painter.mask,
            corner => painter.add_mask(rect, corner, false, Feather::default()),
        };
        ui.ctx.nested(self.id, self.window, rect, Inset { layer, clip, mask, opacity }, &mut f);
    }
}

#[cfg(test)]
mod tests {
    use crate::geometry::{rect, vec2};
    use crate::input::Event;
    use crate::prelude::*;

    const PLACE: Rect = Rect { min: Vec2 { x: 40.0, y: 60.0 }, max: Vec2 { x: 240.0, y: 160.0 } };

    fn frame(ctx: &mut Context, i: usize, events: &[Event], f: impl FnMut(&mut Context)) {
        ctx.begin_frame(vec2(600.0, 400.0), 2.0, i as f64 / 60.0, events);
        region(ctx, "page", rect(0.0, 0.0, 600.0, 400.0), |ui| {
            Thumbnail::new("small", vec2(400.0, 200.0)).corner(12.0).show(ui, PLACE, f);
        });
        ctx.end_frame();
    }

    #[test]
    fn a_window_is_drawn_inside_the_place_of_its_thumbnail() {
        let mut ctx = Context::new();
        let mut screen = Rect::default();
        frame(&mut ctx, 0, &[], |ctx| {
            screen = ctx.screen;
            ctx.background().fill(screen, 0.0, Color::RED);
            alert(ctx, Id::new("ask"), &mut true, "Title", "Message", &["Cancel", "OK"]);
        });
        assert_eq!(screen, rect(0.0, 0.0, 400.0, 200.0));
        let data = &ctx.paint.data;
        assert_eq!(data.glasses.len(), 1, "the panel of the alert");
        // Everything is cut to the thumbnail and rounded by its mask.
        let (min, max) = (PLACE.min * 2.0, PLACE.max * 2.0);
        for (clip, mask) in
            data.shapes.iter().map(|s| (s.clip, s.mask)).chain(data.glasses.iter().map(|g| (g.clip, g.mask)))
        {
            assert!(clip[0] >= min.x && clip[1] >= min.y && clip[2] <= max.x && clip[3] <= max.y);
            assert_ne!(mask, 0);
        }
        // The alert is in the middle, at rest in the first frame.
        let shape = data.gshapes[data.glasses[0].shape_start as usize];
        let middle = PLACE.center() * 2.0;
        assert!((shape.center[0] - middle.x).abs() < 0.5 && (shape.center[1] - middle.y).abs() < 0.5);
        assert!((shape.half[0] - 150.0).abs() < 0.5, "300 points at half size on a 2x screen");
        assert!(!ctx.wants_repaint());
    }

    #[test]
    fn a_thumbnail_takes_no_input_and_leaves_the_window_alone() {
        let mut ctx = Context::new();
        let mut clicks = 0;
        let at = PLACE.center();
        let events =
            [vec![Event::PointerMoved(at)], vec![Event::PointerDown], vec![Event::PointerUp], vec![]];
        for (i, e) in events.iter().enumerate() {
            frame(&mut ctx, i, e, |ctx| {
                let id = Id::new("menu");
                ctx.set_popup(id, true);
                let screen = ctx.screen;
                region(ctx, "all", screen, |ui| {
                    clicks += ui.add(Button::new("Press").width(400.0)).clicked() as u32;
                    ui.spinner();
                });
            });
        }
        assert_eq!(clicks, 0);
        assert!(!ctx.popup_open(Id::new("menu")));
        // A spinner in it stands still and asks for no frames.
        assert!(!ctx.wants_repaint());
    }

    #[test]
    fn text_after_a_thumbnail_keeps_its_size() {
        let mut ctx = Context::new();
        let mut sizes = Vec::new();
        for i in 0..2 {
            ctx.begin_frame(vec2(600.0, 400.0), 2.0, i as f64 / 60.0, &[]);
            region(&mut ctx, "page", rect(0.0, 0.0, 600.0, 400.0), |ui| {
                let style = TextStyle::new(15.0);
                sizes.push(ui.layout_text("The same text", &style).size);
                Thumbnail::new("small", vec2(400.0, 200.0)).show(ui, PLACE, |ctx| {
                    ctx.text.layout("The same text", &style);
                });
                sizes.push(ui.layout_text("The same text", &style).size);
            });
            ctx.end_frame();
        }
        assert!(sizes.iter().all(|s| *s == sizes[0]), "{sizes:?}");
    }
}
