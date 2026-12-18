//! A picture as the model wants it: scaled to a fixed number of pixels whatever its shape, then
//! cut into squares of 16 pixels, each with its column and row.

use crate::{Error, Result};

/// Pixels on the side of a square.
const PATCH: usize = 16;
/// The model joins 3 × 3 squares into one token: the sides are multiples of 48 pixels.
const POOL: usize = 3;
const SIDE: usize = PATCH * POOL;
/// Numbers in a square: red, green and blue of each pixel.
pub(crate) const PATCH_VALUES: usize = PATCH * PATCH * 3;

/// How many tokens a picture may take: more show smaller things, and take longer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    Low,
    Medium,
    High,
}

impl Detail {
    fn tokens(self) -> usize {
        match self {
            Detail::Low => 70,
            Detail::Medium => 140,
            Detail::High => 280,
        }
    }
}

/// Upright pixels, from the top left: red, green, blue.
#[derive(Debug, Clone)]
pub struct Picture {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

/// A picture cut into squares, filled with empty ones up to the number `Detail` allows.
pub(crate) struct Patches {
    pub values: Vec<f32>,
    /// Column and row of each square, -1 for the empty ones.
    pub positions: Vec<i64>,
    /// Squares, with the empty ones.
    pub count: usize,
    pub tokens: usize,
}

impl Picture {
    /// `None` when the number of bytes does not match the size.
    pub fn new(width: usize, height: usize, rgb: Vec<u8>) -> Option<Picture> {
        (width > 0 && height > 0 && rgb.len() == width * height * 3).then_some(Picture { width, height, rgb })
    }

    pub(crate) fn patches(&self, detail: Detail) -> Result<Patches> {
        let (width, height) = target_size(self.width, self.height, detail).ok_or(Error::Picture)?;
        let pixels = self.scaled(width, height);
        let (columns, rows) = (width / PATCH, height / PATCH);
        let count = detail.tokens() * POOL * POOL;
        let mut values = Vec::with_capacity(count * PATCH_VALUES);
        let mut positions = Vec::with_capacity(count * 2);
        for row in 0..rows {
            for column in 0..columns {
                for line in 0..PATCH {
                    let start = ((row * PATCH + line) * width + column * PATCH) * 3;
                    values.extend_from_slice(&pixels[start..start + PATCH * 3]);
                }
                positions.extend([column as i64, row as i64]);
            }
        }
        values.resize(count * PATCH_VALUES, 0.0);
        positions.resize(count * 2, -1);
        Ok(Patches { values, positions, count, tokens: columns * rows / (POOL * POOL) })
    }

