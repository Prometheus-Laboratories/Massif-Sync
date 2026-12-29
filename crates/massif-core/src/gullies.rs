//! Gullies and ribs on the slopes of a real place, below what its data
//! tells.
//!
//! The heights of the world come 30 m apart: read at a block every metre or
//! two, a mountainside is a smooth sheet between them, a dune rather than a
//! rock face. [`Gullies`] cuts into it what water would: furrows that run
//! down the slope the data gives, as deep as it is steep, and finer ones
//! down their sides, half as wide each time, to a few blocks. What the data
//! tells stays: the furrows are as much over it as under it, none wider than
//! a few of its samples, and none lies on flat ground or by the water.
//!
//! No water is simulated: each octave is a field of stripes along the slope
//! (a sum of waves around points strewn on a grid, after the erosion noises
//! of Clay John and Rune Skovbo Johansen), the slope turned by the octaves
//! before it so that furrows branch. A column's height depends on the
//! samples around it alone, so it is the same whatever tile asks for it.

use crate::real::Samples;

/// The widest furrows, in samples of the data: what is as wide as this and
/// over is the data's own to tell.
const WIDEST: f64 = 3.5;
/// The narrowest furrows a map of blocks shows, in blocks.
pub const NARROWEST: f64 = 5.0;
/// Octaves at most.
const OCTAVES: usize = 6;
/// How deep a furrow is either way at full strength, over its width and the
/// slope it runs down (a rise over a run).
const DEPTH: f32 = 0.16;
/// Slopes under the first have no furrow, over the second whole ones.
const GENTLE: (f32, f32) = (0.10, 0.45);
/// The steepest slope that makes furrows deeper.
const STEEPEST: f32 = 1.5;
/// The least the land stands over the water after its furrows, in metres.
const OVER_WATER: f32 = 0.3;

pub struct Gullies {
    /// The width of each octave's furrows, in blocks, widest first.
    waves: Vec<f64>,
    strength: f32,
    metres_per_block: f32,
    /// The real height the water stands at.
    water: f32,
    /// How whole the furrows are at each sample: none (0) by the water.
    calm: Vec<u8>,
}

impl Gullies {
    /// The gullies of `s`, whose data is `data_metres` apart; `None` where
    /// there is nothing to add: no strength, or none of `narrowest` blocks and
    /// over the data does not tell.
    pub fn new(s: &Samples, blocks_per_metre: f64, data_metres: f64, strength: f32, water: f32, narrowest: f64) -> Option<Gullies> {
        let widest = WIDEST * data_metres * blocks_per_metre;
        let waves: Vec<f64> = (0..OCTAVES as i32).map(|k| widest / 2f64.powi(k)).take_while(|&w| w >= narrowest).collect();
        if waves.is_empty() || strength <= 0.0 {
            return None;
        }
        let dry: Vec<bool> = s.metres.iter().enumerate().map(|(k, &m)| m > water && s.lakes.level(k).is_none()).collect();
        let whole = (0.5 * widest / s.spacing).max(1.0) as f32;
        let calm = crate::coast::distance_to(&dry, s.nx, s.nz).into_iter().map(|d| (d / whole * 255.0).min(255.0) as u8).collect();
        Some(Gullies { waves, strength, metres_per_block: (1.0 / blocks_per_metre) as f32, water, calm })
    }

    /// The height `m` metres of the data at `(bx, bz)` blocks from the
    /// area's corner, with the furrows there.
    pub fn cut(&self, s: &Samples, bx: f64, bz: f64, m: f32) -> f32 {
        let calm = bilinear(s, bx, bz, |k| self.calm[k] as f32) / 255.0;
        if calm <= 0.0 || m <= self.water {
            return m;
        }
        // The slope of the data over about its own samples, metres a metre.
        let r = (self.waves[0] / WIDEST).max(s.spacing);
        let at = |x: f64, z: f64| bilinear(s, x, z, |k| s.metres[k].max(self.water));
        let run = 2.0 * r as f32 * self.metres_per_block;
        let mut slope = [(at(bx + r, bz) - at(bx - r, bz)) / run, (at(bx, bz + r) - at(bx, bz - r)) / run];
        let mut total = 0.0;
        for (k, &wave) in self.waves.iter().enumerate() {
            let steep = slope[0].hypot(slope[1]);
            let t = ((steep - GENTLE.0) / (GENTLE.1 - GENTLE.0)).clamp(0.0, 1.0);
            // The first octave's slope is the data's: flat there, flat all
            // the way.
            if !(t > 0.0) {
                break;
            }
            let high = DEPTH * self.strength * calm * t * t * (3.0 - 2.0 * t) * steep.min(STEEPEST) * wave as f32 * self.metres_per_block * 0.5;
            let across = [-slope[1] / steep, slope[0] / steep];
            let (v, dv) = stripes(bx / wave, bz / wave, across, k as u64);
            total += high * v;
            let rise = high * dv / (wave as f32 * self.metres_per_block);
            slope = [slope[0] + rise * across[0], slope[1] + rise * across[1]];
        }
        (m + total).max(self.water + OVER_WATER)
    }
}

