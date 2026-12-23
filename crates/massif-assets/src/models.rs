//! The shapes of the blocks that are no whole cubes (plants, vines, stairs,
//! fences…): the quads of the model the game draws a state with, read from
//! the jars a catalogue came from when a view asks for them. The catalogue
//! itself keeps a texture a side of every block: reading every model of
//! every mod would take minutes for a big one (Conquest Reforged has 94,000).

use crate::{Catalogue, Models, Texture, connected_frame, is_kubejs, key, kubejs, zip::Archive};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// One face of a model, in blocks from the block's north-west bottom corner.
#[derive(Debug, Clone, PartialEq)]
pub struct Quad {
    /// Its corners, counter-clockwise from its front.
    pub at: [[f32; 3]; 4],
    /// Where they are on the texture, `0..=1`.
    pub uv: [[f32; 2]; 4],
    pub normal: [f32; 3],
    /// The texture's key (`block/vine`).
    pub texture: String,
    /// Takes the block's tint.
    pub tinted: bool,
    /// Lit by the way it faces (not a plant's crossed planes).
    pub shade: bool,
}

/// The model of a block state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    pub quads: Vec<Quad>,
}

/// Where a catalogue's models are, and those read so far.
#[derive(Debug, Clone, Default)]
pub struct Source {
    /// The game's jar, then the mods' and packs', the last one winning.
    files: Vec<PathBuf>,
    read: Arc<Mutex<Read>>,
}

#[derive(Debug, Default)]
struct Read {
    /// By state; `None`: a whole cube, or a block without a model.
    models: HashMap<String, Option<Arc<Model>>>,
    textures: HashMap<String, Arc<Texture>>,
}

impl Source {
    pub(crate) fn of(files: Vec<PathBuf>) -> Self {
        Self { files, read: Default::default() }
    }
}

impl Catalogue {
    /// The models of `states`, `None` for whole cubes and for blocks the
    /// game draws without a model (chests, signs). Those not asked for
    /// before are read from the jars.
    pub fn models_of(&self, states: &[&str]) -> Vec<Option<Arc<Model>>> {
        let Ok(mut read) = self.models.read.lock() else { return vec![None; states.len()] };
        let mut new: Vec<&str> = states.iter().copied().filter(|s| !read.models.contains_key(*s)).collect();
        new.sort_unstable();
        new.dedup();
        let (shaped, cubes): (Vec<&str>, Vec<&str>) = new.into_iter().partition(|s| self.block(s).is_some_and(|b| !b.full_cube));
        read.models.extend(cubes.into_iter().map(|s| (s.to_owned(), None)));
        if !shaped.is_empty() {
            let jars = Jars::open(&self.models.files);
            let mut models = Models { raw: HashMap::new() };
            let mut files: HashMap<&str, Option<Value>> = HashMap::new();
            for s in shaped {
                let id = s.split('[').next().unwrap_or(s);
                let file = files.entry(id).or_insert_with(|| jars.json(id.strip_prefix("minecraft:").unwrap_or(id), "blockstates"));
                let model = file.as_ref().and_then(|f| bake(f, &self.state_of(s), &mut models, &jars));
                for q in model.iter().flat_map(|m| &m.quads) {
                    if !self.textures.contains_key(&q.texture)
                        && !read.textures.contains_key(&q.texture)
                        && let Some(t) = jars.texture(&q.texture)
                    {
                        read.textures.insert(q.texture.clone(), Arc::new(t));
                    }
                }
                read.models.insert(s.to_owned(), model.map(Arc::new));
            }
        }
        states.iter().map(|s| read.models.get(*s).cloned().flatten()).collect()
    }

    /// A texture of the catalogue, or of a model read by
    /// [`Self::models_of`].
    pub fn model_texture(&self, key: &str) -> Option<Arc<Texture>> {
        self.textures.get(key).cloned().or_else(|| self.models.read.lock().ok()?.textures.get(key).cloned())
    }

    /// The properties of a state, those it leaves out at the value the game
    /// most likely gives them.
    fn state_of(&self, state: &str) -> HashMap<String, String> {
        let mut out: HashMap<String, String> = HashMap::new();
        for p in self.block(state).map(|b| b.properties.as_slice()).unwrap_or_default() {
            let has = |v: &str| p.values.iter().any(|x| x == v);
            let v = if has("true") || has("false") { "false" } else if has("north") { "north" } else { p.values.first().map_or("", String::as_str) };
            out.insert(p.name.clone(), v.to_owned());
        }
        if let Some((_, props)) = state.split_once('[') {
            out.extend(props.trim_end_matches(']').split(',').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())));
        }
        out
    }
}

struct Jars(Vec<Archive>);

