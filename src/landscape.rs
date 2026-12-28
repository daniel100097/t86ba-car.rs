//! The landscape behind the start page, computed by build.rs with 16 samples per
//! pixel. The device only copies the finished picture.
#![expect(
    clippy::suboptimal_flops,
    reason = "fused multiplication is slow on computers without it"
)]
use crate::whole;

const WIDTH: u16 = 1024;
const HEIGHT: u16 = 600;
/// In both directions within each pixel.
const SAMPLES: [f32; 4] = [0.125, 0.375, 0.625, 0.875];

type Rgb = [f32; 3];

fn rgb(c: u32) -> Rgb {
    let [_, r, g, b] = c.to_be_bytes();
    [r, g, b].map(f32::from)
}

fn mix(mut a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0., 1.);
    a.iter_mut().zip(b).for_each(|(a, b)| *a += (b - *a) * t);
    a
}

/// A silhouette: its height above the ground line at every pixel column.
struct Ridge {
    colour: Rgb,
    top: Vec<f32>,
}

impl Ridge {
    fn new(colour: u32, rough: f32, peaks: &[(f32, f32)]) -> Self {
        let mut seed = 12345u32;
        let mut jagged = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [high, ..] = seed.to_be_bytes();
            f32::from(high) / 256. * rough
        };
        let height = |x: f32| {
            peaks.windows(2).find_map(|pair| match *pair {
                [(x0, y0), (x1, y1)] if x <= x1 => Some(y0 + (y1 - y0) * (x - x0) / (x1 - x0)),
                _ => None,
            })
        };
        let top = (0..=WIDTH)
            .filter_map(|x| height(x.into()))
            .map(|y| y - jagged())
            .collect();
        Self {
            colour: rgb(colour),
            top,
        }
    }

    fn covers(&self, x: f32, y: f32) -> bool {
        let rest = self.top.get(usize::from(whole(x))..);
        let Some([left, right, ..]) = rest else {
            return false;
        };
        y >= left * (1. - x.fract()) + right * x.fract()
    }
}

const STARS: [(f32, f32, f32); 10] = [
    (469., 64., 1.1),
    (539., 102., 1.1),
    (508., 160., 1.1),
    (600., 41., 1.1),
    (698., 91., 1.2),
    (830., 68., 1.2),
    (653., 143., 1.2),
    (952., 106., 1.2),
    (579., 135., 2.),
    (750., 37., 1.1),
];
/// Bright clouds in front of the sun: x, y, width.
const STREAKS: [(f32, f32, f32); 5] = [
    (828., 203., 138.),
    (880., 198., 120.),
    (610., 224., 113.),
    (560., 231., 123.),
    (787., 248., 134.),
];
/// Foot and height.
const TREES: [(f32, f32, f32); 9] = [
    (568., 389., 93.),
    (600., 379., 45.),
    (618., 376., 59.),
    (961., 377., 90.),
    (921., 378., 54.),
    (940., 387., 80.),
    (1002., 397., 143.),
    (973., 406., 109.),
    (522., 414., 140.),
];