/// `value` read between the four samples around `(bx, bz)`.
fn bilinear(s: &Samples, bx: f64, bz: f64, value: impl Fn(usize) -> f32) -> f32 {
    let u = (bx / s.spacing - 0.5).clamp(0.0, (s.nx - 1) as f64);
    let v = (bz / s.spacing - 0.5).clamp(0.0, (s.nz - 1) as f64);
    let (i, j) = (u as usize, v as usize);
    let (i1, j1) = ((i + 1).min(s.nx - 1), (j + 1).min(s.nz - 1));
    let (fu, fv) = ((u - i as f64) as f32, (v - j as f64) as f32);
    let top = value(j * s.nx + i) * (1.0 - fu) + value(j * s.nx + i1) * fu;
    let bottom = value(j1 * s.nx + i) * (1.0 - fu) + value(j1 * s.nx + i1) * fu;
    top * (1.0 - fv) + bottom * fv
}

/// Stripes a unit wide, `-1..1`, changing along the unit vector `across`
/// and running the other way, and how fast they change along it: waves
/// around a point strewn in each cell of a unit grid, the near ones summed,
/// so that they shift, end and join as the ground goes.
fn stripes(x: f64, z: f64, across: [f32; 2], salt: u64) -> (f32, f32) {
    use std::f32::consts::TAU;
    let (cx, cz) = (x.floor(), z.floor());
    let (fx, fz) = ((x - cx) as f32, (z - cz) as f32);
    let (mut cos, mut sin, mut weight) = (0.0f32, 0.0f32, 0.0f32);
    for dz in -1..=1i32 {
        for dx in -1..=1i32 {
            let h = crate::noise::hash(cx as i64 + dx as i64, cz as i64 + dz as i64, 0x6a11_1e5 ^ salt);
            let part = |shift: u32| ((h >> shift) & 0xffff) as f32 / 65535.0;
            // The point, within a quarter of the middle of its cell.
            let (px, pz) = (fx - dx as f32 - 0.25 - 0.5 * part(0), fz - dz as f32 - 0.25 - 0.5 * part(16));
            let w = 1.0 - (px * px + pz * pz) / (1.25 * 1.25);
            if w <= 0.0 {
                continue;
            }
            let w = w * w;
            let (s, c) = ((px * across[0] + pz * across[1] + 0.35 * part(32)) * TAU).sin_cos();
            cos += w * c;
            sin += w * s;
            weight += w;
        }
    }
    // Waves that cancel out made up for, but where they do nearly whole.
    let size = cos.hypot(sin).max(0.35 * weight).max(1e-6);
    (cos / size, -TAU * sin / size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::real::{Area, Elevation};

    /// A mountainside down to the sea in the east, flat land in the west.
    struct Side;
    impl Elevation for Side {
        fn metres(&self, _: &Area, east: f64, _: f64) -> Option<f32> {
            Some((300.0 - (east + 200.0).max(0.0) * 0.6) as f32)
        }
    }

    #[test]
    fn furrows_run_down_the_slopes_and_keep_the_relief() {
        let area = Area { lat: 45.0, lon: 6.0, blocks_per_metre: 0.5, width: 1024, depth: 1024 };
        let mut s = Samples::read(&area, &Side, 4.0);
        let plain = |s: &Samples, x: i32, z: i32| s.plain(x as f64 + 0.5, z as f64 + 0.5).unwrap();
        s.erode(0.5, 30.0, 1.0, 0.0, NARROWEST);
        let at = |x: i32, z: i32| s.at(x as f64 + 0.5, z as f64 + 0.5).unwrap();
        // The slope lies from block 412 to the sea at 662.
        let (mut sum, mut deep, mut along, mut over) = (0.0, 0.0f32, 0.0f32, 0.0f32);
        let mut n = 0;
        for z in 100..900 {
            for x in 460..600 {
                let d = at(x, z) - plain(&s, x, z);
                sum += d;
                deep = deep.max(d.abs());
                n += 1;
                along += (at(x + 8, z) - plain(&s, x + 8, z) - d).abs();
                over += (at(x, z + 8) - plain(&s, x, z + 8) - d).abs();
            }
        }
        assert!((3.0..25.0).contains(&deep), "{deep} m deep");
        assert!((sum / n as f32).abs() < 0.5, "as much over as under: {}", sum / n as f32);
        assert!(over > 1.4 * along, "changing across the slope more than down it: {over} {along}");
        for z in (0..1024).step_by(7) {
            assert_eq!(at(150, z), plain(&s, 150, z), "flat land as it was");
            assert_eq!(at(800, z), plain(&s, 800, z), "the sea as it was");
            for x in 600..660 {
                assert!(at(x, z) > 0.0, "no furrow under the water");
            }
        }
        // Nothing to add where the data is as fine as the blocks, or at 0.
        s.erode(0.5, 2.0, 1.0, 0.0, NARROWEST);
        assert!(s.gullies.is_none());
        s.erode(0.5, 30.0, 0.0, 0.0, NARROWEST);
        assert!(s.gullies.is_none());
    }
}
