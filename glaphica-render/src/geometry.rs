use std::sync::Arc;

use crate::storage::Rect;

pub type Point = [f32; 2];
type PrecisePoint = [f64; 2];

const AREA_EPSILON: f64 = 1.0e-8;
const EDGE_EPSILON: f64 = 1.0e-7;
const PARAMETER_EPSILON: f64 = 1.0e-10;
const CUT_EPSILON: f64 = f64::EPSILON * 16.0;

#[derive(Clone, Debug)]
pub struct MeshVersion {
    pub positions: Vec<Point>,
    pub triangles: Vec<[usize; 3]>,
}

#[derive(Clone, Debug)]
pub struct MeshMap {
    pub(crate) source: Arc<MeshVersion>,
    pub(crate) positions: Vec<Point>,
}

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub position: Point,
    pub triangle: usize,
}

#[derive(Clone, Debug)]
pub struct PointMapping {
    layers: Vec<Vec<MappingTriangle>>,
}

#[derive(Clone, Debug)]
enum MappingTriangle {
    Invertible {
        origin: PrecisePoint,
        coefficients: [PrecisePoint; 2],
        inverse_area: f64,
        source: [PrecisePoint; 3],
        mirrored: bool,
    },
    Collapsed([MappingEdge; 3]),
}

#[derive(Clone, Debug)]
struct MappingEdge {
    origin: PrecisePoint,
    direction: PrecisePoint,
    inverse_length: f64,
    tolerance_squared: f64,
}

impl PointMapping {
    /// Maps are ordered from the displayed image towards the edited resource.
    /// Window view transforms belong outside this chain.
    pub fn new(maps: &[Arc<MeshMap>]) -> Self {
        let layers = maps
            .iter()
            .map(|map| {
                (0..map.source.triangles.len())
                    .map(|index| {
                        let output = map.output_triangle(index);
                        if degenerate(output) {
                            return MappingTriangle::Collapsed([0, 1, 2].map(|edge| {
                                let origin = output[edge];
                                let direction = sub(output[(edge + 1) % 3], origin);
                                let length = dot(direction, direction);
                                MappingEdge {
                                    origin,
                                    direction,
                                    inverse_length: if length == 0.0 { 0.0 } else { 1.0 / length },
                                    tolerance_squared: EDGE_EPSILON.powi(2) * length.max(1.0),
                                }
                            }));
                        }
                        let [origin, b, c] = output;
                        let b = sub(b, origin);
                        let c = sub(c, origin);
                        let determinant = cross(b, c);
                        let source = map.source_triangle(index);
                        MappingTriangle::Invertible {
                            origin,
                            coefficients: [[c[1], -c[0]], [-b[1], b[0]]],
                            inverse_area: 1.0 / determinant,
                            source,
                            mirrored: determinant.is_sign_negative()
                                != area(source).is_sign_negative(),
                        }
                    })
                    .collect()
            })
            .collect();
        Self { layers }
    }

    /// `point` must have finite coordinates.
    pub fn map(&self, point: Point) -> Option<Point> {
        let mut point = precise(point);
        let mut mirrored = false;
        for layer in &self.layers {
            let mut hit = None;
            for triangle in layer.iter().rev() {
                match triangle {
                    MappingTriangle::Collapsed(edges) => {
                        if edges.iter().any(|edge| {
                            let t = (dot(sub(point, edge.origin), edge.direction)
                                * edge.inverse_length)
                                .clamp(0.0, 1.0);
                            let projected =
                                [0, 1].map(|axis| edge.origin[axis] + edge.direction[axis] * t);
                            let delta = sub(point, projected);
                            dot(delta, delta) <= edge.tolerance_squared
                        }) {
                            return None;
                        }
                    }
                    MappingTriangle::Invertible {
                        origin,
                        coefficients,
                        inverse_area,
                        source,
                        mirrored,
                    } => {
                        // Keep coefficients factored around a local origin so exact
                        // edge cancellation survives large translations and thin faces.
                        let relative = sub(point, *origin);
                        let v = dot(relative, coefficients[0]) * inverse_area;
                        let w = dot(relative, coefficients[1]) * inverse_area;
                        let weights = [1.0 - v - w, v, w];
                        if weights.iter().all(|&value| value >= -PARAMETER_EPSILON) {
                            let mapped = [0, 1]
                                .map(|axis| (0..3).map(|i| weights[i] * source[i][axis]).sum());
                            hit = Some((mapped, *mirrored));
                            break;
                        }
                    }
                }
            }
            let (mapped, flip) = hit?;
            point = mapped;
            mirrored ^= flip;
        }
        (!mirrored).then(|| rounded(point))
    }
}

