//! The players of the linked game, live: each frame it draws, the game sends
//! where its players stand and the faces of their model as it draws them,
//! posed (turned, crouching, swimming, lying), over a socket on this
//! computer whose port it writes in the link's folder (`players.port`, see
//! the mod's `Players`). Their skins are beside it, in `skins`. The 3D views
//! draw the players with their skin, the 2D maps their head where they
//! stand, both with their name. A host of a session (see `team`) passes the
//! frames and skins on to its guests, whose [`Players`] take them from it.
//! A server joined straight (see `server_link`) has no game to draw them: it
//! says where they stand and what they do, and they are posed here ([`posed`]).

use egui::epaint::Vertex;
use egui::{Color32, FontId, Mesh, Painter, Pos2, Rect, TextureHandle, TextureId, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A player as the game draws it this frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Player {
    pub name: String,
    /// Its skin's file in `skins`, without `.png`.
    pub skin: String,
    /// Where they stand, in blocks.
    pub at: [f64; 3],
    /// The faces of their model, 4 corners each of x, y, z (in blocks from
    /// `at`), u, v (0 to 1 across the skin).
    pub quads: Vec<f32>,
}

/// A frame of the game: the dimension it shows, and its players there.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Frame {
    dimension: String,
    pub players: Vec<Player>,
}

/// A player as a server knows them (the mod's `ServerPlayers`).
#[derive(Deserialize)]
struct Stance {
    name: String,
    /// Empty until the server has it.
    skin: String,
    /// The arms of the skin 3 pixels wide.
    slim: bool,
    /// The parts of the skin's second layer shown, the game's `PlayerModelPart` bits.
    parts: u8,
    at: [f64; 3],
    scale: f32,
    /// Where the body and the head are turned, and how far the head looks down, in degrees.
    turned: [f32; 3],
    /// How far the legs are in their swing, and how wide they swing.
    walk: [f32; 2],
    pose: String,
}

/// The players a server told of, posed.
pub fn posed(told: serde_json::Value) -> Option<Frame> {
    #[derive(Deserialize)]
    struct Told {
        dimension: String,
        players: Vec<Stance>,
    }
    let told: Told = serde_json::from_value(told).ok()?;
    Some(Frame { dimension: told.dimension, players: told.players.into_iter().map(|s| Player { quads: s.quads(), name: s.name, skin: s.skin, at: s.at }).collect() })
}

