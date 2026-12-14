//! The month-completed celebration: the month's working days light up one after the other in the theme's colours,
//! then a badge rises while paper confetti bursts from the card's top and sides and flutters down, and everything
//! fades out.

use std::f32::consts::PI;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Div, Hsla, PathBuilder, Pixels, Window, canvas, div, point,
    prelude::*, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;

use super::theme::{RADIUS_LG, Theme, Typography as _, tr};
use crate::domain::calendar::{IsoDay, YearMonth, add_days, is_business_day, weeks_in_month};

pub const DURATION: Duration = Duration::from_millis(5000);
const TILE_STEP: f32 = 0.04;
const TILE_POP: f32 = 0.32;
const BADGE_DELAY: f32 = 0.15;
const BADGE_RISE: f32 = 0.45;
const FADE_OUT: f32 = 0.6;
const CONFETTI: usize = 92;
const CONFETTI_LEAD: f32 = 0.2;
const CONFETTI_BURST: f32 = 0.45;
const CONFETTI_LIFE: f32 = 2.7;
const CONFETTI_FADE: f32 = 0.3;
// Paper in air: velocity decays at DRAG per second towards a slow terminal fall.
const DRAG: f32 = 2.6;
const TERMINAL_FALL: f32 = 110.;
const TILE: f32 = 14.;
const GAP: f32 = 5.;

// A paper rectangle thrown from a point of the card's edge, given as fractions of its width and height. It spins in
// the plane and flips over, which narrows it and shows its darker back.
#[derive(Clone, Copy)]
struct Confetto {
    start: f32,
    anchor: (f32, f32),
    velocity: (f32, f32),
    sway: (f32, f32, f32),
    spin: (f32, f32),
    flip: (f32, f32),
    size: (f32, f32),
    color: usize,
}

impl Confetto {
    // Half the pieces leave the top edge, a quarter each side; each keeps its own path from one frame to the next.
    fn new(index: usize, first_start: f32) -> Confetto {
        let seed = |stream: usize| noise(index * 13 + stream);
        let between = |stream: usize, low: f32, high: f32| low + (high - low) * seed(stream);
        let along = between(0, 0.06, 0.94);
        let (anchor, angle, speed) = match index % 4 {
            0 | 1 => (
                (along, 0.),
                -PI / 2. + between(1, -0.7, 0.7),
                between(2, 180., 340.),
            ),
            2 => (
                (0., along),
                PI + between(1, 0.2, 1.0),
                between(2, 200., 400.),
            ),
            _ => ((1., along), -between(1, 0.2, 1.0), between(2, 200., 400.)),
        };
        let turning = if seed(3) < 0.5 { -1. } else { 1. };
        Confetto {
            start: first_start + CONFETTI_BURST * seed(4),
            anchor,
            velocity: (speed * angle.cos(), speed * angle.sin()),
            sway: (
                between(5, 4., 10.),
                between(6, 5., 8.),
                between(7, 0., 2. * PI),
            ),
            spin: (between(8, 0., 2. * PI), turning * between(9, 1.5, 5.)),
            flip: (between(10, 0., 2. * PI), between(11, 6., 12.)),
            size: (between(12, 5., 7.), between(12, 9., 13.)),
            color: index,
        }
    }

    // Where the piece is `time` seconds after its throw, from its anchor.
    fn offset(&self, time: f32) -> (f32, f32) {
        let slowed = (1. - (-DRAG * time).exp()) / DRAG;
        let (sway, rate, phase) = self.sway;
        (
            self.velocity.0 * slowed + sway * (rate * time + phase).sin() * DRAG * slowed,
            TERMINAL_FALL * time + (self.velocity.1 - TERMINAL_FALL) * slowed,
        )
    }

    // The four corners of the piece and whether its front faces the viewer.
    fn corners(&self, centre: (f32, f32), time: f32) -> ([(f32, f32); 4], bool) {
        let angle = self.spin.0 + self.spin.1 * time;
        let facing = (self.flip.0 + self.flip.1 * time).cos();
        let half_width = self.size.0 / 2. * facing.abs().max(0.08);
        let half_height = self.size.1 / 2.;
        let (sin, cos) = angle.sin_cos();
        let corner = |x: f32, y: f32| (centre.0 + x * cos - y * sin, centre.1 + x * sin + y * cos);
        (
            [
                corner(-half_width, -half_height),
                corner(half_width, -half_height),
                corner(half_width, half_height),
                corner(-half_width, half_height),
            ],
            facing >= 0.,
        )
    }

    fn opacity(&self, time: f32) -> f32 {
        ((CONFETTI_LIFE - time) / (CONFETTI_LIFE * CONFETTI_FADE)).clamp(0., 1.)
    }