impl MeshMap {
    pub fn new(source: Arc<MeshVersion>, positions: Vec<Point>) -> Result<Self, String> {
        if positions.len() != source.positions.len() {
            return Err("MeshMap needs one output position for every source vertex".into());
        }
        if positions
            .iter()
            .chain(&source.positions)
            .flatten()
            .any(|v| !v.is_finite())
        {
            return Err("Mesh positions must be finite".into());
        }
        for triangle in &source.triangles {
            if triangle
                .iter()
                .any(|&index| index >= source.positions.len())
            {
                return Err("Mesh triangle index is out of range".into());
            }
            if degenerate(triangle.map(|index| precise(source.positions[index]))) {
                return Err("Source mesh triangles must not be degenerate".into());
            }
        }
        Ok(Self { source, positions })
    }

    // Quad vertices run clockwise on the screen, starting at the upper left.
    pub fn quad(width: f32, height: f32, positions: [Point; 4]) -> Result<Self, String> {
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return Err("Mesh source dimensions must be finite and positive".into());
        }
        Self::new(
            Arc::new(MeshVersion {
                positions: vec![[0.0, 0.0], [width, 0.0], [width, height], [0.0, height]],
                triangles: vec![[0, 1, 2], [0, 2, 3]],
            }),
            positions.to_vec(),
        )
    }

    pub fn sample(&self, point: Point, editable: bool) -> Option<Hit> {
        let triangle = self.top_triangle(precise(point), editable)?;
        if degenerate(self.output_triangle(triangle)) || (editable && self.mirrored(triangle)) {
            return None;
        }
        Some(Hit {
            position: rounded(self.inverse(precise(point), triangle)),
            triangle,
        })
    }

    fn output_triangle(&self, triangle: usize) -> [PrecisePoint; 3] {
        self.source.triangles[triangle].map(|index| precise(self.positions[index]))
    }

    fn source_triangle(&self, triangle: usize) -> [PrecisePoint; 3] {
        self.source.triangles[triangle].map(|index| precise(self.source.positions[index]))
    }

    fn mirrored(&self, triangle: usize) -> bool {
        area(self.output_triangle(triangle)).is_sign_negative()
            != area(self.source_triangle(triangle)).is_sign_negative()
    }

    fn top_triangle(&self, point: PrecisePoint, include_degenerate: bool) -> Option<usize> {
        if point.iter().any(|v| !v.is_finite()) {
            return None;
        }
        (0..self.source.triangles.len()).rev().find(|&index| {
            let triangle = self.output_triangle(index);
            if degenerate(triangle) {
                include_degenerate
                    && (0..3)
                        .any(|edge| on_segment(point, triangle[edge], triangle[(edge + 1) % 3]))
            } else {
                weights(point, triangle)
                    .iter()
                    .all(|&v| v >= -PARAMETER_EPSILON)
            }
        })
    }

    fn inverse(&self, point: PrecisePoint, triangle: usize) -> PrecisePoint {
        let weights = weights(point, self.output_triangle(triangle));
        let source = self.source_triangle(triangle);
        [0, 1].map(|axis| (0..3).map(|i| weights[i] * source[i][axis]).sum())
    }

    pub(crate) fn output_bounds(&self, width: u32, height: u32) -> Rect {
        let mut lo = [f32::INFINITY; 2];
        let mut hi = [f32::NEG_INFINITY; 2];
        for p in &self.positions {
            for axis in 0..2 {
                if p[axis].abs() > 1_048_576.0 {
                    return Rect::full(width, height);
                }
                lo[axis] = lo[axis].min(p[axis]);
                hi[axis] = hi[axis].max(p[axis]);
            }
        }
        Rect {
            x0: (lo[0] - 1.0).floor() as u32,
            y0: (lo[1] - 1.0).floor() as u32,
            x1: (hi[0] + 1.0).ceil() as u32,
            y1: (hi[1] + 1.0).ceil() as u32,
        }
        .clip(width, height)
    }

    pub(crate) fn project_region(&self, dirty: Rect, width: u32, height: u32) -> Rect {
        if dirty.is_empty() {
            return Rect::default();
        }
        let from = [f64::from(dirty.x0) - 1.0, f64::from(dirty.y0) - 1.0];
        let to = [f64::from(dirty.x1) + 1.0, f64::from(dirty.y1) + 1.0];
        let mut result = Rect::default();
        for index in 0..self.source.triangles.len() {
            let source = self.source_triangle(index);
            let output = self.output_triangle(index);
            // Large coordinates amplify affine cancellation beyond a pixel-sized bound.
            if source
                .iter()
                .chain(&output)
                .flatten()
                .any(|v| v.abs() > 1_048_576.0)
            {
                return Rect::full(width, height);
            }
            let source_min =
                [0, 1].map(|axis| source.iter().map(|p| p[axis]).fold(f64::INFINITY, f64::min));
            let source_max = [0, 1].map(|axis| {
                source
                    .iter()
                    .map(|p| p[axis])
                    .fold(f64::NEG_INFINITY, f64::max)
            });
            let from = [0, 1].map(|axis| from[axis].max(source_min[axis]));
            let to = [0, 1].map(|axis| to[axis].min(source_max[axis]));
            if (0..2).any(|axis| from[axis] > to[axis]) {
                continue;
            }
            let mut low = [f64::INFINITY; 2];
            let mut high = [f64::NEG_INFINITY; 2];
            for point in [from, [from[0], to[1]], [to[0], from[1]], to] {
                let weights = weights(point, source);
                for axis in 0..2 {
                    let value = (0..3).map(|i| weights[i] * output[i][axis]).sum::<f64>();
                    low[axis] = low[axis].min(value);
                    high[axis] = high[axis].max(value);
                }
            }
            for axis in 0..2 {
                low[axis] =
                    low[axis].max(output.iter().map(|p| p[axis]).fold(f64::INFINITY, f64::min));
                high[axis] = high[axis].min(
                    output
                        .iter()
                        .map(|p| p[axis])
                        .fold(f64::NEG_INFINITY, f64::max),
                );
            }
            let projected = Rect {
                x0: (low[0] - 1.0).floor().clamp(0.0, f64::from(width)) as u32,
                y0: (low[1] - 1.0).floor().clamp(0.0, f64::from(height)) as u32,
                x1: (high[0] + 1.0).ceil().clamp(0.0, f64::from(width)) as u32,
                y1: (high[1] + 1.0).ceil().clamp(0.0, f64::from(height)) as u32,
            };
            result = result.union(projected);
        }
        result
    }
}