impl Stance {
    /// The faces of their model, as the game's own steps pose it
    /// (`HumanoidModel.setupAnim`, `AvatarRenderer.setupRotations`).
    // shortcut: arms at rest or swinging only, no blow, held item or swimming stroke; the server would have to tell them.
    fn quads(&self) -> Vec<f32> {
        use glam::{Mat3, Vec3, vec3};
        let pose = self.pose.as_str();
        let [body, head, pitch] = self.turned.map(f32::to_radians);
        let lying = matches!(pose, "swim" | "crawl" | "glide");
        let looks = if lying { vec3(-std::f32::consts::FRAC_PI_4, head - body, 0.0) } else { vec3(pitch, head - body, 0.0) };
        let swing = |half: f32, wide: f32| (self.walk[0] * 0.6662 + half * std::f32::consts::PI).cos() * wide * self.walk[1];
        let (mut arms, mut legs) = ([vec3(swing(1.0, 1.0), 0.0, 0.05), vec3(swing(0.0, 1.0), 0.0, -0.05)], [vec3(swing(0.0, 1.4), 0.005, 0.005), vec3(swing(1.0, 1.4), -0.005, -0.005)]);
        // How far down the head and the rest above the legs come, and the legs go back.
        let (mut low, mut back, mut bent) = ([0.0, 0.0], 0.0, 0.0);
        match pose {
            "sit" => {
                arms.iter_mut().for_each(|a| a.x -= std::f32::consts::PI / 5.0);
                legs = [vec3(-1.4137, 0.31416, 0.07854), vec3(-1.4137, -0.31416, -0.07854)];
            }
            "crouch" => {
                arms.iter_mut().for_each(|a| a.x += 0.4);
                (low, back, bent) = ([4.2, 3.2], 4.0, 0.5);
            }
            _ => {}
        }
        let (wide, out) = if self.slim { (3.0, -2.0) } else { (4.0, -3.0) };
        let (arm, leg) = (vec3(wide, 12.0, 4.0), vec3(4.0, 12.0, 4.0));
        // Each part: its joint, how it turns, its box (in pixels, down positive, the front negative), where it and
        // its second layer are on the skin, that layer's bit and how much larger it is.
        let parts = [
            (vec3(0.0, low[0], 0.0), looks, vec3(-4.0, -8.0, -4.0), vec3(8.0, 8.0, 8.0), (0.0, 0.0), (32.0, 0.0), 6, 0.5),
            (vec3(-5.0, 2.0 + low[1], 0.0), arms[0], vec3(out, -2.0, -2.0), arm, (40.0, 16.0), (40.0, 32.0), 3, 0.25),
            (vec3(1.9, 12.0, back), legs[1], vec3(-2.0, 0.0, -2.0), leg, (16.0, 48.0), (0.0, 48.0), 4, 0.25),
            (vec3(5.0, 2.0 + low[1], 0.0), arms[1], vec3(-1.0, -2.0, -2.0), arm, (32.0, 48.0), (48.0, 48.0), 2, 0.25),
            (vec3(-1.9, 12.0, back), legs[0], vec3(-2.0, 0.0, -2.0), leg, (0.0, 16.0), (0.0, 32.0), 5, 0.25),
            (vec3(0.0, low[1], 0.0), vec3(bent, 0.0, 0.0), vec3(-4.0, 0.0, -2.0), vec3(8.0, 12.0, 4.0), (16.0, 16.0), (16.0, 32.0), 1, 0.25),
        ];
        let down = match pose {
            "swim" => -std::f32::consts::FRAC_PI_2 - pitch,
            "glide" => -std::f32::consts::FRAC_PI_2 - pitch,
            _ => -std::f32::consts::FRAC_PI_2,
        };
        // A model's point in blocks from where they stand.
        let place = |p: Vec3| {
            // Pixels to blocks, up positive, the front at -z.
            let mut p = vec3(-p.x, 24.016 - p.y, p.z) * 0.9375 / 16.0;
            match pose {
                "crouch" => p.y -= 0.125,
                "lie" => p = vec3(-p.x, -p.z, 1.52 - p.y),
                _ => {}
            }
            if lying {
                if pose != "glide" {
                    p += vec3(0.0, -1.0, 0.3);
                }
                p = Mat3::from_rotation_x(down) * p;
            }
            Mat3::from_rotation_y(std::f32::consts::PI - body) * p * self.scale
        };
        let mut quads = Vec::with_capacity(72 * 20);
        for (joint, turn, from, size, skin, over, bit, larger) in parts {
            let turn = Mat3::from_rotation_z(turn.z) * Mat3::from_rotation_y(turn.y) * Mat3::from_rotation_x(turn.x);
            for ((u, v), larger) in std::iter::once((skin, 0.0)).chain((self.parts >> bit & 1 == 1).then_some((over, larger))) {
                let (a, b) = (from - larger, from + size + larger);
                let Vec3 { x: w, y: h, z: d } = size;
                let (l, r) = (u + d, u + d + w);
                let (t, m) = (v + d, v + d + h);
                // As the game's `ModelPart.Cube`: top, bottom, then round from the right side.
                let faces = [
                    [(b.x, a.y, b.z, r, v), (a.x, a.y, b.z, l, v), (a.x, a.y, a.z, l, t), (b.x, a.y, a.z, r, t)],
                    [(b.x, b.y, a.z, r + w, t), (a.x, b.y, a.z, r, t), (a.x, b.y, b.z, r, v), (b.x, b.y, b.z, r + w, v)],
                    [(a.x, a.y, a.z, l, t), (a.x, a.y, b.z, u, t), (a.x, b.y, b.z, u, m), (a.x, b.y, a.z, l, m)],
                    [(b.x, a.y, a.z, r, t), (a.x, a.y, a.z, l, t), (a.x, b.y, a.z, l, m), (b.x, b.y, a.z, r, m)],
                    [(b.x, a.y, b.z, r + d, t), (b.x, a.y, a.z, r, t), (b.x, b.y, a.z, r, m), (b.x, b.y, b.z, r + d, m)],
                    [(a.x, a.y, b.z, r + d + w, t), (b.x, a.y, b.z, r + d, t), (b.x, b.y, b.z, r + d, m), (a.x, b.y, b.z, r + d + w, m)],
                ];
                for (x, y, z, u, v) in faces.into_iter().flatten() {
                    let p = place(joint + turn * vec3(x, y, z));
                    quads.extend_from_slice(&[p.x, p.y, p.z, u / 64.0, v / 64.0]);
                }
            }
        }
        quads
    }
}

