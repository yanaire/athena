//! Local, orthographic mesh inspection. Picking uses barycentric coordinates
//! on the displayed triangle. These are mesh measurements, never B-rep proofs.
use anyhow::{Context, Result, bail, ensure};
use egui::{Color32, Pos2, Sense, Stroke, Ui, Vec2, vec2};
type Point = [f64; 3];
type Face = [Point; 3];
const MAX_FACES: usize = 60_000;

fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}
fn magnitude(a: Point) -> f64 {
    a.iter().map(|x| x * x).sum::<f64>().sqrt()
}
fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn turn([x, y, z]: Point, yaw: f64, tilt: f64) -> Point {
    let (s, c) = yaw.sin_cos();
    let (x, y) = (c * x - s * y, s * x + c * y);
    let (s, c) = tilt.sin_cos();
    [x, c * y - s * z, s * y + c * z]
}

fn stl(data: &[u8]) -> Result<Vec<Face>> {
    let count = data
        .get(80..84)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    if let Some(n) = count.filter(|&n| n <= MAX_FACES && data.len() == 84 + 50 * n) {
        let mut triangles = Vec::with_capacity(n);
        for chunk in data[84..].as_chunks::<50>().0 {
            let mut vertices = [[0.; 3]; 3];
            for (v, b) in vertices
                .iter_mut()
                .flatten()
                .zip(chunk[12..48].as_chunks::<4>().0)
            {
                *v = f32::from_le_bytes(*b) as f64;
            }
            triangles.push(vertices);
        }
        return Ok(triangles);
    }
    let text = std::str::from_utf8(data)?;
    ensure!(text.trim_start().starts_with("solid"), "지원하지 않는 STL");
    let mut vertices = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() != Some("vertex") {
            continue;
        }
        ensure!(vertices.len() < MAX_FACES * 3, "메시가 너무 큽니다.");
        let mut vertex = [0.; 3];
        for coord in &mut vertex {
            *coord = parts.next().context("Invalid STL")?.parse()?;
        }
        vertices.push(vertex);
    }
    ensure!(vertices.len().is_multiple_of(3), "STL 좌표가 누락됐습니다.");
    Ok(vertices.as_chunks::<3>().0.to_vec())
}

pub struct Model {
    faces: Vec<Face>,
    middle: Point,
    size: Point,
    units: &'static str,
    yaw: f64,
    tilt: f64,
    zoom: f32,
    wire: bool,
    measure: bool,
    points: Vec<Point>,
}

