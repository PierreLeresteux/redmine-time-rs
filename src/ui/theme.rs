use gpui::{
    App, Div, FontWeight, Global, Hsla, Pixels, Refineable as _, SharedString, Styled, Window, div,
    px, white,
};
use gpui_kit::component::{Colorize as _, ThemeColor};

use crate::domain::Language;
use crate::i18n::{self, Arg};

/// The colours the views draw with, by role, taken from the kit theme in use and made readable when the theme's own are
/// too faint.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    /// The window, behind the entry list.
    pub background: Hsla,
    /// Side panels and dialog bodies, one step off the background.
    pub surface: Hsla,
    /// The list's entry cards, lighter than the window so that they stand out from it.
    pub card: Hsla,
    /// Menus, dialogs and popovers.
    pub raised: Hsla,
    /// Hovered rows, progress tracks and read-only areas.
    pub muted: Hsla,
    /// The empty part of a week's bar, seen on a side panel, on a selected week's tint and on a hovered week.
    pub track: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub accent_soft: Hsla,
    pub on_accent_soft: Hsla,
    pub success: Hsla,
    pub success_soft: Hsla,
    pub on_success_soft: Hsla,
    pub warning: Hsla,
    pub warning_soft: Hsla,
    pub on_warning_soft: Hsla,
    pub danger: Hsla,
    pub on_danger: Hsla,
    pub danger_soft: Hsla,
    pub on_danger_soft: Hsla,
    /// Things that are neither good nor bad but stand apart: an impersonated user, a pending leave.
    pub highlight: Hsla,
    pub highlight_soft: Hsla,
    pub on_highlight_soft: Hsla,
}

// WCAG AA minimum contrast for text, and for the boundaries of controls: https://www.w3.org/TR/WCAG21/#contrast-minimum
pub(crate) const TEXT_CONTRAST: f32 = 4.5;
const CONTROL_CONTRAST: f32 = 3.0;
pub(crate) const BORDER_CONTRAST: f32 = 1.4;
const LIGHTNESS_STEP: f32 = 0.01;
const LIGHT_CARD_WHITE_SHARE: f32 = 0.6;
// Near-black is harsh behind text; #121212, the floor Material Design suggests for dark themes, is about 0.07.
const DARK_MIN_LIGHTNESS: f32 = 0.07;
// The white laid over a dark background for each layer, as Material Design elevation does.
const DARK_SURFACE_WHITE_SHARE: f32 = 0.03;
const DARK_CARD_WHITE_SHARE: f32 = 0.05;
const DARK_RAISED_WHITE_SHARE: f32 = 0.08;
const DARK_MUTED_WHITE_SHARE: f32 = 0.11;

fn whitened(color: Hsla, share: f32) -> Hsla {
    color.blend(white().opacity(share))
}

struct Layers {
    background: Hsla,
    surface: Hsla,
    card: Hsla,
    raised: Hsla,
    muted: Hsla,
}

fn layers(kit: &ThemeColor, dark: bool) -> Layers {
    if !dark {
        return Layers {
            background: kit.background,
            surface: kit.muted.mix(kit.background, 0.5),
            card: whitened(kit.background, LIGHT_CARD_WHITE_SHARE),
            raised: kit.popover,
            muted: kit.muted,
        };
    }
    let background = Hsla {
        l: kit.background.l.max(DARK_MIN_LIGHTNESS),
        ..kit.background
    };
    let muted = background.blend(kit.muted);
    let muted_floor = whitened(background, DARK_MUTED_WHITE_SHARE);
    Layers {
        background,
        surface: whitened(background, DARK_SURFACE_WHITE_SHARE),
        card: whitened(background, DARK_CARD_WHITE_SHARE),
        raised: whitened(background, DARK_RAISED_WHITE_SHARE),
        muted: if muted.l > muted_floor.l {
            muted
        } else {
            muted_floor
        },
    }
}

fn relative_luminance(color: Hsla) -> f32 {
    let rgb = color.to_rgb();
    let linear = |channel: f32| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(rgb.r) + 0.7152 * linear(rgb.g) + 0.0722 * linear(rgb.b)
}

/// The WCAG contrast ratio between `color`, drawn over `background`, and `background`.
pub fn contrast(color: Hsla, background: Hsla) -> f32 {
    let drawn = relative_luminance(background.blend(color));
    let behind = relative_luminance(background);
    (drawn.max(behind) + 0.05) / (drawn.min(behind) + 0.05)
}

fn readable(color: Hsla, backgrounds: &[Hsla], ratio: f32) -> Hsla {
    let darker = relative_luminance(color) <= relative_luminance(backgrounds[0]);
    let step = if darker {
        -LIGHTNESS_STEP
    } else {
        LIGHTNESS_STEP
    };
    let mut adjusted = color;
    while backgrounds
        .iter()
        .any(|behind| contrast(adjusted, *behind) < ratio)
        && (0.0..=1.0).contains(&(adjusted.l + step))
    {
        adjusted.l += step;
    }
    adjusted
}