/// What the views draw this frame: the players, and their skins loaded.
pub struct Shown {
    frame: Arc<Frame>,
    skins: HashMap<String, TextureId>,
}

impl Shown {
    pub fn players(&self) -> &[Player] {
        &self.frame.players
    }

    #[cfg(test)]
    pub fn has_skin(&self, name: &str) -> bool {
        self.skins.contains_key(name)
    }
}

/// The connection's socket, to shut down with the [`Players`]; `closed` once
/// they are gone, for a connection still being made to be let go.
#[derive(Default)]
struct Socket {
    stream: Option<TcpStream>,
    closed: bool,
}

/// The socket to the game, connected while the game listens.
pub struct Players {
    dir: PathBuf,
    /// The last frame read, `None` while not connected.
    frame: Arc<Mutex<Option<Arc<Frame>>>>,
    socket: Arc<Mutex<Socket>>,
    /// Connects, then reads the frames, off the interface's thread: a closed
    /// port takes seconds to refuse on Windows.
    thread: Option<std::thread::JoinHandle<()>>,
    tried: Option<Instant>,
    /// Since when no connection could be made.
    lost: Option<Instant>,
    /// When the game wrote its port: written again, it is tried anew.
    written: Option<std::time::SystemTime>,
    skins: HashMap<String, Option<TextureHandle>>,
    /// The pictures of skins a session's host sent, for want of the game's
    /// folder.
    sent: HashMap<String, Vec<u8>>,
}

impl Players {
    pub fn new(dir: PathBuf) -> Players {
        Players { dir, frame: Arc::default(), socket: Arc::default(), thread: None, tried: None, lost: None, written: None, skins: HashMap::new(), sent: HashMap::new() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Connects to the game, once a second while not connected, and gives up
    /// after `give_up` without a connection, until the game writes its port
    /// again (started again).
    pub fn poll(&mut self, ctx: &egui::Context, give_up: Duration) {
        if self.frame.lock().is_ok_and(|f| f.is_some()) {
            self.lost = None;
            return;
        }
        if self.thread.as_ref().is_some_and(|t| !t.is_finished()) || self.tried.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.tried = Some(Instant::now());
        let file = self.dir.join("players.port");
        let written = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        if written != self.written {
            (self.written, self.lost) = (written, None);
        }
        if self.lost.get_or_insert_with(Instant::now).elapsed() >= give_up {
            return;
        }
        // The port, and on a second line the token the mod of the creator's Massif waits for before it answers.
        let Some(told) = std::fs::read_to_string(file).ok() else { return };
        let (port, token) = told.split_once('\n').unwrap_or((&told, ""));
        let Ok(port) = port.trim().parse::<u16>() else { return };
        let token = token.trim().to_owned();
        let (frame, socket, ctx) = (self.frame.clone(), self.socket.clone(), ctx.clone());
        // shortcut: a thread per attempt and connection, ended by the game closing the socket or `Drop`; fine for one game at a time.
        self.thread = std::thread::Builder::new()
            .name("game players".into())
            .spawn(move || {
                let Ok(mut stream) = TcpStream::connect_timeout(&(std::net::Ipv4Addr::LOCALHOST, port).into(), Duration::from_millis(200)) else { return };
                let Ok(read) = stream.try_clone() else { return };
                let _ = stream.set_nodelay(true);
                if !token.is_empty() && std::io::Write::write_all(&mut stream, format!("{token}\n").as_bytes()).is_err() {
                    return;
                }
                {
                    let Ok(mut socket) = socket.lock() else { return };
                    if socket.closed {
                        return;
                    }
                    socket.stream = Some(stream);
                }
                *frame.lock().unwrap() = Some(Arc::new(Frame { dimension: String::new(), players: Vec::new() }));
                for line in BufReader::new(read).lines() {
                    let Ok(line) = line else { break };
                    if let Ok(f) = serde_json::from_str::<Frame>(&line) {
                        *frame.lock().unwrap() = Some(Arc::new(f));
                        ctx.request_repaint();
                    }
                }
                *frame.lock().unwrap() = None;
                ctx.request_repaint();
            })
            .ok();
    }

    /// A frame from the session's host, or from the server joined.
    pub fn take_frame(&mut self, frame: Frame) {
        *self.frame.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(frame));
    }

    /// A skin from the session's host, before the frames that name it.
    pub fn take_skin(&mut self, name: String, png: Vec<u8>) {
        self.sent.insert(name, png);
    }

    /// The players in `dimension` (the game's name of it, `overworld`, …;
    /// none: whichever, as the session's host sends only the map's); `None`
    /// when there are none.
    pub fn frame(&self, dimension: Option<&str>) -> Option<Arc<Frame>> {
        let frame = self.frame.lock().ok()?.clone()?;
        (dimension.is_none_or(|d| d == frame.dimension) && !frame.players.is_empty()).then_some(frame)
    }

    /// The same, their skins loaded as they come.
    pub fn shown(&mut self, ctx: &egui::Context, dimension: Option<&str>) -> Option<Arc<Shown>> {
        let frame = self.frame(dimension)?;
        for p in &frame.players {
            if !self.skins.contains_key(&p.skin) {
                // shortcut: a skin that does not read is not tried again; the game writes it before the frame naming it.
                let texture = self.sent.get(&p.skin).cloned().or_else(|| skin_file(&self.dir, &p.skin)).and_then(|png| read_skin(&png)).map(|image| ctx.load_texture(format!("skin {}", p.skin), image, egui::TextureOptions::NEAREST));
                self.skins.insert(p.skin.clone(), texture);
            }
        }
        let skins = self.skins.iter().filter_map(|(k, t)| Some((k.clone(), t.as_ref()?.id()))).collect();
        Some(Arc::new(Shown { frame, skins }))
    }
}

impl Drop for Players {
    fn drop(&mut self) {
        if let Ok(mut socket) = self.socket.lock() {
            socket.closed = true;
            if let Some(s) = &socket.stream {
                let _ = s.shutdown(Shutdown::Both);
            }
        }
    }
}

/// `skins/<name>.png`, the name as the game makes it (letters, digits, `._-`).
pub fn skin_file(dir: &Path, name: &str) -> Option<Vec<u8>> {
    let named = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    named.then(|| std::fs::read(dir.join("skins").join(format!("{name}.png"))).ok())?
}

fn read_skin(png: &[u8]) -> Option<egui::ColorImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(png)).with_guessed_format().ok()?;
    // Maybe another computer's: no picture larger than any skin.
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(2048), Some(2048));
    reader.limits(limits);
    let mut image = reader.decode().ok()?.to_rgba8();
    if image.width() == 64 && image.height() == 32 {
        // A skin from before 1.8, as Mojang still keeps it: one arm and one leg, for both sides.
        // shortcut: not mirrored, as the game does; it shows on few skins.
        let old = std::mem::replace(&mut image, image::RgbaImage::new(64, 64));
        image::imageops::replace(&mut image, &old, 0, 0);
        for (from, to) in [((0, 16), (16, 48)), ((40, 16), (32, 48))] {
            image::imageops::replace(&mut image, &*image::imageops::crop_imm(&old, from.0, from.1, 16, 16), to.0, to.1);
        }
    }
    Some(egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw()))
}