impl Jars {
    fn open(files: &[PathBuf]) -> Self {
        Jars(files.iter().filter_map(|p| if is_kubejs(p) { kubejs::archive(p) } else if p.is_dir() { Archive::folder(p, &["assets"]).ok() } else { Archive::open(p).ok() }).collect())
    }

    /// The file `kind/<key>` of the last jar that has it, and which.
    fn find(&self, key: &str, kind: &str, ext: &str) -> Option<(&Archive, String)> {
        let (ns, path) = key.split_once(':').unwrap_or(("minecraft", key));
        let name = format!("assets/{ns}/{kind}/{path}{ext}");
        self.0.iter().rev().find(|a| a.contains(&name)).map(|a| (a, name))
    }

    fn json(&self, key: &str, kind: &str) -> Option<Value> {
        let (a, name) = self.find(key, kind, ".json")?;
        serde_json::from_slice(&a.read(&name)?.ok()?).ok()
    }

    fn texture(&self, key: &str) -> Option<Texture> {
        let (a, name) = self.find(key, "textures", ".png")?;
        connected_frame(a, &name).map(|(t, _)| t)
    }
}

/// The parts of a block state file that draw `state`: what each applies.
fn parts<'a>(file: &'a Value, state: &HashMap<String, String>) -> Vec<&'a Value> {
    fn first(v: &Value) -> &Value {
        v.as_array().and_then(|a| a.first()).unwrap_or(v)
    }
    let is = |k: &str, want: &str| state.get(k).is_some_and(|v| want.split('|').any(|w| w == v));
    if let Some(variants) = file.get("variants").and_then(Value::as_object) {
        let fits = |key: &str| key.split(',').filter_map(|kv| kv.split_once('=')).all(|(k, v)| is(k.trim(), v.trim()));
        return variants.iter().find(|(k, _)| fits(k)).or_else(|| variants.iter().next()).map(|(_, v)| first(v)).into_iter().collect();
    }
    fn holds(when: &Value, is: &dyn Fn(&str, &str) -> bool) -> bool {
        when.as_object().is_none_or(|map| {
            map.iter().all(|(k, v)| match (k.as_str(), v) {
                ("OR", Value::Array(a)) => a.iter().any(|w| holds(w, is)),
                ("AND", Value::Array(a)) => a.iter().all(|w| holds(w, is)),
                (_, Value::String(s)) => is(k, s),
                (_, v) => is(k, &v.to_string()),
            })
        })
    }
    file.get("multipart").and_then(Value::as_array).into_iter().flatten().filter(|p| p.get("when").is_none_or(|w| holds(w, &is))).filter_map(|p| p.get("apply")).map(first).collect()
}

type V3 = [f32; 3];

/// `p` turned `degrees` around `axis` (0: x, 1: y, 2: z) through `o`.
fn turn(p: V3, o: V3, axis: usize, degrees: f32) -> V3 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
    let (u, v) = (p[a] - o[a], p[b] - o[b]);
    let mut out = p;
    out[a] = o[a] + u * cos - v * sin;
    out[b] = o[b] + u * sin + v * cos;
    out
}

fn numbers<const N: usize>(v: Option<&Value>) -> Option<[f32; N]> {
    let a = v?.as_array()?;
    (a.len() == N).then(|| std::array::from_fn(|i| a[i].as_f64().unwrap_or(0.0) as f32))
}

/// The corners of the face `dir` of the box from `a` to `b`, as the game
/// orders them, and the part of the texture it shows when its model does not
/// say.
fn face_of(dir: &str, a: V3, b: V3) -> Option<([V3; 4], [f32; 4])> {
    let ([x0, y0, z0], [x1, y1, z1]) = (a, b);
    Some(match dir {
        "down" => ([[x0, y0, z1], [x0, y0, z0], [x1, y0, z0], [x1, y0, z1]], [x0, 16.0 - z1, x1, 16.0 - z0]),
        "up" => ([[x0, y1, z0], [x0, y1, z1], [x1, y1, z1], [x1, y1, z0]], [x0, z0, x1, z1]),
        "north" => ([[x1, y1, z0], [x1, y0, z0], [x0, y0, z0], [x0, y1, z0]], [16.0 - x1, 16.0 - y1, 16.0 - x0, 16.0 - y0]),
        "south" => ([[x0, y1, z1], [x0, y0, z1], [x1, y0, z1], [x1, y1, z1]], [x0, 16.0 - y1, x1, 16.0 - y0]),
        "west" => ([[x0, y1, z0], [x0, y0, z0], [x0, y0, z1], [x0, y1, z1]], [z0, 16.0 - y1, z1, 16.0 - y0]),
        "east" => ([[x1, y1, z1], [x1, y0, z1], [x1, y0, z0], [x1, y1, z0]], [16.0 - z1, 16.0 - y1, 16.0 - z0, 16.0 - y0]),
        _ => return None,
    })
}

