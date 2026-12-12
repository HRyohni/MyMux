//! Port of src/shared/pie.ts: the round "quick questions" menu behind a long press on Ask mymux.
//! Geometry, the SVG markup and the press/drag/release rules; drawing and events belong to the UI.

use serde::{Deserialize, Serialize};

/// A question sent straight away from the pie menu. `name` is the wedge label, `text` what is sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickAsk {
    pub id: String,
    pub name: String,
    pub text: String,
}

pub fn default_quick_asks() -> Vec<QuickAsk> {
    let ask = |id: &str, name: &str, text: &str| QuickAsk { id: id.into(), name: name.into(), text: text.into() };
    vec![
        ask("explain", "wtf is this", "WTF is this? Explain it to me in short."),
        ask("where", "where can i see/test", "Where can I see or test this?"),
    ]
}

pub const MAX_QUICK_ASKS: usize = 8;
/// How long Ask mymux must be held before the pie opens; a shorter press is a normal click.
pub const HOLD_MS: u64 = 280;

pub const R: f64 = 88.0;
/// The cancel button in the middle.
pub const CANCEL_R: f64 = 21.0;
/// Transparent space between the wedges and around the cancel button, in pixels.
pub const GAP: f64 = 5.0;
pub const INNER: f64 = CANCEL_R + GAP;
pub const LABEL_R: f64 = 58.0;

/// Start of the first wedge's centre in degrees: two wedges read best side by side, more from the top.
fn first_angle(n: usize) -> f64 {
    if n == 2 { 180.0 } else { -90.0 }
}

/// Which wedge a point relative to the centre falls in; None inside the hole, which means "nothing".
pub fn pie_index_at(dx: f64, dy: f64, n: usize) -> Option<usize> {
    if n == 0 || dx.hypot(dy) < INNER {
        return None;
    }
    let step = 360.0 / n as f64;
    let deg = dy.atan2(dx).to_degrees();
    let a = ((deg - first_angle(n) + step / 2.0) % 360.0 + 360.0) % 360.0;
    Some((a / step).floor() as usize % n)
}