    fn paint(&self, card: Bounds<Pixels>, time: f32, colors: &[Hsla], window: &mut Window) {
        let anchor = (
            f32::from(card.origin.x) + self.anchor.0 * f32::from(card.size.width),
            f32::from(card.origin.y) + self.anchor.1 * f32::from(card.size.height),
        );
        let (dx, dy) = self.offset(time);
        let (corners, front) = self.corners((anchor.0 + dx, anchor.1 + dy), time);
        let mut path = PathBuilder::fill();
        path.move_to(point(px(corners[0].0), px(corners[0].1)));
        for &(x, y) in &corners[1..] {
            path.line_to(point(px(x), px(y)));
        }
        path.close();
        let Ok(path) = path.build() else {
            return;
        };
        let mut color = colors[self.color % colors.len()];
        if !front {
            color.l *= 0.72;
        }
        color.a *= self.opacity(time);
        window.paint_path(path, color);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Outside,
    Off,
    Day(usize),
}

pub struct Celebration {
    started: Instant,
    weeks: Vec<[Slot; 5]>,
    days: usize,
    confetti: Vec<Confetto>,
}

impl Celebration {
    pub fn new(month: YearMonth, non_working: &[IsoDay]) -> Celebration {
        let mut days = 0;
        let weeks: Vec<[Slot; 5]> = weeks_in_month(month)
            .iter()
            .map(|week| {
                std::array::from_fn(|offset| {
                    let day = add_days(week.start, offset as i32);
                    if !month.contains(day) {
                        Slot::Outside
                    } else if !is_business_day(day, non_working) {
                        Slot::Off
                    } else {
                        days += 1;
                        Slot::Day(days - 1)
                    }
                })
            })
            .collect();
        let first_throw = badge_start(days) - CONFETTI_LEAD;
        Celebration {
            started: Instant::now(),
            weeks,
            days,
            confetti: (0..CONFETTI)
                .map(|index| Confetto::new(index, first_throw))
                .collect(),
        }
    }

    pub fn render(&self, palette: &Theme, window: &mut Window, cx: &App) -> AnyElement {
        // With reduced motion, the card shows at once as it ends, without confetti.
        let still = cx.reduce_motion();
        let elapsed = if still {
            badge_start(self.days) + BADGE_RISE
        } else {
            window.request_animation_frame();
            self.started.elapsed().as_secs_f32()
        };
        let colors = [
            palette.accent,
            palette.highlight,
            palette.success,
            palette.warning,
            palette.danger,
        ];
        let grid = div()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .children(self.weeks.iter().map(|week| {
                div().flex().gap(px(GAP)).children(
                    week.iter()
                        .map(|slot| render_slot(*slot, elapsed, &colors[..4], palette)),
                )
            }));
        let rise = ease_out(progress(elapsed, badge_start(self.days), BADGE_RISE));
        let badge = div()
            .flex()
            .flex_col()
            .gap_1()
            .mt(px(12. * (1. - rise)))
            .opacity(rise)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(IconName::PartyPopper).text_color(palette.accent))
                    .child(
                        div()
                            .title()
                            .child(tr(cx, "month_completed_celebration_title")),
                    ),
            )
            .child(
                div()
                    .body()
                    .text_color(palette.text_muted)
                    .child(tr(cx, "month_completed_celebration_subtitle")),
            );
        let confetti = (!still).then(|| self.render_confetti(elapsed, colors));
        div()
            .absolute()
            .top(px(72.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .opacity(fade(elapsed))
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .gap_5()
                    .px_6()
                    .py_4()
                    .rounded(RADIUS_LG)
                    .border_1()
                    .border_color(palette.border)
                    .bg(palette.raised)
                    .shadow_lg()
                    .child(grid)
                    .child(badge)
                    .children(confetti),
            )
            .into_any_element()
    }

