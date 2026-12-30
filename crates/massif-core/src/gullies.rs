//! Gullies and ribs on the slopes of a real place, below what its data
//! tells.
//!
//! The heights of most of the world come 30 m apart: read at a block every
//! metre or two, a mountainside is a smooth sheet between them, a dune
//! rather than a rock face. [`Gullies`] cuts into it what water would:
//! furrows that run down the slope the data gives, as deep as it is steep,
//! and finer ones down their sides, half as wide each time, to a few blocks.
//! What the data tells stays: the furrows are as much over it as under it,
//! none wider than where it goes smooth, measured place by place
//! ([`Told`]: a country's survey is often a patchwork), and none lies on
//! flat ground or by the water.
//!
//! No water is simulated: each octave is a field of stripes along the slope
//! (a sum of waves around points strewn on a grid, after the erosion noises
//! of Clay John and Rune Skovbo Johansen), the slope turned by the octaves
//! before it so that furrows branch. A column's height depends on the
//! samples around it alone, so it is the same whatever tile asks for it.

use crate::real::Samples;
use rayon::prelude::*;

/// Relief twice as large is some 2 to 2.6 times as rough on real mountains
/// at every scale (measured on surveys a metre apart in Switzerland and
/// Norway), and over 3 times where data is stretched over finer samples than
/// its own (Copernicus GLO-30 under 60 m in Nepal and the Andes): past this
/// many times, the data tells nothing at the finer scale.
const SMOOTH: f64 = 2.8;
/// The coarsest scale looked for, in metres: all of the world's data tells
/// what is larger.
const COARSEST: f64 = 75.0;
/// Slopes looked at to know, a rise over a run, and how many it takes about
/// a place.
const LOOKED: f32 = 0.35;
const ENOUGH: f64 = 300.0;
/// The side of the places looked at, in metres (with those around them).
const PLACE: f64 = 600.0;
/// The narrowest furrows a map of blocks shows, in blocks.
pub const NARROWEST: f64 = 5.0;
/// Octaves at most.
const OCTAVES: usize = 6;
/// How deep a furrow is either way at full strength, over its width and the
/// slope it runs down (a rise over a run).
const DEPTH: f32 = 0.16;
/// Slopes under the first have no furrow, over the second whole ones.
const GENTLE: (f32, f32) = (0.10, 0.45);
/// The steepest slope that makes furrows deeper, and how many times steeper
/// than the data's the sides of the wider ones count for the finer.
const STEEPEST: f32 = 1.5;
const SIDES: f32 = 1.15;
/// The least the land stands over the water after its furrows, in metres.
const OVER_WATER: f32 = 0.3;

/// The finest scale the heights tell the relief of steep slopes at, place by
/// place, whatever the samples are: each scale's roughness (how far a height
/// lies from the middle of those a distance either side) against the next
/// finer one's (see [`SMOOTH`]).
struct Told {
    /// Samples a side of a place, and places across and down.
    side: usize,
    nx: usize,
    nz: usize,
    /// The scale at the middle of each place, in blocks, as a power of two.
    scale: Vec<f32>,
}