/// Maps are ordered from the displayed image towards the edited resource.
/// Window view transforms belong outside this chain.
pub fn map_point(point: Point, maps: &[Arc<MeshMap>]) -> Option<Point> {
    map_precise(precise(point), maps).map(rounded)
}

fn map_precise(mut point: PrecisePoint, maps: &[Arc<MeshMap>]) -> Option<PrecisePoint> {
    if point.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let mut mirrored = false;
    for map in maps {
        let triangle = map.top_triangle(point, true)?;
        if degenerate(map.output_triangle(triangle)) {
            return None;
        }
        mirrored ^= map.mirrored(triangle);
        point = map.inverse(point, triangle);
    }
    (!mirrored).then_some(point)
}

struct Piece {
    from: PrecisePoint,
    to: PrecisePoint,
    start: f64,
    end: f64,
    mirrored: bool,
}

/// Returns continuous resource-space polylines, resetting at holes and folds.
/// `sample` receives the mapped position and its fraction along the original input segment.
pub fn map_path<T>(
    from: Point,
    to: Point,
    maps: &[Arc<MeshMap>],
    mut sample: impl FnMut(Point, f64) -> T,
) -> Vec<Vec<T>> {
    if from.iter().chain(&to).any(|v| !v.is_finite()) {
        return Vec::new();
    }
    if from == to {
        return map_point(from, maps)
            .map(|p| vec![vec![sample(p, 1.0)]])
            .unwrap_or_default();
    }
    let original_from = precise(from);
    let original_to = precise(to);
    let mut pieces = vec![Piece {
        from: original_from,
        to: original_to,
        start: 0.0,
        end: 1.0,
        mirrored: false,
    }];
    for map in maps {
        let mut next = Vec::new();
        for piece in pieces {
            let mut cuts = vec![0.0, 1.0];
            // Every edge matters: an occluding triangle can lie between two
            // events whose endpoints hit the same underlying triangle.
            for index in 0..map.source.triangles.len() {
                let triangle = map.output_triangle(index);
                for edge in 0..3 {
                    edge_cuts(
                        piece.from,
                        piece.to,
                        triangle[edge],
                        triangle[(edge + 1) % 3],
                        &mut cuts,
                    );
                }
            }
            cuts.sort_unstable_by(f64::total_cmp);
            cuts.dedup_by(|a, b| (*a - *b).abs() <= CUT_EPSILON);
            for interval in cuts.windows(2) {
                let [start, end] = [interval[0], interval[1]];
                let middle = lerp(piece.from, piece.to, (start + end) * 0.5);
                let Some(triangle) = map.top_triangle(middle, true) else {
                    continue;
                };
                if degenerate(map.output_triangle(triangle)) {
                    continue;
                }
                next.push(Piece {
                    from: map.inverse(lerp(piece.from, piece.to, start), triangle),
                    to: map.inverse(lerp(piece.from, piece.to, end), triangle),
                    start: piece.start + (piece.end - piece.start) * start,
                    end: piece.start + (piece.end - piece.start) * end,
                    mirrored: piece.mirrored ^ map.mirrored(triangle),
                });
            }
        }
        pieces = next;
    }
    let mut paths: Vec<Vec<T>> = Vec::new();
    let mut previous: Option<Piece> = None;
    for piece in pieces {
        if piece.mirrored {
            previous = None;
            continue;
        }
        let continuous = previous.as_ref().is_some_and(|previous| {
            (previous.end - piece.start).abs() <= CUT_EPSILON
                && close(previous.to, piece.from)
                && map_precise(lerp(original_from, original_to, piece.start), maps)
                    .is_some_and(|boundary| close(boundary, piece.from))
        });
        if continuous {
            paths
                .last_mut()
                .unwrap()
                .push(sample(rounded(piece.to), piece.end));
        } else {
            paths.push(vec![
                sample(rounded(piece.from), piece.start),
                sample(rounded(piece.to), piece.end),
            ]);
        }
        previous = Some(piece);
    }
    paths
}

