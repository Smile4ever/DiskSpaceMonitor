//! Draws the tray icon: the free space in GB on a coloured square.
use crate::monitor::Level;

pub const SIZE: usize = 32;

/// Three columns by five rows; each row is three bits.
fn glyph(c: char) -> [u8; 5] {
    match c {
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [7, 1, 7, 4, 7],
        '3' => [7, 1, 7, 1, 7],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 7, 1, 7],
        '6' => [7, 4, 7, 5, 7],
        '7' => [7, 1, 1, 1, 1],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 7],
        'T' => [7, 2, 2, 2, 2],
        _ => [0; 5],
    }
}

pub fn text(free: f64) -> String {
    if free >= 1000.0 {
        // Above 99 TB the exact number no longer matters.
        format!("{:.0}T", (free / 1024.0).clamp(1.0, 99.0))
    } else {
        format!("{:.0}", free.max(0.0).floor())
    }
}

pub fn draw(free: f64, level: Level) -> Vec<u8> {
    let back = match level {
        Level::Critical => [200, 30, 30, 255],
        Level::Low => [190, 95, 0, 255],
        Level::Fine => [25, 120, 65, 255],
    };
    let mut pixels = back.repeat(SIZE * SIZE);
    let text = text(free);
    let count = text.len();
    let (sx, sy, gap) = if count >= 3 { (3, 4, 2) } else { (4, 5, 4) };
    let left = (SIZE - (count * 3 * sx + (count - 1) * gap)) / 2;
    let top = (SIZE - 5 * sy) / 2;
    for (i, c) in text.chars().enumerate() {
        for (row, bits) in glyph(c).iter().enumerate() {
            for column in (0..3).filter(|column| bits & (4 >> column) != 0) {
                for y in 0..sy {
                    for x in 0..sx {
                        let px = left + i * (3 * sx + gap) + column * sx + x;
                        let at = ((top + row * sy + y) * SIZE + px) * 4;
                        pixels[at..at + 4].fill(255);
                    }
                }
            }
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_size_fits() {
        for free in [-1.0, 0.0, 9.9, 42.0, 137.5, 999.9, 1000.0, 20_000.0, 1e9] {
            assert!(text(free).len() <= 3);
            assert_eq!(draw(free, Level::Fine).len(), SIZE * SIZE * 4);
        }
        assert_eq!(text(137.9), "137");
        assert_eq!(text(2048.0), "2T");
    }
}