impl Told {
    fn new(s: &Samples, blocks_per_metre: f64) -> Told {
        let metres = s.spacing / blocks_per_metre;
        let lags: Vec<usize> = (0..12).map(|k| 1usize << k).take_while(|&l| l == 1 || l as f64 * metres <= COARSEST).collect();
        let n = lags.len();
        let base = ((15.0 / metres).round() as usize).max(1);
        let edge = lags[n - 1].max(base);
        let side = ((PLACE / metres).round() as usize).max(8);
        let (nx, nz) = (s.nx.div_ceil(side), s.nz.div_ceil(side));
        // Some 50 samples across a place say as much as them all.
        let step = (side / 50).max(1);
        let run = 2.0 * (base as f64 * metres) as f32;
        let m = &s.metres;
        // Each place's roughness at each scale, summed, and the samples
        // looked at.
        let sums: Vec<Vec<f64>> = (0..nx * nz)
            .into_par_iter()
            .map(|p| {
                let mut sums = vec![0.0f64; n + 1];
                let (x0, z0) = (p % nx * side, p / nx * side);
                for j in (z0.max(edge)..(z0 + side).min(s.nz.saturating_sub(edge))).step_by(step) {
                    for i in (x0.max(edge)..(x0 + side).min(s.nx.saturating_sub(edge))).step_by(step) {
                        let k = j * s.nx + i;
                        if ((m[k + base] - m[k - base]) / run).hypot((m[k + base * s.nx] - m[k - base * s.nx]) / run) < LOOKED {
                            continue;
                        }
                        sums[n] += 1.0;
                        for (r, &l) in sums.iter_mut().zip(&lags) {
                            let off = |d: usize| (m[k] - 0.5 * (m[k - d] + m[k + d])).abs() as f64;
                            *r += off(l) + off(l * s.nx);
                        }
                    }
                }
                sums
            })
            .collect();
        let mut scale: Vec<f32> = (0..nx * nz)
            .map(|p| {
                let (i, j) = (p % nx, p / nx);
                let mut all = vec![0.0f64; n + 1];
                for z in j.saturating_sub(1)..(j + 2).min(nz) {
                    for x in i.saturating_sub(1)..(i + 2).min(nx) {
                        all.iter_mut().zip(&sums[z * nx + x]).for_each(|(a, b)| *a += b);
                    }
                }
                if all[n] < ENOUGH {
                    return f32::NAN;
                }
                // From the coarsest down, until it goes smooth.
                let last = (0..n - 1).rev().find(|&k| all[k + 1] > SMOOTH * all[k] || all[k + 1] <= 0.0).map_or(0, |k| k + 1);
                (lags[last] as f64 * s.spacing).log2() as f32
            })
            .collect();
        // Too gentle a place takes after those around it.
        if scale.iter().all(|v| v.is_nan()) {
            scale.fill((lags[n - 1] as f64 * s.spacing).log2() as f32);
        }
        crate::real::fill_grid(&mut scale, nx, nz);
        Told { side, nx, nz, scale }
    }

    /// The scale about `(bx, bz)` blocks from the area's corner.
    fn at(&self, spacing: f64, bx: f64, bz: f64) -> f32 {
        let place = self.side as f64 * spacing;
        between(self.nx, self.nz, bx / place - 0.5, bz / place - 0.5, |k| self.scale[k])
    }
}

pub struct Gullies {
    /// The width of each octave's furrows, in blocks, widest first.
    waves: Vec<f64>,
    strength: f32,
    metres_per_block: f32,
    /// The real height the water stands at.
    water: f32,
    /// How whole the furrows are at each sample: none (0) by the water.
    calm: Vec<u8>,
    told: Told,
}

impl Gullies {
    /// The gullies of `s`; `None` where there is nothing to add: no
    /// strength, or none of `narrowest` blocks and over the data does not
    /// tell already.
    pub fn new(s: &Samples, blocks_per_metre: f64, strength: f32, water: f32, narrowest: f64) -> Option<Gullies> {
        if strength <= 0.0 {
            return None;
        }
        // A furrow is as wide as from one rib to the next: two of the scale.
        let told = Told::new(s, blocks_per_metre);
        let widest = 2.0 * told.scale.iter().fold(f32::MIN, |a, &b| a.max(b)).exp2() as f64;
        let waves: Vec<f64> = (0..OCTAVES as i32).map(|k| widest / 2f64.powi(k)).take_while(|&w| w >= narrowest).collect();
        if waves.is_empty() {
            return None;
        }
        let dry: Vec<bool> = s.metres.iter().enumerate().map(|(k, &m)| m > water && s.lakes.level(k).is_none()).collect();
        let whole = (0.5 * widest / s.spacing).max(1.0) as f32;
        let calm = crate::coast::distance_to(&dry, s.nx, s.nz).into_iter().map(|d| (d / whole * 255.0).min(255.0) as u8).collect();
        Some(Gullies { waves, strength, metres_per_block: (1.0 / blocks_per_metre) as f32, water, calm, told })
    }