fn precise(point: Point) -> PrecisePoint {
    point.map(f64::from)
}

fn rounded(point: PrecisePoint) -> Point {
    point.map(|v| v as f32)
}

fn sub(a: PrecisePoint, b: PrecisePoint) -> PrecisePoint {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: PrecisePoint, b: PrecisePoint) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn cross(a: PrecisePoint, b: PrecisePoint) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn area([a, b, c]: [PrecisePoint; 3]) -> f64 {
    cross(sub(b, a), sub(c, a))
}

fn degenerate(triangle: [PrecisePoint; 3]) -> bool {
    let scale = (0..3)
        .map(|i| {
            let edge = sub(triangle[i], triangle[(i + 1) % 3]);
            dot(edge, edge)
        })
        .fold(1.0, f64::max);
    area(triangle).abs() <= AREA_EPSILON * scale
}

fn weights(point: PrecisePoint, [a, b, c]: [PrecisePoint; 3]) -> [f64; 3] {
    let determinant = area([a, b, c]);
    let v = cross(sub(point, a), sub(c, a)) / determinant;
    let w = cross(sub(b, a), sub(point, a)) / determinant;
    [1.0 - v - w, v, w]
}

fn lerp(a: PrecisePoint, b: PrecisePoint, t: f64) -> PrecisePoint {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn close(a: PrecisePoint, b: PrecisePoint) -> bool {
    (0..2).all(|axis| {
        (a[axis] - b[axis]).abs() <= 1.0e-8 + 1.0e-12 * a[axis].abs().max(b[axis].abs())
    })
}

fn on_segment(point: PrecisePoint, a: PrecisePoint, b: PrecisePoint) -> bool {
    let edge = sub(b, a);
    let length = dot(edge, edge);
    let t = if length == 0.0 {
        0.0
    } else {
        dot(sub(point, a), edge) / length
    };
    let delta = sub(point, lerp(a, b, t.clamp(0.0, 1.0)));
    dot(delta, delta) <= EDGE_EPSILON.powi(2) * length.max(1.0)
}

fn edge_cuts(
    from: PrecisePoint,
    to: PrecisePoint,
    a: PrecisePoint,
    b: PrecisePoint,
    cuts: &mut Vec<f64>,
) {
    let direction = sub(to, from);
    let edge = sub(b, a);
    let offset = sub(a, from);
    let denominator = cross(direction, edge);
    let tolerance = f64::EPSILON * dot(direction, direction).sqrt() * dot(edge, edge).sqrt() * 16.0;
    if denominator.abs() > tolerance {
        let t = cross(offset, edge) / denominator;
        let u = cross(offset, direction) / denominator;
        if (-PARAMETER_EPSILON..=1.0 + PARAMETER_EPSILON).contains(&t)
            && (-PARAMETER_EPSILON..=1.0 + PARAMETER_EPSILON).contains(&u)
        {
            cuts.push(t.clamp(0.0, 1.0));
        }
    } else if on_segment(a, from, to) || on_segment(b, from, to) {
        let length = dot(direction, direction);
        if length > 0.0 {
            for point in [a, b] {
                let t = dot(sub(point, from), direction) / length;
                if (0.0..=1.0).contains(&t) {
                    cuts.push(t);
                }
            }
        }
    }
}