fn sample(x: f32, y: f32, ridges: &[Ridge]) -> Rgb {
    let mut c = if y < 145. {
        mix(rgb(0x0010_253b), rgb(0x0045_7a88), y / 145.)
    } else {
        mix(rgb(0x0045_7a88), rgb(0x00ff_ac78), (y - 145.) / 146.)
    };
    let within = |cx: f32, cy: f32, r: f32| (x - cx).powi(2) + (y - cy).powi(2) <= r * r;
    if STARS.iter().any(|&(sx, sy, r)| within(sx, sy, r)) {
        c = rgb(0x00ad_d7d9);
    }
    let distance = (x - 772.5).powi(2) + (y - 233.5).powi(2);
    let glow = (29000. - distance).max(0.);
    c = mix(c, rgb(0x00ff_ad6b), glow * glow / 8e6 / 256.);
    if within(772.5, 233.5, 69.5) {
        c = rgb(0x00ff_dfa1);
    }
    for (left, top, width) in STREAKS {
        // Thin out towards both ends.
        let along = (x - left) / width;
        if (top..top + 2.).contains(&y) && (0. ..=1.).contains(&along) {
            c = mix(c, rgb(0x00f7_c69a), (along.min(1. - along) * 6.).min(1.));
        }
    }
    for ridge in ridges {
        if ridge.covers(x, y) {
            c = ridge.colour;
        }
    }
    if y >= 356. {
        c = mix(rgb(0x0028_505a), rgb(0x000b_1c2a), (y - 356.) / 200.);
    }
    for (foot, bottom, height) in TREES {
        let n = y - (bottom - height);
        if (0. ..height).contains(&n) {
            // Four tiers of branches on a widening trunk.
            let width = (n * 20. / height + (n * 4. % height) * 10. / height) * height / 142.;
            if (x - foot - 0.5).abs() <= width + 0.5 {
                c = rgb(0x000c_2432);
            }
        }
    }
    let n = y - 356.;
    if n >= 0. {
        // Quadratic sections give the road a narrow vanishing point.
        let middle = 798.
            - if n < 36. {
                (36. - n).powi(2) / 20.
            } else {
                (n - 36.).powi(2) / 80.
            };
        let half = 3. + n * 3. / 8. + n * n / 120.;
        let edge = 1. + n / 24.;
        let side = x - middle;
        if side.abs() <= half + 8. {
            c = rgb(0x0015_2635);
        }
        if side.abs() <= half {
            c = rgb(0x0034_4452);
            if side < edge - half {
                c = rgb(0x0089_b0ad);
            } else if side > half - edge {
                c = rgb(0x00b6_ccc0);
            }
        }
        let dashes = [
            (2., 5.),
            (8., 12.),
            (16., 22.),
            (30., 40.),
            (52., 68.),
            (93., 122.),
            (158., 200.),
        ];
        if side.abs() <= edge && dashes.iter().any(|&(from, to)| (from..to).contains(&n)) {
            c = rgb(0x00ff_ce84);
        }
    }
    // Keep controls legible side the full range of sky colours.
    let shade = ((640. - x) / 320.)
        .max((100. - y) / 128.)
        .max((y - 470.) / 150.);
    mix(c, rgb(0x000a_1724), shade)
}

/// Rows of red, green and blue, each byte as the difference to the pixel on its
/// left, which compresses to a fraction.
pub fn render() -> Vec<u8> {
    let ridges = [
        Ridge::new(
            0x0083_6776,
            2.,
            &[
                (0., 280.),
                (492., 195.),
                (575., 234.),
                (610., 220.),
                (677., 261.),
                (725., 246.),
                (757., 269.),
                (784., 256.),
                (814., 269.),
                (917., 206.),
                (935., 220.),
                (1024., 161.),
            ],
        ),
        Ridge::new(
            0x0040_546a,
            3.,
            &[
                (0., 270.),
                (427., 225.),
                (506., 246.),
                (574., 262.),
                (624., 285.),
                (673., 278.),
                (766., 310.),
                (850., 267.),
                (885., 270.),
                (980., 200.),
                (1024., 194.),
            ],
        ),
        Ridge::new(
            0x0023_465a,
            6.,
            &[
                (0., 320.),
                (443., 190.),
                (550., 267.),
                (574., 271.),
                (632., 309.),
                (683., 321.),
                (739., 337.),
                (832., 303.),
                (882., 297.),
                (947., 251.),
                (1024., 226.),
            ],
        ),
        Ridge::new(
            0x0012_3142,
            10.,
            &[
                (0., 269.),
                (401., 228.),
                (514., 287.),
                (592., 311.),
                (667., 344.),
                (750., 361.),
                (880., 331.),
                (977., 290.),
                (1024., 279.),
            ],
        ),
    ];
    let mut out = Vec::new();
    for y in 0..HEIGHT {
        let mut left = [0u8; 3];
        for x in 0..WIDTH {
            let mut sum = [0.; 3];
            for dy in SAMPLES {
                for dx in SAMPLES {
                    let c = sample(f32::from(x) + dx, f32::from(y) + dy, &ridges);
                    sum.iter_mut().zip(c).for_each(|(sum, c)| *sum += c / 16.);
                }
            }
            for (left, value) in left.iter_mut().zip(sum) {
                let [_, value] = whole(value.round()).to_be_bytes();
                out.push(value.wrapping_sub(*left));
                *left = value;
            }
        }
    }
    out
}
