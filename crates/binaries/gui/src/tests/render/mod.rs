//! Shadows drawn with iced's software renderer survive partial redraws.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::advanced::renderer;
use iced::widget::{Space, container};
use iced::{Color, Element, Font, Pixels, Rectangle, Shadow, Size, Vector, mouse};
use iced_runtime::user_interface::{Cache, UserInterface};
use iced_tiny_skia::graphics::Viewport;

use crate::ui::shadowed;

const W: u32 = 400;
const H: u32 = 300;
const BG: Color = Color::from_rgb(0.1, 0.1, 0.12);
const PANEL: Color = Color::from_rgb(0.2, 0.2, 0.23);

fn modal_shadow() -> Shadow {
    crate::ui::modal_shadow(true, 1.0)
}

fn panel<'a>(shadow: Option<Shadow>) -> Element<'a, ()> {
    let body = container(Space::new().width(200).height(120)).style(move |_| container::Style {
        background: Some(PANEL.into()),
        border: iced::border::rounded(14.0),
        shadow: shadow.unwrap_or_default(),
        ..Default::default()
    });
    let body: Element<'a, ()> = if shadow.is_some() {
        body.into()
    } else {
        shadowed(body, modal_shadow(), 14.0).into()
    };
    container(body)
        .center(iced::Fill)
        .style(move |_| container::Style {
            background: Some(BG.into()),
            ..Default::default()
        })
        .into()
}

/// Draws `root` in full, then redraws `damage` the given number of times as a
/// window would on hover or a caret blink; returns the full and final pixels.
fn draw(root: Element<'_, ()>, damage: Rectangle, redraws: usize) -> (Vec<u8>, Vec<u8>) {
    let mut renderer =
        iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(Font::DEFAULT, Pixels(14.0)));
    let size = Size::new(W as f32, H as f32);
    let mut ui = UserInterface::build(root, size, Cache::default(), &mut renderer);
    let style = renderer::Style {
        text_color: Color::WHITE,
    };
    ui.draw(
        &mut renderer,
        &iced::Theme::Dark,
        &style,
        mouse::Cursor::Unavailable,
    );
    let iced::Renderer::Secondary(sk) = &mut renderer else {
        panic!("the software renderer was requested");
    };
    let mut pixmap = tiny_skia::Pixmap::new(W, H).expect("pixmap size is non-zero");
    let mut mask = tiny_skia::Mask::new(W, H).expect("mask size is non-zero");
    let viewport = Viewport::with_physical_size(Size::new(W, H), 1.0);
    let full = Rectangle::with_size(size);
    sk.draw(&mut pixmap.as_mut(), &mut mask, &viewport, &[full], BG);
    let first = pixmap.data().to_vec();
    for _ in 0..redraws {
        sk.draw(&mut pixmap.as_mut(), &mut mask, &viewport, &[damage], BG);
    }
    (first, pixmap.data().to_vec())
}

/// A small region inside the panel, like a hovered button.
const HOVER: Rectangle = Rectangle {
    x: 190.0,
    y: 140.0,
    width: 20.0,
    height: 20.0,
};

#[test]
fn a_shadowed_panel_looks_the_same_after_partial_redraws() {
    let (first, last) = draw(panel(None), HOVER, 8);
    assert!(first == last, "partial redraws changed the frame");
}

#[test]
fn the_shadow_darkens_around_the_panel_and_fades_out() {
    let (first, _) = draw(panel(None), HOVER, 0);
    let px = |x: u32, y: u32| first[((y * W + x) * 4) as usize];
    let bg = px(5, 5);
    // Panel spans x 100..300, y 90..210; the shadow falls 18 px lower.
    assert!(px(200, 225) < bg, "no shadow below the panel");
    assert_eq!(px(200, 295), bg, "the shadow reaches the window edge");
    assert!(px(200, 150) > bg, "the panel is not drawn over its shadow");
}

/// Canary: iced's own shadow still accumulates under tiny-skia partial redraws.
/// When this fails upstream is fixed, and `ui::shadow` can go back to `iced::Shadow`.
#[test]
fn iced_shadow_still_accumulates_under_partial_redraws() {
    let (first, last) = draw(panel(Some(modal_shadow())), HOVER, 8);
    assert!(first != last, "iced::Shadow no longer smears");
}

#[test]
fn rings_follow_the_shadow_falloff() {
    use crate::ui::shadow::{falloff, rings};
    let shadow = modal_shadow();
    let rs = rings(shadow);
    assert!(rs.iter().all(|r| r.alpha > 0.0 && r.alpha < 1.0));
    assert!(rs.windows(2).all(|w| w[0].expand < w[1].expand));
    let reach = rs.last().map_or(0.0, |r| r.expand);
    assert!(reach <= shadow.blur_radius && reach >= 0.8 * shadow.blur_radius);
    // All rings cover the box itself; their stacked alpha is the falloff there.
    let inside = 1.0 - rs.iter().map(|r| 1.0 - r.alpha).product::<f32>();
    assert!((inside - falloff(shadow, 0.0).min(0.999)).abs() < 1e-3);
}

#[test]
fn a_transparent_or_unblurred_shadow_draws_little() {
    use crate::ui::shadow::rings;
    let clear = Shadow {
        color: Color::TRANSPARENT,
        ..modal_shadow()
    };
    assert!(rings(clear).is_empty());
    let hard = Shadow {
        blur_radius: 0.0,
        offset: Vector::ZERO,
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.4),
    };
    let rs = rings(hard);
    assert_eq!(rs.len(), 1);
    assert!((rs[0].alpha - 0.4).abs() < 1e-3);
}