impl Model {
    pub fn load(name: &str, bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= 32 * 1024 * 1024, "모델이 32 MiB를 넘습니다.");
        let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        let (faces, units) = match ext.as_str() {
            "stl" => (stl(bytes)?, "모델 단위"),
            "step" | "stp" => {
                let step = stepmesh::read_step(
                    bytes,
                    &stepmesh::Options {
                        linear_deflection: 0.02,
                        max_triangles: Some(MAX_FACES),
                        ..Default::default()
                    },
                )?;
                let mut faces = Vec::new();
                for solid in step.solids {
                    for ids in solid.triangles {
                        ensure!(faces.len() < MAX_FACES, "메시가 너무 큽니다.");
                        faces.push(ids.map(|i| solid.positions[i as usize]));
                    }
                }
                (faces, "mm")
            }
            _ => bail!("STEP 또는 STL을 선택하세요."),
        };
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for p in faces.iter().flatten() {
            for k in 0..3 {
                ensure!(
                    p[k].is_finite() && p[k].abs() <= 1e12,
                    "지원하지 않는 좌표입니다."
                );
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let size = sub(hi, lo);
        ensure!(
            !faces.is_empty() && magnitude(size) > 1e-12,
            "빈 모델입니다."
        );
        Ok(Self {
            faces,
            size,
            middle: std::array::from_fn(|i| (lo[i] + hi[i]) / 2.),
            units,
            yaw: -0.58,
            tilt: -1.09,
            zoom: 1.,
            wire: false,
            measure: false,
            points: Vec::new(),
        })
    }

    pub fn size(&self) -> Point {
        self.size
    }
    pub fn selection(&self) -> Option<String> {
        let [a, b] = self.points.as_slice() else {
            return None;
        };
        Some(format!(
            "메시에서 선택한 두 점 {a:.3?}, {b:.3?} 사이의 근사 거리 {:.3} {}를 검토해 줘.",
            magnitude(sub(*a, *b)),
            self.units
        ))
    }

    pub fn show(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.toggle_value(&mut self.wire, "와이어프레임");
            ui.toggle_value(&mut self.measure, "거리 측정");
            if ui.button("−").clicked() {
                self.zoom = (self.zoom / 1.25).max(0.2);
            }
            if ui.button("＋").clicked() {
                self.zoom = (self.zoom * 1.25).min(6.);
            }
            if ui.button("초기화").clicked() {
                self.zoom = 1.;
                self.tilt = -1.09;
                self.yaw = -0.58;
                self.points.clear();
            }
        });
        let [a, b, c] = self.size;
        ui.label(format!(
            "{a:.3} × {b:.3} × {c:.3} {} · 삼각형 {}개",
            self.units,
            self.faces.len()
        ));
        let h = (ui.available_width() * 0.8).clamp(235., 620.);
        let (area, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click_and_drag());
        if response.dragged() {
            let drag = ui.input(|i| i.pointer.delta());
            self.yaw += f64::from(drag.x) * 0.012;
            self.tilt = (self.tilt + f64::from(drag.y) * 0.012).clamp(-3., 0.1);
        }
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 8., ui.visuals().faint_bg_color);
        let scale =
            f64::from(area.width().min(area.height()) * 0.92 * self.zoom) / magnitude(self.size);
        let space = |p| turn(sub(p, self.middle), self.yaw, self.tilt);
        let project =
            |p: Point| area.center() + vec2((p[0] * scale) as f32, (-p[1] * scale) as f32);
        let mut order: Vec<_> = self
            .faces
            .iter()
            .map(|f| {
                let tri = f.map(space);
                (tri[0][2] + tri[1][2] + tri[2][2], tri, f)
            })
            .collect();
        order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let hit = if self.measure && response.clicked() {
            response.interact_pointer_pos()
        } else {
            None
        };
        let mut selection = None;
        let mut mesh = egui::Mesh::default();
        for (_, tri, face) in order {
            let p = tri.map(project);
            if let Some(point) = hit.and_then(|mouse| pick(p, *face, mouse)) {
                selection = Some(point);
            }
            let normal = cross(sub(tri[1], tri[0]), sub(tri[2], tri[0]));
            let diffuse = (0.32 * normal[0] + 0.54 * normal[1] + 0.76 * normal[2]).abs()
                / magnitude(normal).max(1e-16);
            let color = Color32::from_rgb(
                (65. + 111. * diffuse) as u8,
                (89. + 113. * diffuse) as u8,
                (115. + 118. * diffuse) as u8,
            );
            if self.wire {
                for i in 0..3 {
                    painter.line_segment([p[i], p[(i + 1) % 3]], Stroke::new(0.65_f32, color));
                }
            } else {
                let base = mesh.vertices.len() as u32;
                for v in p {
                    mesh.colored_vertex(v, color);
                }
                mesh.add_triangle(base, base + 1, base + 2);
            }
        }
        if !self.wire {
            painter.add(mesh);
        }
        if let Some(p) = selection {
            if self.points.len() == 2 {
                self.points.clear();
            }
            self.points.push(p);
        }
        let accent = Color32::from_rgb(245, 143, 51);
        let dots = self
            .points
            .iter()
            .map(|p| project(space(*p)))
            .collect::<Vec<_>>();
        for p in &dots {
            painter.circle_filled(*p, 5., accent);
        }
        if let [p, q] = dots.as_slice() {
            painter.line_segment([*p, *q], Stroke::new(2_f32, accent));
            ui.strong(format!(
                "거리 ≈ {:.3} {}",
                magnitude(sub(self.points[0], self.points[1])),
                self.units
            ));
        }
        if self.measure {
            ui.weak("메시 위의 두 점을 선택하세요. 측정값은 근삿값입니다.");
        } else {
            ui.weak("드래그하여 회전합니다.");
        }
    }
}

fn pick([a, b, c]: [Pos2; 3], face: Face, p: Pos2) -> Option<Point> {
    let det = |a: Vec2, b: Vec2| a.x * b.y - a.y * b.x;
    let d = det(b - a, c - a);
    if d.abs() < 1e-6 {
        return None;
    }
    let u = det(p - a, c - a) / d;
    let v = det(b - a, p - a) / d;
    if u < 0. || v < 0. || u + v > 1. {
        return None;
    }
    Some(std::array::from_fn(|i| {
        f64::from(1. - u - v) * face[0][i] + f64::from(u) * face[1][i] + f64::from(v) * face[2][i]
    }))
}

#[test]
fn cad_uses_real_step_faces_and_mesh_coordinates() {
    let bytes = include_bytes!(
        "../../../../docs/native-engine/evidence/research-tool-execution/cad/AthenaModel.step"
    );
    let cad = Model::load("model.step", bytes).unwrap();
    assert_eq!(cad.size(), [30., 50., 23.]);
    assert!(!cad.faces.is_empty());
    assert_eq!(
        pick(
            [egui::pos2(0., 0.), egui::pos2(2., 0.), egui::pos2(0., 2.)],
            [[0., 0., 1.], [2., 0., 1.], [0., 2., 1.]],
            egui::pos2(0.5, 0.5)
        ),
        Some([0.5, 0.5, 1.])
    );
}
#[test]
fn unordered_or_incomplete_stl_is_not_a_measurement() {
    assert!(Model::load("part.stl", b"solid test\nvertex 1 2 3").is_err());
    let m = Model::load(
        "part.stl",
        b"solid test\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendsolid",
    )
    .unwrap();
    assert_eq!(m.size(), [1., 1., 0.]);
    assert_eq!(m.units, "모델 단위");
}