    /// The picture at another size, values from 0 to 1. Bicubic; when it shrinks, each pixel
    /// takes in all those it stands for.
    fn scaled(&self, width: usize, height: usize) -> Vec<f32> {
        // Across, only the pixels: the lines stay those of the picture.
        let across = weights(self.width, width);
        let mut lines = vec![0f32; width * self.height * 3];
        for (line, out) in self.rgb.chunks_exact(self.width * 3).zip(lines.chunks_exact_mut(width * 3)) {
            for ((first, weights), pixel) in across.iter().zip(out.as_chunks_mut::<3>().0) {
                for (source, weight) in line[first * 3..].as_chunks::<3>().0.iter().zip(weights) {
                    for (value, color) in pixel.iter_mut().zip(source) {
                        *value += f32::from(*color) * weight;
                    }
                }
            }
        }
        let mut out = vec![0f32; width * height * 3];
        for ((first, weights), line) in
            weights(self.height, height).iter().zip(out.chunks_exact_mut(width * 3))
        {
            for (source, weight) in lines[first * width * 3..].chunks_exact(width * 3).zip(weights) {
                for (value, color) in line.iter_mut().zip(source) {
                    *value += color * weight;
                }
            }
            // Whole steps of colour, as in the pictures the model learnt from.
            for value in line {
                *value = value.round().clamp(0.0, 255.0) / 255.0;
            }
        }
        out
    }
}

/// Width and height to scale to: the shape is kept, the sides are multiples of 48, and the
/// squares are as many as `detail` allows.
fn target_size(width: usize, height: usize, detail: Detail) -> Option<(usize, usize)> {
    let tokens = detail.tokens();
    let scale = ((tokens * SIDE * SIDE) as f64 / (width * height) as f64).sqrt();
    let fit = |side: usize| (scale * side as f64 / SIDE as f64).floor() as usize;
    // A very long picture is one token high (or wide).
    let (across, down) = match (fit(width), fit(height)) {
        (0, 0) => return None,
        (across, 0) => (across.min(tokens), 1),
        (0, down) => (1, down.min(tokens)),
        both => both,
    };
    Some((across * SIDE, down * SIDE))
}

/// For each pixel of the new side: the first one of the old side it takes from, and how much of
/// it and of the next ones.
fn weights(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
    let scale = from as f64 / to as f64;
    let spread = scale.max(1.0);
    (0..to)
        .map(|i| {
            let center = (i as f64 + 0.5) * scale;
            let first = (center - 2.0 * spread).round().max(0.0) as usize;
            let last = ((center + 2.0 * spread).round() as usize).min(from);
            let raw: Vec<f64> = (first..last).map(|x| cubic((x as f64 + 0.5 - center) / spread)).collect();
            let sum: f64 = raw.iter().sum();
            (first, raw.iter().map(|w| (w / sum) as f32).collect())
        })
        .collect()
}

/// The bicubic curve of Catmull and Rom.
fn cubic(x: f64) -> f64 {
    let x = x.abs();
    if x < 1.0 {
        (1.5 * x - 2.5) * x * x + 1.0
    } else if x < 2.0 {
        ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_fill_the_tokens_and_keep_the_shape() {
        // 640 × 480 takes 266 tokens of 280, as the authors of the model count them.
        assert_eq!(target_size(640, 480, Detail::High), Some((19 * 48, 14 * 48)));
        assert_eq!(target_size(480, 480, Detail::High), Some((16 * 48, 16 * 48)));
        assert_eq!(target_size(480, 640, Detail::Medium), Some((10 * 48, 13 * 48)));
        assert_eq!(target_size(100_000, 10, Detail::Low), Some((70 * 48, 48)));
    }

    #[test]
    fn squares_have_their_place_and_empty_ones_follow() {
        let picture = Picture::new(640, 480, vec![255; 640 * 480 * 3]).unwrap();
        let patches = picture.patches(Detail::High).unwrap();
        assert_eq!((patches.count, patches.tokens), (2520, 266));
        assert_eq!(patches.values.len(), 2520 * 768);
        assert_eq!(patches.positions[..4], [0, 0, 1, 0]);
        // The sum the model's own code gives for a picture of this size.
        assert_eq!(patches.positions.iter().sum::<i64>(), 115_857);
        assert_eq!(patches.values[0], 1.0);
        assert_eq!(patches.values[266 * 9 * 768], 0.0);
    }

    #[test]
    fn scaling_keeps_flat_colours_and_the_side_they_are_on() {
        // Left half red, right half blue.
        let rgb: Vec<u8> =
            (0..100 * 60).flat_map(|i| if i % 100 < 50 { [200, 0, 0] } else { [0, 0, 100] }).collect();
        let scaled = Picture::new(100, 60, rgb).unwrap().scaled(48, 96);
        assert_eq!(scaled.len(), 48 * 96 * 3);
        assert_eq!(scaled[..3], [200.0 / 255.0, 0.0, 0.0]);
        assert_eq!(scaled[47 * 3..48 * 3], [0.0, 0.0, 100.0 / 255.0]);
    }

    #[test]
    fn wrong_sizes_are_refused() {
        assert!(Picture::new(2, 2, vec![0; 11]).is_none());
        assert!(Picture::new(0, 2, vec![]).is_none());
    }
}