type V3 = [f64; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The faces of a player's model turned to `eye`, farthest first: their
/// corners on the screen, their skin's, and their light (the game's: tops
/// lit, sides less, bottoms least). Faces with a corner behind the eyes are
/// left out.
fn faces(p: &Player, eye: V3, to_screen: &impl Fn(V3) -> Option<Pos2>) -> Vec<([Pos2; 4], [Pos2; 4], u8)> {
    let mut faces: Vec<(f64, [Pos2; 4], [Pos2; 4], u8)> = Vec::new();
    for q in p.quads.as_chunks::<20>().0 {
        let corner = |i: usize| [p.at[0] + q[i * 5] as f64, p.at[1] + q[i * 5 + 1] as f64, p.at[2] + q[i * 5 + 2] as f64];
        let w = [corner(0), corner(1), corner(2), corner(3)];
        // The game's corners go round counterclockwise seen from outside.
        let n = cross(sub(w[1], w[0]), sub(w[2], w[0]));
        let len = dot(n, n).sqrt();
        if len < 1e-12 || dot(n, sub(eye, w[0])) <= 0.0 {
            continue;
        }
        let uv = [0, 1, 2, 3].map(|i| pos2(q[i * 5 + 3], q[i * 5 + 4]));
        let (ny, nx) = (n[1] / len, n[0] / len);
        let light = ((0.8 + 0.2 * ny - 0.1 * nx.abs()) * 255.0).round() as u8;
        // The screen's triangles stretch a skin without perspective, and are
        // ordered whole: near the eyes, a face is drawn in small pieces.
        let side = dot(sub(w[1], w[0]), sub(w[1], w[0])).max(dot(sub(w[3], w[0]), sub(w[3], w[0]))).sqrt();
        let near = w.iter().map(|&c| dot(sub(c, eye), sub(c, eye))).fold(f64::MAX, f64::min).sqrt();
        let cuts = (side / near.max(0.1) * 8.0).ceil().clamp(1.0, 12.0) as usize;
        // The point, on the face and on the skin, `s` along its first side and `t` along its last.
        let at = |s: f64, t: f64| {
            let p: V3 = std::array::from_fn(|k| (w[0][k] * (1.0 - s) + w[1][k] * s) * (1.0 - t) + (w[3][k] * (1.0 - s) + w[2][k] * s) * t);
            let skin = uv[0].lerp(uv[1], s as f32).lerp(uv[3].lerp(uv[2], s as f32), t as f32);
            (p, skin)
        };
        for i in 0..cuts * cuts {
            let (x, y) = ((i % cuts) as f64, (i / cuts) as f64);
            let n = cuts as f64;
            let piece = [at(x / n, y / n), at((x + 1.0) / n, y / n), at((x + 1.0) / n, (y + 1.0) / n), at(x / n, (y + 1.0) / n)];
            let [Some(a), Some(b), Some(c), Some(d)] = piece.map(|(p, _)| to_screen(p)) else { continue };
            let middle: V3 = std::array::from_fn(|k| (piece[0].0[k] + piece[2].0[k]) / 2.0);
            let d2 = dot(sub(middle, eye), sub(middle, eye));
            faces.push((d2, [a, b, c, d], piece.map(|(_, skin)| skin), light));
        }
    }
    faces.sort_by(|a, b| b.0.total_cmp(&a.0));
    faces.into_iter().map(|(_, s, uv, light)| (s, uv, light)).collect()
}

/// Beyond this many blocks from the eyes, a player's name gives way to a
/// half-seen head; near the pointer, the head comes back whole and the name
/// with it.
const FAR_NAME: f64 = 32.0;
const HEAD_SIDE: f32 = 16.0;

/// Draws the players over a 3D view whose eyes are at `eye`, `to_screen`
/// placing a point in blocks on the screen (`None` behind the eyes): their
/// model with its skin, farthest player first, and over them, near, their
/// name; far, a dim head that `pointer` (in screen space) brings back
/// whole, name included.
// shortcut: drawn over the land, seen through hills too; a depth test against the 3D view if that misleads.
pub fn draw_3d(painter: &Painter, shown: &Shown, eye: V3, pointer: Option<Pos2>, to_screen: impl Fn(V3) -> Option<Pos2>) {
    let mut players: Vec<&Player> = shown.players().iter().collect();
    players.sort_by(|a, b| dot(sub(b.at, eye), sub(b.at, eye)).total_cmp(&dot(sub(a.at, eye), sub(a.at, eye))));
    for p in players {
        let skin = shown.skins.get(&p.skin).copied();
        let mut mesh = Mesh::with_texture(skin.unwrap_or_default());
        for (s, uv, light) in faces(p, eye, &to_screen) {
            let i = mesh.vertices.len() as u32;
            for k in 0..4 {
                // Without its skin yet, the model in grey.
                let uv = if skin.is_some() { uv[k] } else { egui::epaint::WHITE_UV };
                mesh.vertices.push(Vertex { pos: s[k], uv, color: Color32::from_gray(if skin.is_some() { light } else { light / 2 }) });
            }
            mesh.indices.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
        }
        painter.add(mesh);
        let Some(at) = to_screen([p.at[0], p.at[1] + 2.2, p.at[2]]) else { continue };
        let name = short_name(&p.name);
        if dot(sub(p.at, eye), sub(p.at, eye)) <= FAR_NAME * FAR_NAME {
            name_tag(painter, &name, at);
            continue;
        }
        let badge = Rect::from_center_size(at, vec2(HEAD_SIDE, HEAD_SIDE));
        let hovered = pointer.is_some_and(|p| badge.contains(p));
        head(painter, skin, badge, if hovered { 255 } else { 120 });
        if hovered {
            name_tag(painter, &name, at + vec2(0.0, HEAD_SIDE));
        }
    }
}

/// Draws the players over a 2D map, `to_screen` placing block coordinates
/// `(x, z)` on it: their face where they stand, their name and height under it.
pub fn draw_heads(painter: &Painter, shown: &Shown, to_screen: impl Fn(f64, f64) -> Pos2) {
    const SIDE: f32 = 18.0;
    for p in shown.players() {
        let at = to_screen(p.at[0], p.at[2]);
        let face = Rect::from_center_size(at, vec2(SIDE, SIDE));
        painter.rect_filled(face.expand(1.5), crate::theme::MIN_RADIUS / 2, Color32::from_black_alpha(160));
        head(painter, shown.skins.get(&p.skin).copied(), face, 255);
        name_tag(painter, &format!("{} · y {:.0}", short_name(&p.name), p.at[1].floor()), at + vec2(0.0, SIDE / 2.0 + 10.0));
    }
}

/// A player's face, then its hat over it, tinted by `alpha` (255 whole, less
/// half-seen); grey, at `alpha`, without a skin yet.
fn head(painter: &Painter, skin: Option<TextureId>, rect: Rect, alpha: u8) {
    match skin {
        Some(id) => {
            let px = |x: f32, y: f32| Rect::from_min_size(pos2(x / 64.0, y / 64.0), vec2(8.0 / 64.0, 8.0 / 64.0));
            let tint = Color32::from_white_alpha(alpha);
            painter.image(id, rect, px(8.0, 8.0), tint);
            painter.image(id, rect, px(40.0, 8.0), tint);
        }
        None => {
            painter.rect_filled(rect, 0, Color32::from_gray(128).gamma_multiply(alpha as f32 / 255.0));
        }
    }
}

/// `name`, up to 14 letters, then `…`: short enough not to crowd the screen,
/// long enough to still tell players apart.
fn short_name(name: &str) -> Cow<'_, str> {
    if name.chars().count() <= 14 { Cow::Borrowed(name) } else { Cow::Owned(format!("{}…", name.chars().take(13).collect::<String>())) }
}