impl Theme {
    /// The app's colours over the kit's `colors` for the same mode.
    pub fn over(kit: &ThemeColor, dark: bool) -> Theme {
        let soft = if dark { 0.2 } else { 0.12 };
        let Layers {
            background,
            surface,
            card,
            raised,
            muted,
        } = layers(kit, dark);
        let behind = [background, surface, card];
        let text = |color| readable(color, &behind, TEXT_CONTRAST);
        let on_tint = |color: Hsla, tint: Hsla| {
            let tinted = behind.map(|background| background.blend(tint.opacity(soft)));
            readable(color, &tinted, TEXT_CONTRAST)
        };
        let accent = readable(kit.primary, &behind, CONTROL_CONTRAST);
        let on_accent = readable(kit.primary_foreground, &[accent], TEXT_CONTRAST);
        let accent = readable(accent, &[on_accent], TEXT_CONTRAST);
        let (success, warning, danger, highlight) = (
            text(kit.green),
            text(kit.yellow),
            text(kit.red),
            text(kit.blue),
        );
        Theme {
            dark,
            background,
            surface,
            card,
            raised,
            muted,
            track: readable(
                muted,
                &[surface, surface.blend(accent.opacity(soft)), muted],
                BORDER_CONTRAST,
            ),
            border: readable(kit.border, &behind, BORDER_CONTRAST),
            text: text(kit.foreground),
            text_muted: text(kit.muted_foreground),
            accent,
            on_accent,
            accent_soft: accent.opacity(soft),
            on_accent_soft: on_tint(accent, accent),
            success,
            success_soft: success.opacity(soft),
            on_success_soft: on_tint(success, success),
            warning,
            warning_soft: warning.opacity(soft),
            on_warning_soft: on_tint(warning, warning),
            danger,
            on_danger: white(),
            danger_soft: danger.opacity(soft),
            on_danger_soft: on_tint(danger, danger),
            highlight,
            highlight_soft: highlight.opacity(soft),
            on_highlight_soft: on_tint(highlight, highlight),
        }
    }
}

impl Global for Theme {}

pub const RADIUS_SM: Pixels = px(6.);
pub const RADIUS_MD: Pixels = px(8.);
pub const RADIUS_LG: Pixels = px(12.);
/// Where the week rail, the month summary and the form start their content, below the top bar.
pub const COLUMN_TOP: Pixels = px(16.);

/// The five text styles of the app, smallest first.
pub trait Typography: Styled + Sized {
    fn caption(self) -> Self {
        self.text_xs()
    }

    fn body(self) -> Self {
        self.text_sm()
    }

    fn heading(self) -> Self {
        self.text_sm().font_weight(FontWeight::SEMIBOLD)
    }

    fn title(self) -> Self {
        self.text_lg().font_weight(FontWeight::SEMIBOLD)
    }

    fn display(self) -> Self {
        self.text_2xl().font_weight(FontWeight::BOLD)
    }
}

impl<E: Styled> Typography for E {}

// gpui gives its layout no text baselines, so `items_baseline` lines up the bottoms of the lines instead. This is the
// bottom padding that puts the baseline of `small` text on that of `large` text when both lines end together.
pub fn baseline_lift(large: fn(Div) -> Div, small: fn(Div) -> Div, window: &Window) -> Pixels {
    baseline_height(large, window) - baseline_height(small, window)
}

// gpui centres the glyphs, from ascent to descent, in the line height.
fn baseline_height(typography: fn(Div) -> Div, window: &Window) -> Pixels {
    let mut style = window.text_style();
    style.refine(typography(div()).text_style());
    let rem = window.rem_size();
    let size = style.font_size.to_pixels(rem);
    let fonts = window.text_system();
    let font = fonts.resolve_font(&style.font());
    let ascent = fonts.ascent(font, size);
    let descent = -fonts.descent(font, size);
    (style.line_height_in_pixels(rem) - ascent + descent) / 2.
}

/// The interface language, switched at runtime from the settings.
#[derive(Clone, Copy, Debug)]
pub struct UiLanguage(pub Language);

impl Global for UiLanguage {}

pub fn theme(cx: &App) -> Theme {
    *cx.global::<Theme>()
}

pub fn language(cx: &App) -> Language {
    cx.global::<UiLanguage>().0
}

pub fn tr(cx: &App, key: &str) -> SharedString {
    i18n::text(language(cx), key).into()
}

pub fn trf(cx: &App, key: &str, args: &[Arg]) -> SharedString {
    i18n::format(language(cx), key, args).into()
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn smaller_text_is_raised_onto_the_baseline_of_larger_text(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|window, _| {
            assert_eq!(px(0.), baseline_lift(Div::body, Div::body, window));
            assert!(baseline_lift(Div::display, Div::body, window) > px(0.));
        });
    }
}
