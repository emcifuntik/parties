//! The ring that closes while a file is being saved.

use lurq::{components::Svg, node::color::Color, svg::SvgData};

/// How large the ring is, and its line.
pub(super) const RING: f32 = 30.0;
const RING_LINE: f32 = 2.0;

/// A ring that is closed in `lit` as far as `percent` says, from its top on.
pub(super) fn ring(percent: u8, unlit: Color, lit: Color) -> Svg {
    Svg::new(SvgData::from_str(&ring_source(percent, unlit, lit))).size(RING, RING)
}

fn ring_source(percent: u8, unlit: Color, lit: Color) -> String {
    let middle = RING / 2.0;
    let radius = middle - RING_LINE / 2.0;
    let line = |color: Color| {
        format!(
            r##"fill="none" stroke-width="{RING_LINE}" stroke="#{:02x}{:02x}{:02x}" stroke-opacity="{:.3}""##,
            color.r(),
            color.g(),
            color.b(),
            f32::from(color.a()) / 255.0
        )
    };
    // An arc that ends where it begins is none: the last percent stays open.
    let share = f32::from(percent.min(99)) / 100.0;
    let (sin, cos) = (share * std::f32::consts::TAU).sin_cos();
    let (x, y) = (middle + radius * sin, middle - radius * cos);
    let long = u8::from(share > 0.5);
    let top = middle - radius;
    format!(
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}">"#,
            r#"<circle cx="{middle}" cy="{middle}" r="{radius}" {unlit}/>"#,
            r#"<path d="M{middle} {top}A{radius} {radius} 0 {long} 1 {x:.2} {y:.2}" {lit}/></svg>"#,
        ),
        size = RING,
        middle = middle,
        radius = radius,
        unlit = line(unlit),
        top = top,
        long = long,
        x = x,
        y = y,
        lit = line(lit),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: Color = Color::new(255, 255, 255, 255);

    /// The end of the arc, and whether it goes the long way round.
    fn arc(percent: u8) -> String {
        let source = ring_source(percent, WHITE, WHITE);
        let arc = source.split(" 0 ").last().unwrap();
        arc.split('"').next().unwrap().to_owned()
    }

    #[test]
    fn the_ring_closes_as_the_file_comes() {
        assert_eq!(arc(25), "0 1 29.00 15.00");
        assert_eq!(arc(50), "0 1 15.00 29.00");
        assert_eq!(arc(75), "1 1 1.00 15.00");
        // Whole it would be nothing.
        assert_eq!(arc(100), arc(99));
    }
}