    // Drawn as paths, since elements cannot turn; the canvas covers the card so that the pieces start from its edges.
    fn render_confetti(&self, elapsed: f32, colors: [Hsla; 5]) -> impl IntoElement {
        let flying: Vec<(Confetto, f32)> = self
            .confetti
            .iter()
            .map(|piece| (*piece, elapsed - piece.start))
            .filter(|(_, time)| (0.0..CONFETTI_LIFE).contains(time))
            .collect();
        canvas(
            |_, _, _| {},
            move |card, _, window, _| {
                for (piece, time) in flying {
                    piece.paint(card, time, &colors, window);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

// An empty calendar first: each working day's tile pops in colour at its turn.
fn render_slot(slot: Slot, elapsed: f32, colors: &[Hsla], palette: &Theme) -> Div {
    let cell = div().size(px(TILE)).flex().items_center().justify_center();
    match slot {
        Slot::Outside => cell,
        Slot::Off => cell.child(div().size(px(4.)).rounded_full().bg(palette.track)),
        Slot::Day(index) => {
            let t = progress(elapsed, index as f32 * TILE_STEP, TILE_POP);
            let color = colors[index % colors.len()];
            cell.rounded(px(4.)).bg(palette.track).child(
                div()
                    .size(px(TILE * ease_out_back(t)))
                    .rounded(px(4.))
                    .bg(color)
                    .opacity(t.min(1.)),
            )
        }
    }
}

// In seconds, as the tiles' timings.
fn badge_start(days: usize) -> f32 {
    days as f32 * TILE_STEP + TILE_POP + BADGE_DELAY
}

// How far a step that starts at `start` and lasts `length` seconds is, from 0 to 1.
fn progress(elapsed: f32, start: f32, length: f32) -> f32 {
    ((elapsed - start) / length).clamp(0., 1.)
}

fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

// Overshoots a little before settling, for the tiles' pop.
fn ease_out_back(t: f32) -> f32 {
    const OVERSHOOT: f32 = 1.7;
    let u = t - 1.;
    1. + (OVERSHOOT + 1.) * u.powi(3) + OVERSHOOT * u.powi(2)
}

fn fade(elapsed: f32) -> f32 {
    let end = DURATION.as_secs_f32();
    progress(end - elapsed, 0., FADE_OUT)
}

// A fixed value in 0..1 per index, so that each spark keeps its place from one frame to the next.
fn noise(index: usize) -> f32 {
    let x = (index as f32 * 12.9898).sin() * 43_758.547;
    x - x.floor()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calendar_holds_the_working_days_of_the_month_in_order() {
        let celebration = Celebration::new(YearMonth::new(2026, 12), &[]);
        assert_eq!(23, celebration.days);
        assert_eq!(
            [
                Slot::Outside,
                Slot::Day(0),
                Slot::Day(1),
                Slot::Day(2),
                Slot::Day(3)
            ],
            celebration.weeks[0]
        );
        assert_eq!(5, celebration.weeks.len());
    }

    #[test]
    fn a_non_working_weekday_lights_no_tile() {
        let celebration = Celebration::new(YearMonth::new(2026, 12), &[3]);
        assert_eq!(
            [
                Slot::Outside,
                Slot::Day(0),
                Slot::Off,
                Slot::Day(1),
                Slot::Day(2)
            ],
            celebration.weeks[0]
        );
        assert_eq!(18, celebration.days);
    }

    #[test]
    fn the_animation_starts_empty_settles_and_fades_out() {
        assert_eq!(0., progress(0., 0.4, TILE_POP));
        assert_eq!(1., progress(2., 0.4, TILE_POP));
        assert!((ease_out_back(1.) - 1.).abs() < 1e-6);
        assert!(ease_out_back(0.7) > 1.);
        assert_eq!(1., fade(0.));
        assert_eq!(0., fade(DURATION.as_secs_f32()));
    }

    #[test]
    fn the_confetti_is_gone_before_the_card_fades_out() {
        let celebration = Celebration::new(YearMonth::new(2026, 12), &[]);
        let last = celebration
            .confetti
            .iter()
            .map(|piece| piece.start + CONFETTI_LIFE)
            .fold(0., f32::max);
        assert!(last <= DURATION.as_secs_f32() - FADE_OUT);
        assert_eq!(0., celebration.confetti[0].opacity(CONFETTI_LIFE));
    }

    #[test]
    fn the_confetti_bursts_away_from_its_edge_then_falls() {
        let pieces: Vec<Confetto> = (0..CONFETTI)
            .map(|index| Confetto::new(index, 0.))
            .collect();
        for piece in &pieces {
            let (x, y) = piece.offset(0.2);
            match piece.anchor {
                (_, 0.) => assert!(y < 0., "{y}"),
                (0., _) => assert!(x < 0., "{x}"),
                _ => assert!(x > 0., "{x}"),
            }
            assert!(piece.offset(CONFETTI_LIFE).1 > piece.offset(1.5).1);
        }
        let on_top = pieces.iter().filter(|piece| piece.anchor.1 == 0.).count();
        assert_eq!(CONFETTI / 2, on_top);
    }

    #[test]
    fn a_piece_narrows_and_shows_its_back_as_it_flips() {
        let piece = Confetto::new(3, 0.);
        let frames: Vec<([(f32, f32); 4], bool)> = (0..40)
            .map(|step| piece.corners((0., 0.), step as f32 * 0.05))
            .collect();
        let widths: Vec<f32> = frames
            .iter()
            .map(|(corners, _)| (corners[1].0 - corners[0].0).hypot(corners[1].1 - corners[0].1))
            .collect();
        let narrowest = widths.iter().copied().fold(f32::MAX, f32::min);
        let widest = widths.iter().copied().fold(0., f32::max);
        assert!(narrowest < 0.5 * widest);
        assert!(frames.iter().any(|(_, front)| *front));
        assert!(frames.iter().any(|(_, front)| !*front));
    }
}