/// A name on a dark tag, centred on `at`, as the game shows it.
fn name_tag(painter: &Painter, name: &str, at: Pos2) {
    let galley = painter.layout_no_wrap(name.to_owned(), FontId::proportional(12.0), Color32::WHITE);
    let tag = Rect::from_center_size(at, galley.size() + vec2(8.0, 2.0));
    painter.rect_filled(tag, crate::theme::MIN_RADIUS / 2, Color32::from_black_alpha(140));
    painter.galley(tag.min + vec2(4.0, 1.0), galley, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_short_enough_for_the_screen() {
        assert_eq!(short_name("Steve"), "Steve");
        let long = short_name("AVeryLongPlayerNameIndeed");
        assert_eq!(long.chars().count(), 14, "13 letters and the ellipsis: {long}");
        assert!(long.ends_with('…'));
    }

    #[test]
    fn frames_come_live_and_faces_turned_away_are_left_out() {
        let dir = std::env::temp_dir().join(format!("massif-players-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("skins")).unwrap();
        image::RgbaImage::from_pixel(64, 64, image::Rgba([200, 100, 50, 255])).save(dir.join("skins").join("steve.png")).unwrap();
        let game = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        std::fs::write(dir.join("players.port"), game.local_addr().unwrap().port().to_string()).unwrap();
        let ctx = egui::Context::default();
        let mut players = Players::new(dir.clone());
        // Given up: no connection is tried.
        game.set_nonblocking(true).unwrap();
        players.poll(&ctx, Duration::ZERO);
        assert!(players.thread.is_none() && game.accept().is_err());
        game.set_nonblocking(false).unwrap();
        players.tried = None;
        players.poll(&ctx, Duration::from_secs(60));
        let (mut socket, _) = game.accept().unwrap();
        // A face of a block at the player's feet, its corners counterclockwise seen from above.
        let up = "0,1,0,0,0, 0,1,1,0,1, 1,1,1,1,1, 1,1,0,1,0";
        use std::io::Write;
        writeln!(socket, r#"{{"dimension":"overworld","players":[{{"id":"x","name":"Steve","skin":"steve","at":[10,64,20],"quads":[{up}]}}]}}"#).unwrap();
        let start = Instant::now();
        let shown = loop {
            if let Some(shown) = players.shown(&ctx, Some("overworld")) {
                break shown;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "no frame came");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(players.shown(&ctx, Some("the_nether")).is_none());
        let p = &shown.players()[0];
        assert_eq!((p.name.as_str(), p.at), ("Steve", [10.0, 64.0, 20.0]));
        assert!(shown.skins.contains_key("steve"));
        let flat = |v: V3| Some(pos2(v[0] as f32, v[2] as f32));
        // Seen from above it shows, lit full; from below it does not.
        let above = faces(p, [10.5, 100.0, 20.5], &flat);
        assert_eq!((above.len(), above[0].2), (1, 255));
        assert!(faces(p, [10.5, 0.0, 20.5], &flat).is_empty());
        assert_eq!(faces(p, [10.5, 65.5, 20.5], &flat).len(), 100, "near, a face is cut into pieces");
        // The game gone: no players.
        drop(socket);
        drop(game);
        let start = Instant::now();
        while players.shown(&ctx, Some("overworld")).is_some() {
            assert!(start.elapsed() < Duration::from_secs(5), "the players stayed after the game left");
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A player posed here stands as the game's own frame has them, face by
    /// face; what they do moves the faces as it should, none turned inside out.
    #[test]
    fn a_player_a_server_tells_of_is_posed_as_the_game_does() {
        let game: Frame = serde_json::from_str(include_str!("testdata/player-frame.json")).unwrap();
        let told = |pose: &str, turned: [f32; 3]| {
            let v = serde_json::json!({"t": "players", "dimension": "overworld", "players": [{"name": "Player0", "skin": "", "slim": true, "parts": 127, "at": [0.5, -60.0, 0.5], "scale": 1.0, "turned": turned, "walk": [0.0, 0.0], "pose": pose}]});
            posed(v).unwrap().players.remove(0)
        };
        let ours = told("stand", [0.0; 3]);
        assert_eq!((ours.at, ours.quads.len()), (game.players[0].at, game.players[0].quads.len()));
        for (i, (a, b)) in ours.quads.iter().zip(&game.players[0].quads).enumerate() {
            // The arms sway a little in the game.
            let near = if i % 5 < 3 { 0.05 } else { 0.001 };
            assert!((a - b).abs() < near, "face {}, number {}: {a}, the game's {b}", i / 20, i % 20);
        }
        // The middle of the face, of the top of the head, and of the feet.
        let points = |p: &Player| {
            let middle = |face: usize| -> [f32; 3] { std::array::from_fn(|k| (0..4).map(|c| p.quads[face * 20 + c * 5 + k]).sum::<f32>() / 4.0) };
            (middle(3), middle(0), middle(25))
        };
        let (face, top, _) = points(&told("stand", [90.0, 90.0, 0.0]));
        assert!(face[0] < -0.2 && face[2].abs() < 0.01 && top[1] > 1.8, "yaw 90 looks west: {face:?}");
        let (_, top, _) = points(&told("crouch", [0.0; 3]));
        assert!((1.4..1.6).contains(&top[1]), "{top:?}");
        for pose in ["swim", "crawl", "glide"] {
            let (_, top, feet) = points(&told(pose, [0.0; 3]));
            assert!(top[2] > feet[2] + 1.0 && top[1] < 0.9, "{pose}: head first along the ground, {top:?} {feet:?}");
        }
        // In a bed whose head is south: the head south, the face up, the feet north.
        let (face, top, feet) = points(&told("lie", [0.0; 3]));
        assert!(top[2] > 0.2 && feet[2] < -1.3 && face[1] > 0.2, "{face:?} {top:?} {feet:?}");
        // Seen from well above, each pose shows as many faces as a box each turned right side out can.
        for pose in ["stand", "crouch", "sit", "swim", "crawl", "glide", "lie"] {
            let p = told(pose, [30.0, 40.0, 10.0]);
            for part in p.quads.chunks(120) {
                let corner = |i: usize| std::array::from_fn::<f64, 3, _>(|k| part[i * 5 + k] as f64);
                let middle: V3 = std::array::from_fn(|k| (0..24).map(|i| corner(i)[k]).sum::<f64>() / 24.0);
                for f in 0..6 {
                    let n = cross(sub(corner(f * 4 + 1), corner(f * 4)), sub(corner(f * 4 + 2), corner(f * 4)));
                    assert!(dot(n, sub(corner(f * 4), middle)) > 0.0, "{pose}: a face turned inside");
                }
            }
        }
    }

    /// A player as the game sent them (a frame of the mod's client test,
    /// standing), drawn as a 3D view would from the front, the side, the
    /// back and above, and their head as on a map, for the eye
    /// (MASSIF_SNAPSHOT_DIR); under it, a row for each pose made here. The skin is a pattern: the face pale with dark
    /// eyes, the rest of the head brown, the body green, the arms yellow,
    /// the legs blue, a red band round the hat.
    #[test]
    fn a_player_drawn() {
        let Some(out) = std::env::var_os("MASSIF_SNAPSHOT_DIR").map(PathBuf::from) else { return };
        let mut frame: Frame = serde_json::from_str(include_str!("testdata/player-frame.json")).unwrap();
        for (pose, pitch, walk) in [("stand", 0.0, [0.0, 0.0]), ("stand", 20.0, [0.5, 1.0]), ("crouch", 0.0, [0.0, 0.0]), ("sit", 0.0, [0.0, 0.0]), ("swim", 0.0, [0.0, 0.0]), ("glide", 10.0, [0.0, 0.0]), ("lie", 0.0, [0.0, 0.0])] {
            let told = serde_json::json!({"dimension": "overworld", "players": [{"name": pose, "skin": "", "slim": true, "parts": 127, "at": [0.5, -60.0, 0.5], "scale": 1.0, "turned": [0.0, 0.0, pitch], "walk": walk, "pose": pose}]});
            frame.players.append(&mut posed(told).unwrap().players);
        }
        let mut skin = image::RgbaImage::new(64, 64);
        let mut fill = |x0: u32, y0: u32, x1: u32, y1: u32, c: [u8; 4]| (x0..x1).for_each(|x| (y0..y1).for_each(|y| skin.put_pixel(x, y, image::Rgba(c))));
        fill(0, 0, 32, 16, [110, 70, 40, 255]);
        fill(8, 8, 16, 16, [230, 190, 150, 255]);
        fill(9, 12, 11, 13, [30, 30, 80, 255]);
        fill(13, 12, 15, 13, [30, 30, 80, 255]);
        fill(32, 9, 64, 10, [200, 30, 30, 255]);
        fill(16, 16, 40, 32, [60, 150, 60, 255]);
        fill(40, 16, 56, 32, [220, 200, 60, 255]);
        fill(32, 48, 48, 64, [220, 200, 60, 255]);
        fill(0, 16, 16, 32, [50, 70, 170, 255]);
        fill(16, 48, 32, 64, [50, 70, 170, 255]);
        let skin = egui::ColorImage::from_rgba_unmultiplied([64, 64], skin.as_raw());
        let frame = Arc::new(frame);
        let mut texture: Option<TextureHandle> = None;
        let mut h = egui_kittest::Harness::builder().with_size(vec2(1000.0, 300.0 * frame.players.len() as f32)).renderer(crate::test_gpu()).build_ui(move |ui| {
            let id = texture.get_or_insert_with(|| ui.ctx().load_texture("skin", skin.clone(), egui::TextureOptions::NEAREST)).id();
            let painter = ui.painter();
            painter.rect_filled(ui.max_rect(), 0, Color32::from_rgb(120, 160, 220));
            for (row, p) in frame.players.iter().enumerate() {
                let top = row as f32 * 300.0;
                let shown = Shown { frame: Arc::new(Frame { dimension: String::new(), players: vec![p.clone()] }), skins: HashMap::from([(p.skin.clone(), id)]) };
                for (k, yaw) in [0.0, std::f32::consts::FRAC_PI_2, std::f32::consts::PI, -0.8].into_iter().enumerate() {
                    let rect = Rect::from_min_size(pos2(k as f32 * 200.0, top), vec2(200.0, 300.0));
                    let pitch = if k == 3 { 0.9 } else { 0.1 };
                    let camera = crate::view3d::Camera { target: [p.at[0], p.at[1] + 0.9, p.at[2]], yaw, pitch, distance: 3.5 };
                    let origin = (camera.target[0].floor() as i32, camera.target[2].floor() as i32);
                    let g = camera.globals(origin, rect.width() / rect.height(), 512.0, crate::view3d::Sky::flat([0; 3]), 300);
                    let m = glam::Mat4::from_cols_array_2d(&g.view_proj);
                    draw_3d(&ui.painter_at(rect), &shown, camera.eye(), None, |q| {
                        let v = m * glam::Vec4::new((q[0] - origin.0 as f64) as f32, q[1] as f32, (q[2] - origin.1 as f64) as f32, 1.0);
                        (v.w > 0.1).then(|| pos2(rect.center().x + v.x / v.w * rect.width() * 0.5, rect.center().y - v.y / v.w * rect.height() * 0.5))
                    });
                }
                draw_heads(&ui.painter_at(Rect::from_min_size(pos2(800.0, top), vec2(200.0, 300.0))), &shown, |x, z| pos2(900.0 + (x - p.at[0]) as f32, top + 150.0 + (z - p.at[2]) as f32));
            }
        });
        h.run_steps(2);
        h.render().unwrap().save(out.join("game-player.png")).unwrap();
    }
}
