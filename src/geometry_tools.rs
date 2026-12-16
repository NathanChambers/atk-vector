use crate::{Document, Geometry, Matrix, Paint, Result, Shape, outline};
use clipper2_rust::{
    EndType, FillRule, JoinType, PathsD, PointD, difference_d, inflate_paths_d, intersect_d,
    union_d, union_subjects_d,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt::Write;

#[derive(serde::Serialize)]
pub(crate) struct ContourPath {
    shape: String,
    part: Option<String>,
    closed: bool,
    hole: bool,
    pub points: Vec<[f64; 2]>,
}

const PRECISION: i32 = 4;
const TOLERANCE: f64 = 0.05;
const FILL: FillRule = FillRule::NonZero;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BooleanOp {
    Union,
    Intersect,
    Subtract,
}

fn world_paths(mut paths: PathsD, transform: Matrix) -> Result<PathsD> {
    for p in paths.iter_mut().flatten() {
        let [x, y] = transform.apply(p.x, p.y);
        if !x.is_finite() || !y.is_finite() || x.abs() > 1e10 || y.abs() > 1e10 {
            return Err("Coordinates exceed geometry engine range".into());
        }
        *p = PointD::new(x, y);
    }
    Ok(paths)
}
fn intersections(a: &PathsD, b: &PathsD) -> PathsD {
    intersect_d(a, b, FILL, PRECISION)
}

impl Shape {
    fn regions(&self, painted: bool, probe: Option<[f64; 2]>) -> Result<PathsD> {
        let [a, b, c, d, _, _] = self.transform.0;
        let scale = a.hypot(b) + c.hypot(d);
        let mut contours = outline::flatten(&self.geometry, TOLERANCE / scale)?;
        if let Some([x, y]) = probe {
            let [_, _, _, _, e, f] = self.transform.0;
            let det = a * d - b * c;
            let u = (d * (x - e) - c * (y - f)) / det;
            let v = (a * (y - f) - b * (x - e)) / det;
            let pad = if painted && self.stroke.painted() {
                2. * self.stroke_width + TOLERANCE / scale
            } else {
                TOLERANCE / scale
            };
            contours.retain(|contour| {
                let mut low = [f64::INFINITY; 2];
                let mut high = [f64::NEG_INFINITY; 2];
                for p in &contour.points {
                    low[0] = low[0].min(p.x);
                    low[1] = low[1].min(p.y);
                    high[0] = high[0].max(p.x);
                    high[1] = high[1].max(p.y);
                }
                u >= low[0] - pad && u <= high[0] + pad && v >= low[1] - pad && v <= high[1] + pad
            });
        }
        let mut paths = Vec::new();
        if !painted || self.fill.painted() {
            let fill = contours
                .iter()
                .filter(|c| c.points.len() >= 3)
                .map(|c| c.points.clone())
                .collect();
            paths = union_subjects_d(&world_paths(fill, self.transform)?, FILL, PRECISION);
        }
        if painted && self.stroke.painted() && self.stroke_width > 0. {
            let mut edges = Vec::new();
            for contour in contours.into_iter().filter(|c| c.points.len() > 1) {
                let end = if contour.closed {
                    EndType::Joined
                } else {
                    EndType::Butt
                };
                let local = vec![contour.points];
                if local
                    .iter()
                    .flatten()
                    .any(|p| p.x.abs() > 1e10 || p.y.abs() > 1e10)
                    || self.stroke_width > 1e10
                {
                    return Err("Stroke exceeds geometry engine range".into());
                }
                let outline = inflate_paths_d(
                    &local,
                    self.stroke_width / 2.,
                    JoinType::Miter,
                    end,
                    4.,
                    PRECISION,
                    TOLERANCE / scale,
                );
                edges.extend(outline);
            }
            let edge = world_paths(edges, self.transform)?;
            paths = union_d(&paths, &edge, FILL, PRECISION);
        }
        Ok(paths)
    }
}

impl Document {
    fn shape_region(
        &self,
        shape: &Shape,
        painted: bool,
        probe: Option<[f64; 2]>,
    ) -> Result<PathsD> {
        if !matches!(shape.geometry, Geometry::Instance { .. }) {
            return shape.regions(painted, probe);
        }
        let mut paths = Vec::new();
        for part in self.parts(shape) {
            paths.extend(part.regions(painted, probe)?);
        }
        Ok(union_subjects_d(&paths, FILL, PRECISION))
    }
    fn resolved_region(
        &self,
        shape: &Shape,
        painted: bool,
        probe: Option<[f64; 2]>,
    ) -> Result<PathsD> {
        let mut paths = self.shape_region(shape, painted, probe)?;
        let mut clip = shape.clip.as_deref();
        while let Some(id) = clip {
            let source = self.shape(id)?;
            paths = intersections(&paths, &self.shape_region(source, false, probe)?);
            clip = source.clip.as_deref();
        }
        Ok(paths)
    }

    pub fn boolean(
        &mut self,
        id: String,
        op: BooleanOp,
        left: &str,
        right: &str,
        layer: Option<&str>,
        fill: Paint,
    ) -> Result<()> {
        if self.selection(&id).is_ok() {
            return Err("Boolean result requires a new ID".into());
        }
        let (owner, _) = self.find_shape(left).ok_or("Unknown left operand")?;
        let destination = layer.unwrap_or(&self.layers[owner].id).to_owned();
        self.layers[self.layer_index(&destination)?].editable()?;
        let a = self.resolved_region(self.shape(left)?, false, None)?;
        let b = self.resolved_region(self.shape(right)?, false, None)?;
        let result = match op {
            BooleanOp::Union => union_d(&a, &b, FILL, PRECISION),
            BooleanOp::Intersect => intersections(&a, &b),
            BooleanOp::Subtract => difference_d(&a, &b, FILL, PRECISION),
        };
        let mut d = String::new();
        for ring in result {
            if let Some((first, rest)) = ring.split_first() {
                write!(d, "M{} {}", first.x, first.y)?;
                for point in rest {
                    write!(d, " {} {}", point.x, point.y)?;
                }
                d.push('Z');
            }
        }
        if d.is_empty() {
            d.push_str("M0 0");
        }
        self.put(
            Shape {
                id,
                fill,
                stroke: "none".into(),
                stroke_width: 1.,
                geometry: Geometry::Path { d },
                transform: Matrix::default(),
                group: None,
                clip: None,
            },
            Some(&destination),
        )
    }
    pub fn contours(&self, id: &str, tolerance: Option<f64>) -> Result<Value> {
        let tolerance = tolerance.unwrap_or(TOLERANCE);
        let result = self.contour_paths(id, tolerance)?;
        Ok(
            json!({"space":"artboard","x_axis":"right","y_axis":"down","tolerance":tolerance,"contours":result}),
        )
    }

    pub(crate) fn contour_paths(&self, id: &str, tolerance: f64) -> Result<Vec<ContourPath>> {
        if !tolerance.is_finite() || tolerance <= 0. {
            return Err("Contour tolerance must be finite and positive".into());
        }

        let (layer, indices) = self.selection(id)?;
        let mut result = Vec::new();
        for index in indices {
            let shape = &self.layers[layer].shapes[index];
            for part in self.parts(shape) {
                let [a, b, c, d, _, _] = part.transform.0;
                let scale = a.hypot(b) + c.hypot(d);
                let contours = outline::flatten(&part.geometry, tolerance / scale)?;
                let mut rings = Vec::new();
                let mut open = Vec::new();
                for contour in contours {
                    if contour.closed {
                        rings.push(contour.points);
                    } else {
                        open.push(contour.points);
                    }
                }

                let rings = world_paths(rings, part.transform)?;
                let boundaries = union_subjects_d(&rings, FILL, PRECISION);
                let lines = world_paths(open, part.transform)?;
                let part_id =
                    matches!(shape.geometry, Geometry::Instance { .. }).then_some(&part.id);
                let closed = boundaries.into_iter().map(|ring| (true, ring));
                for (closed, path) in closed.chain(lines.into_iter().map(|line| (false, line))) {
                    let hole = closed && clipper2_rust::area(&path) < 0.;
                    let points: Vec<_> = path.iter().map(|p| [p.x, p.y]).collect();
                    result.push(ContourPath {
                        shape: shape.id.clone(),
                        part: part_id.cloned(),
                        closed,
                        hole,
                        points,
                    });
                }
            }
        }
        Ok(result)
    }

    pub fn bounds(&self, id: &str) -> Result<Value> {
        let (l, indices) = self.selection(id)?;
        let mut bounds: Option<[f64; 4]> = None;
        for i in indices {
            let paths = self.resolved_region(&self.layers[l].shapes[i], true, None)?;
            for p in paths.iter().flatten() {
                let r = bounds.get_or_insert([p.x, p.y, p.x, p.y]);
                r[0] = r[0].min(p.x);
                r[1] = r[1].min(p.y);
                r[2] = r[2].max(p.x);
                r[3] = r[3].max(p.y);
            }
        }
        Ok(bounds.map_or(
            Value::Null,
            |[x, y, right, bottom]| json!({"x":x,"y":y,"width":right-x,"height":bottom-y}),
        ))
    }
    pub fn hit_test(&self, x: f64, y: f64) -> Result<Value> {
        let mut hits = Vec::new();
        for layer in self
            .layers
            .iter()
            .rev()
            .filter(|l| l.visible && l.opacity > 0.)
        {
            for shape in layer.shapes.iter().rev() {
                let paths = self.resolved_region(shape, true, Some([x, y]))?;
                if contains(&paths, x, y) {
                    hits.push(json!({"id":shape.id,"layer":layer.id,"group":shape.group}));
                }
            }
        }
        Ok(json!(hits))
    }
}
fn contains(paths: &PathsD, x: f64, y: f64) -> bool {
    let mut winding = 0;
    for ring in paths {
        let Some(mut a) = ring.last() else {
            continue;
        };
        for b in ring {
            let cross = (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x);
            if cross.abs() < 1e-9 && (x - a.x) * (x - b.x) <= 0. && (y - a.y) * (y - b.y) <= 0. {
                return true;
            }
            if a.y <= y && b.y > y && cross > 0. {
                winding += 1;
            }
            if b.y <= y && a.y > y && cross < 0. {
                winding -= 1;
            }
            a = b;
        }
    }
    winding != 0
}