fn normal(at: &[V3; 4]) -> V3 {
    let d = |i: usize| -> V3 { std::array::from_fn(|k| at[i][k] - at[0][k]) };
    let (a, b) = (d(1), d(2));
    let n = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let len = n.iter().map(|v| v * v).sum::<f32>().sqrt();
    if len > 0.0 { n.map(|v| v / len) } else { [0.0, 1.0, 0.0] }
}

/// The quads of `state`, whose block state file is `file`; `None` when there
/// is none, or a whole cube among them.
fn bake(file: &Value, state: &HashMap<String, String>, models: &mut Models, jars: &Jars) -> Option<Model> {
    let mut out = Model::default();
    for part in parts(file, state) {
        let Some(name) = part.get("model").and_then(Value::as_str) else { continue };
        // The model and its parents, those not read yet.
        let mut next = Some(key(name));
        while let Some(k) = next.filter(|k| !models.raw.contains_key(k)) {
            let Some(v) = jars.json(&k, "models") else { break };
            next = v.get("parent").and_then(Value::as_str).map(key);
            models.raw.insert(k, v);
        }
        let resolved = models.resolve(name);
        let Some(elements) = resolved.chain.iter().find_map(|k| models.raw.get(k)?.get("elements")?.as_array()) else { continue };
        let angle = |k: &str| part.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let (rx, ry, rz) = (angle("x"), angle("y"), angle("z"));
        let locked = part.get("uvlock").and_then(Value::as_bool).unwrap_or(false);
        for el in elements {
            let (Some(a), Some(b)) = (numbers::<3>(el.get("from")), numbers::<3>(el.get("to"))) else { continue };
            if a == [0.0; 3] && b == [16.0; 3] {
                return None;
            }
            // Since 26.x, `shade_direction_override` in the place of `shade`.
            let shade = el.get("shade").and_then(Value::as_bool).unwrap_or(true) && el.get("shade_direction_override").and_then(Value::as_str) != Some("up");
            for (dir, face) in el.get("faces").and_then(Value::as_object).into_iter().flatten() {
                let Some((mut at, own)) = face_of(dir, a, b) else { continue };
                let Some(texture) = face.get("texture").and_then(Value::as_str).and_then(|t| resolved.texture(t)) else { continue };
                if let Some(r) = el.get("rotation") {
                    let o = numbers::<3>(r.get("origin")).unwrap_or([8.0; 3]);
                    let of = |k: &str| r.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32;
                    // One axis and its angle, or since 1.21.11 an angle each.
                    let angles = match r.get("axis").and_then(Value::as_str) {
                        Some(axis) => ["x", "y", "z"].map(|k| if k == axis { of("angle") } else { 0.0 }),
                        None => ["x", "y", "z"].map(of),
                    };
                    let rescale = r.get("rescale").and_then(Value::as_bool).unwrap_or(false);
                    for p in &mut at {
                        for (axis, &deg) in angles.iter().enumerate().filter(|(_, d)| **d != 0.0) {
                            *p = turn(*p, o, axis, deg);
                            if rescale {
                                let s = 1.0 / deg.to_radians().cos().abs().max(0.1);
                                for k in [(axis + 1) % 3, (axis + 2) % 3] {
                                    p[k] = o[k] + (p[k] - o[k]) * s;
                                }
                            }
                        }
                    }
                }
                for p in &mut at {
                    *p = turn(turn(turn(*p, [8.0; 3], 2, -rz), [8.0; 3], 0, -rx), [8.0; 3], 1, -ry);
                }
                let [u0, v0, u1, v1] = numbers::<4>(face.get("uv")).unwrap_or(own);
                let by = face.get("rotation").and_then(Value::as_i64).unwrap_or(0).rem_euclid(360) as usize / 90;
                let n = normal(&at);
                let uv = std::array::from_fn(|i| {
                    let [u, v] = if locked && (rx != 0.0 || ry != 0.0) {
                        // The texture stays put as the model turns: laid by
                        // where the corner came to.
                        let [x, y, z] = at[i];
                        match n.map(|c| c.round() as i32) {
                            [0, 1, 0] => [x, z],
                            [0, -1, 0] => [x, 16.0 - z],
                            [0, 0, -1] => [16.0 - x, 16.0 - y],
                            [0, 0, 1] => [x, 16.0 - y],
                            [-1, 0, 0] => [z, 16.0 - y],
                            _ => [16.0 - z, 16.0 - y],
                        }
                    } else {
                        [[u0, v0], [u0, v1], [u1, v1], [u1, v0]][(i + by) % 4]
                    };
                    [(u / 16.0).clamp(0.0, 1.0), (v / 16.0).clamp(0.0, 1.0)]
                });
                out.quads.push(Quad { at: at.map(|p| p.map(|c| c / 16.0)), uv, normal: n, texture, tinted: face.get("tintindex").is_some_and(|t| t.as_i64() != Some(-1)), shade });
            }
        }
    }
    (!out.quads.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalogue(files: &[(&str, &[u8], bool)]) -> (Catalogue, PathBuf) {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let jar = std::env::temp_dir().join(format!("massif-models-{}-{}.jar", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::write(&jar, crate::zip::tests_support::tiny_zip(files)).unwrap();
        (crate::load(&jar, "1.21").unwrap(), jar)
    }

    /// A vine is a plane against each side its state names, the one the
    /// model draws turned there; none, or all, as the state says.
    #[test]
    fn a_vine_hangs_on_the_sides_its_state_names() {
        let (cat, jar) = catalogue(&[
            ("assets/minecraft/blockstates/vine.json", br#"{"multipart":[{"apply":{"model":"minecraft:block/vine"},"when":{"north":"true"}},{"apply":{"model":"minecraft:block/vine","uvlock":true,"y":90},"when":{"east":"true"}}]}"#, true),
            ("assets/minecraft/models/block/vine.json", br##"{"textures":{"vine":"block/vine"},"elements":[{"from":[0,0,0.8],"to":[16,16,0.8],"shade":false,"faces":{"north":{"uv":[16,0,0,16],"texture":"#vine","tintindex":0},"south":{"uv":[0,0,16,16],"texture":"#vine","tintindex":0}}}]}"##, true),
        ]);
        let of = |s: &str| cat.models_of(&[s])[0].clone();
        let north = of("minecraft:vine[east=false,north=true]").expect("a model");
        assert_eq!(north.quads.len(), 2);
        assert!(north.quads.iter().all(|q| q.tinted && !q.shade && q.at.iter().all(|p| (p[2] - 0.05).abs() < 1e-5)));
        assert_eq!(north.quads.iter().map(|q| q.normal[2].round() as i32).collect::<Vec<_>>(), [-1, 1]);
        let east = of("minecraft:vine[east=true,north=false]").expect("a model");
        assert!(east.quads.iter().all(|q| q.at.iter().all(|p| (p[0] - 0.95).abs() < 1e-5)), "{:?}", east.quads);
        assert_eq!(of("minecraft:vine[east=true,north=true]").unwrap().quads.len(), 4);
        assert_eq!(of("minecraft:vine[east=false,north=false]"), None);
        std::fs::remove_file(jar).unwrap();
    }

    /// A state that fills its block is a cube, like any other; a corner of
    /// a turned plane is where the game puts it.
    #[test]
    fn whole_blocks_are_left_as_cubes_and_planes_turn() {
        let (cat, jar) = catalogue(&[
            ("assets/minecraft/blockstates/snow.json", br#"{"variants":{"layers=1":{"model":"block/snow1"},"layers=8":{"model":"block/snow8"}}}"#, true),
            ("assets/minecraft/models/block/snow1.json", br##"{"textures":{"t":"block/snow"},"elements":[{"from":[0,0,0],"to":[16,2,16],"faces":{"up":{"texture":"#t"},"north":{"texture":"#t"}}}]}"##, true),
            ("assets/minecraft/models/block/snow8.json", br##"{"textures":{"t":"block/snow"},"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"up":{"texture":"#t"}}}]}"##, true),
            ("assets/minecraft/blockstates/fern.json", br#"{"variants":{"":{"model":"block/fern"}}}"#, true),
            ("assets/minecraft/models/block/fern.json", br##"{"textures":{"t":"block/fern"},"elements":[{"from":[0.8,0,8],"to":[15.2,16,8],"rotation":{"origin":[8,8,8],"axis":"y","angle":45,"rescale":true},"faces":{"south":{"uv":[0,0,16,16],"texture":"#t"}}}]}"##, true),
        ]);
        let m = cat.models_of(&["minecraft:snow[layers=8]", "minecraft:snow[layers=1]", "minecraft:fern", "minecraft:nothing"]);
        assert!(m[0].is_none() && m[3].is_none());
        let snow = m[1].as_ref().unwrap();
        let side = snow.quads.iter().find(|q| q.normal[2] < -0.5).unwrap();
        assert_eq!(side.uv[0], [0.0, 14.0 / 16.0], "the side shows the texture's last two rows");
        let fern = m[2].as_ref().unwrap();
        // 7.2 / 16 either way of the middle, along the diagonal.
        assert!((fern.quads[0].at[0][0] - 0.05).abs() < 1e-4 && (fern.quads[0].at[0][2] - 0.95).abs() < 1e-4, "{:?}", fern.quads[0].at);
        std::fs::remove_file(jar).unwrap();
    }
}