    /// The height `m` metres of the data at `(bx, bz)` blocks from the
    /// area's corner, with the furrows there.
    pub fn cut(&self, s: &Samples, bx: f64, bz: f64, m: f32) -> f32 {
        let calm = bilinear(s, bx, bz, |k| self.calm[k] as f32) / 255.0;
        if calm <= 0.0 || m <= self.water {
            return m;
        }
        // The slope of the data at the scale it tells, metres a metre.
        let r = (0.25 * self.waves[0]).max(s.spacing);
        let at = |x: f64, z: f64| bilinear(s, x, z, |k| s.metres[k].max(self.water));
        let run = 2.0 * r as f32 * self.metres_per_block;
        let mut slope = [(at(bx + r, bz) - at(bx - r, bz)) / run, (at(bx, bz + r) - at(bx, bz - r)) / run];
        let mut total = 0.0;
        let most = SIDES * slope[0].hypot(slope[1]);
        // The width of the furrows the data leaves out here.
        let left = self.told.at(s.spacing, bx, bz) + 1.0;
        for (k, &wave) in self.waves.iter().enumerate() {
            let here = (1.0 + left - (wave as f32).log2()).clamp(0.0, 1.0);
            let steep = slope[0].hypot(slope[1]);
            let t = ((steep - GENTLE.0) / (GENTLE.1 - GENTLE.0)).clamp(0.0, 1.0);
            // The first octave's slope is the data's: flat there, flat all
            // the way.
            if t <= 0.0 || t.is_nan() {
                break;
            }
            let high = DEPTH * self.strength * calm * here * t * t * (3.0 - 2.0 * t) * steep.min(most).min(STEEPEST) * wave as f32 * self.metres_per_block * 0.5;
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
    between(s.nx, s.nz, bx / s.spacing - 0.5, bz / s.spacing - 0.5, value)
}

/// `value` read at `(u, v)` between the cells of an `nx` × `nz` grid.
fn between(nx: usize, nz: usize, u: f64, v: f64, value: impl Fn(usize) -> f32) -> f32 {
    let (u, v) = (u.clamp(0.0, (nx - 1) as f64), v.clamp(0.0, (nz - 1) as f64));
    let (i, j) = (u as usize, v as usize);
    let (i1, j1) = ((i + 1).min(nx - 1), (j + 1).min(nz - 1));
    let (fu, fv) = ((u - i as f64) as f32, (v - j as f64) as f32);
    let top = value(j * nx + i) * (1.0 - fu) + value(j * nx + i1) * fu;
    let bottom = value(j1 * nx + i) * (1.0 - fu) + value(j1 * nx + i1) * fu;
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
            let h = crate::noise::hash(cx as i64 + dx as i64, cz as i64 + dz as i64, 0x06a1_11e5 ^ salt);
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
        s.erode(0.5, 1.0, 0.0, NARROWEST);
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
        // Nothing at 0.
        s.erode(0.5, 0.0, 0.0, NARROWEST);
        assert!(s.gullies.is_none());
    }

    /// A mountainside rough at every scale down to 1 m in the west, and to
    /// 40 m in the east.
    struct Patchwork(crate::noise::Noise);
    impl Elevation for Patchwork {
        fn metres(&self, _: &Area, east: f64, south: f64) -> Option<f32> {
            let mut wave = 512.0;
            let mut m = 4000.0 + 0.8 * east;
            while wave >= if east < 0.0 { 2.0 } else { 80.0 } {
                m += 0.12 * wave * self.0.simplex(east / wave, south / wave + wave);
                wave *= 0.5;
            }
            Some(m as f32)
        }
    }

    /// Gullies go where the data is stretched over finer samples than its
    /// own, and not where it tells the relief itself.
    #[test]
    fn data_says_place_by_place_how_fine_it_is() {
        let area = Area { lat: 45.0, lon: 6.0, blocks_per_metre: 0.5, width: 4096, depth: 1536 };
        let mut s = Samples::read(&area, &Patchwork(crate::noise::Noise::new(5)), 2.0);
        s.erode(0.5, 1.0, 0.0, NARROWEST);
        let told = &s.gullies.as_ref().unwrap().told;
        let (west, east) = (told.at(2.0, 500.0, 768.0).exp2() / 0.5, told.at(2.0, 3500.0, 768.0).exp2() / 0.5);
        assert!(west <= 8.0 && (30.0..=64.0).contains(&east), "told down to {west} m and {east} m");
        let added = |x0: i32| -> f32 { (0..200).map(|k| (x0 as f64 + k as f64 * 2.3, 300.0 + k as f64 * 4.1)).map(|(x, z)| (s.at(x, z).unwrap() - s.plain(x, z).unwrap()).abs()).sum::<f32>() / 200.0 };
        let (west, east) = (added(300), added(3200));
        assert!(west < 0.5 && east > 4.0 * west, "{west} m added in the west, {east} m in the east");
    }
}
