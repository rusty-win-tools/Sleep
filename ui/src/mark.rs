type Segment = (i16, i16, i16, i16);

pub(super) fn design(_name: &str) -> ([u8; 3], &'static [Segment]) {
    let color = [110, 199, 255];
    let lines: &[Segment] = &[
        (30, 11, 21, 14),
        (21, 14, 15, 20),
        (15, 20, 12, 29),
        (12, 29, 13, 38),
        (13, 38, 18, 46),
        (18, 46, 26, 51),
        (26, 51, 35, 52),
        (35, 52, 44, 49),
        (44, 49, 51, 41),
        (51, 41, 52, 36),
        (52, 36, 44, 39),
        (44, 39, 35, 38),
        (35, 38, 27, 32),
        (27, 32, 24, 24),
        (24, 24, 25, 17),
        (25, 17, 30, 11),
        (37, 14, 50, 14),
        (50, 14, 37, 28),
        (37, 28, 50, 28),
    ];
    (color, lines)
}

pub fn pixels(name: &str) -> Vec<u8> {
    let (color, lines) = design(name);
    let mut pixels = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64 {
        for x in 0..64 {
            let (x, y) = (x as f32, y as f32);
            let outside = (x - x.clamp(14., 49.)).hypot(y - y.clamp(14., 49.)) > 14.;
            let distance = lines
                .iter()
                .map(|&(x1, y1, x2, y2)| {
                    let (a, b) = (x - x1 as f32, y - y1 as f32);
                    let (dx, dy) = ((x2 - x1) as f32, (y2 - y1) as f32);
                    let p = ((a * dx + b * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
                    (a - dx * p).hypot(b - dy * p)
                })
                .fold(64., f32::min);
            let coverage = (2.65 - distance).clamp(0., 1.);
            for (bg, fg) in [17u8, 26, 40].iter().zip(color) {
                pixels.push((*bg as f32 * (1. - coverage) + fg as f32 * coverage) as u8);
            }
            pixels.push(if outside { 0 } else { 255 });
        }
    }
    pixels
}