/// Breaks a label into at most `max` lines of `width` characters, ending in an ellipsis if it does not fit.
pub fn pie_lines(name: &str, width: usize, max: usize) -> Vec<String> {
    let len = |s: &str| s.chars().count();
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in name.split_whitespace() {
        if !cur.is_empty() && len(&cur) + 1 + len(word) > width {
            lines.push(std::mem::replace(&mut cur, word.to_string()));
        } else if cur.is_empty() {
            cur = word.to_string();
        } else {
            cur = format!("{cur} {word}");
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    let overflow = lines.len() > max;
    let mut kept: Vec<String> = lines.into_iter().take(max).collect();
    if let Some(last) = kept.last_mut() {
        if overflow || len(last) > width {
            *last = format!("{}…", last.chars().take(width.saturating_sub(1)).collect::<String>());
        }
    }
    kept
}

fn polar(radius: f64, deg: f64) -> (f64, f64) {
    let a = deg.to_radians();
    (radius * a.cos(), radius * a.sin())
}

fn polar_s(radius: f64, deg: f64) -> String {
    let (x, y) = polar(radius, deg);
    format!("{x:.2} {y:.2}")
}

/// A ring segment; `gap` is cut in pixels, so the space between wedges stays even from hole to rim.
fn wedge_path(from: f64, to: f64, gap: f64) -> String {
    let trim = |radius: f64| (gap / 2.0 / radius).asin().to_degrees();
    let (a0, a1, b0, b1) = (from + trim(R), to - trim(R), from + trim(INNER), to - trim(INNER));
    let large = i32::from(a1 - a0 > 180.0);
    format!(
        "M{}L{}A{R} {R} 0 {large} 1 {}L{}A{INNER} {INNER} 0 {large} 0 {}Z",
        polar_s(INNER, b0),
        polar_s(R, a0),
        polar_s(R, a1),
        polar_s(INNER, b1),
        polar_s(INNER, b0)
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct PieLine {
    pub text: String,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PieWedge {
    pub name: String,
    /// SVG path in a viewBox centred on 0,0.
    pub path: String,
    pub lines: Vec<PieLine>,
}

/// Geometry of the wedges.
pub fn pie_wedges(names: &[String]) -> Vec<PieWedge> {
    let n = names.len();
    let step = 360.0 / n as f64;
    names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let mid = first_angle(n) + i as f64 * step;
            // A single wedge is the whole ring; an exact 360 degree arc would draw nothing.
            let half = if n == 1 { 179.99 } else { step / 2.0 };
            let (x, y) = polar(if n == 1 { 0.0 } else { LABEL_R }, mid);
            // Rounded like the TS, which parses the toFixed(2) text back.
            let (x, y) = ((x * 100.0).round() / 100.0, (y * 100.0).round() / 100.0);
            let lines = pie_lines(name, if n <= 4 { 12 } else { 9 }, if n <= 4 { 3 } else { 2 });
            let top = y - ((lines.len() as f64 - 1.0) * 12.0) / 2.0 + 3.5;
            PieWedge {
                name: name.clone(),
                path: wedge_path(mid - half, mid + half, if n == 1 { 0.0 } else { GAP }),
                lines: lines.into_iter().enumerate().map(|(k, text)| PieLine { text, x, y: top + k as f64 * 12.0 }).collect(),
            }
        })
        .collect()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The menu as SVG markup. `active` marks a wedge, `cancel_on` the middle button; style it with [`PIE_CSS`].
pub fn pie_svg(names: &[String], active: Option<usize>, cancel_on: bool, cancel_label: &str) -> String {
    let mut s = format!(r#"<svg class="pie" width="{w}" height="{w}" viewBox="{m} {m} {w} {w}">"#, w = R * 2.0, m = -R);
    for (i, w) in pie_wedges(names).iter().enumerate() {
        let on = if active == Some(i) { " on" } else { "" };
        s += &format!(r#"<g class="w{on}"><title>{}</title><path d="{}"></path><text>"#, esc(&w.name), w.path);
        for l in &w.lines {
            s += &format!(r#"<tspan x="{}" y="{}">{}</tspan>"#, l.x, l.y, esc(&l.text));
        }
        s += "</text></g>";
    }
    let on = if cancel_on { " on" } else { "" };
    s += &format!(
        r#"<g class="c{on}"><title>{}</title><circle r="{CANCEL_R}"></circle><path d="M-6 -6L6 6M6 -6L-6 6"></path></g></svg>"#,
        esc(cancel_label)
    );
    s
}

// Page stylesheets can define any custom property, so these names are ours and the page colours are the fallback.
pub const PIE_CSS: &str = r#"
  .pie { display: block; overflow: visible; animation: mymux-pie .12s ease-out; }
  @keyframes mymux-pie { from { opacity: 0; transform: scale(.8) } }
  .pie path { fill: var(--mymux-pie-bg, #161920); stroke: var(--mymux-pie-line, #343a47); stroke-width: 1; }
  .pie text { fill: var(--mymux-pie-fg, #e6e8ee); text-anchor: middle; pointer-events: none; font: 500 10.5px system-ui, -apple-system, "Segoe UI", sans-serif; }
  .pie .on path { fill: #d97757; }
  .pie .on text { fill: #000; }
  .pie .c circle { fill: var(--mymux-pie-bg, #161920); stroke: var(--mymux-pie-line, #343a47); stroke-width: 1; }
  .pie .c path { fill: none; stroke: var(--mymux-pie-fg, #e6e8ee); stroke-width: 2; stroke-linecap: round; }
  .pie .c.on circle { fill: #dc4a4a; stroke: #dc4a4a; }
  .pie .c.on path { stroke: #fff; }"#;

/// The area the menu must stay inside.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// What the UI should do after an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PieAction {
    None,
    Close,
    /// Close and send the quick ask with this index.
    Pick(usize),
}

/// The pie while it is open. It opens while the mouse button is still down. Releasing on a wedge
/// picks it. Letting go in the middle without having moved leaves the menu open for a normal
/// click; dragging back to the cancel button in the middle, clicking it or outside the menu, or
/// Esc closes it.
#[derive(Debug, Clone, PartialEq)]
pub struct PieMenu {
    /// Centre, kept inside the bounds.
    pub cx: f64,
    pub cy: f64,
    pub n: usize,
    held: bool,
    /// The highlighted wedge.
    pub current: Option<usize>,
    /// The cancel button is highlighted.
    pub cancel_on: bool,
    left_middle: bool,
}

impl PieMenu {
    pub fn open(x: f64, y: f64, n: usize, b: Bounds) -> Self {
        let fit = |v: f64, lo: f64, hi: f64| if lo > hi { (lo + hi) / 2.0 } else { v.clamp(lo, hi) };
        PieMenu {
            cx: fit(x, b.left + R + 4.0, b.right - R - 4.0),
            cy: fit(y, b.top + R + 4.0, b.bottom - R - 4.0),
            n,
            held: true,
            current: None,
            cancel_on: false,
            left_middle: false,
        }
    }

    /// Top-left corner of the 2R x 2R element.
    pub fn origin(&self) -> (f64, f64) {
        (self.cx - R, self.cy - R)
    }

    fn at(&self, x: f64, y: f64) -> Option<usize> {
        let (dx, dy) = (x - self.cx, y - self.cy);
        // While dragging only the direction counts, so an overshoot still lands on the wedge.
        if !self.held && dx.hypot(dy) > R { None } else { pie_index_at(dx, dy, self.n) }
    }

    pub fn on_move(&mut self, x: f64, y: f64) {
        self.current = self.at(x, y);
        if self.current.is_some() {
            self.left_middle = true;
        }
        self.cancel_on = self.current.is_none() && (self.left_middle || !self.held) && (x - self.cx).hypot(y - self.cy) < INNER;
    }

    /// `primary` is the left button.
    pub fn on_down(&mut self, x: f64, y: f64, primary: bool) -> PieAction {
        match if primary { self.at(x, y) } else { None } {
            None => PieAction::Close,
            Some(i) => {
                self.current = Some(i);
                PieAction::None
            }
        }
    }

    pub fn on_up(&mut self, primary: bool) -> PieAction {
        if !primary {
            return PieAction::None;
        }
        let Some(picked) = self.current else {
            let close = self.held && self.left_middle;
            self.held = false;
            return if close { PieAction::Close } else { PieAction::None };
        };
        self.held = false;
        PieAction::Pick(picked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn maps_directions_to_wedges_and_leaves_the_hole_empty() {
        assert_eq!(pie_index_at(0.0, 0.0, 2), None);
        assert_eq!(pie_index_at(-50.0, 0.0, 2), Some(0));
        assert_eq!(pie_index_at(50.0, 0.0, 2), Some(1));
        assert_eq!(pie_index_at(0.0, -50.0, 4), Some(0));
        assert_eq!(pie_index_at(50.0, 0.0, 4), Some(1));
        assert_eq!(pie_index_at(0.0, 50.0, 4), Some(2));
        assert_eq!(pie_index_at(-50.0, 0.0, 4), Some(3));
        assert_eq!(pie_index_at(50.0, 50.0, 1), Some(0));
        assert_eq!(pie_index_at(50.0, 0.0, 0), None);
    }

    #[test]
    fn stays_inside_a_wedge_up_to_its_edge_for_every_wedge_count() {
        for n in 1..=8 {
            for deg in (0..360).step_by(7) {
                let a = (deg as f64).to_radians();
                let i = pie_index_at(50.0 * a.cos(), 50.0 * a.sin(), n).unwrap();
                assert!(i < n);
            }
        }
    }

    #[test]
    fn wraps_labels_and_marks_what_does_not_fit() {
        assert_eq!(pie_lines("where can i see/test", 12, 3), ["where can i", "see/test"]);
        assert_eq!(pie_lines("jedan dva tri cetiri", 5, 2), ["jedan", "dva…"]);
        assert_eq!(pie_lines("nevjerojatnodugarijec", 9, 2), ["nevjeroj…"]);
    }

    #[test]
    fn gives_every_wedge_a_path_and_its_label() {
        let w = pie_wedges(&names(&["jedan", "dva", "tri"]));
        assert_eq!(w.len(), 3);
        assert_eq!(w[1].lines[0].text, "dva");
        assert!(!pie_wedges(&names(&["sam"]))[0].path.contains("NaN"));
        assert!(pie_svg(&names(&["a<b"]), Some(0), false, "Odustani").contains("a&lt;b"));
    }

    #[test]
    fn picks_on_release_and_stays_open_after_a_still_press() {
        let b = Bounds { left: 0.0, top: 0.0, right: 1000.0, bottom: 1000.0 };
        let mut p = PieMenu::open(500.0, 500.0, 4, b);
        p.on_move(500.0, 400.0);
        assert_eq!(p.current, Some(0));
        assert_eq!(p.on_up(true), PieAction::Pick(0));

        let mut p = PieMenu::open(500.0, 500.0, 4, b);
        assert_eq!(p.on_up(true), PieAction::None);
        p.on_move(560.0, 500.0);
        assert_eq!(p.on_down(560.0, 500.0, true), PieAction::None);
        assert_eq!(p.on_up(true), PieAction::Pick(1));

        let mut p = PieMenu::open(500.0, 500.0, 4, b);
        p.on_move(500.0, 400.0);
        p.on_move(500.0, 500.0);
        assert!(p.cancel_on);
        assert_eq!(p.on_up(true), PieAction::Close);

        let p = PieMenu::open(5.0, 5.0, 2, b);
        assert_eq!((p.cx, p.cy), (R + 4.0, R + 4.0));
    }
}
