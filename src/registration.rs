use crate::{Document, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RegisteredView {
    name: String,
    origin: [f64; 2],
    axes: [String; 2],
    mm_per_unit: f64,
    profiles: BTreeMap<String, String>,
}

const AXES: [&str; 3] = ["X", "Y", "Z"];

fn parse_axis(axis: &str) -> Result<(usize, f64)> {
    let name = axis.strip_prefix('-').unwrap_or(axis);
    let index = AXES
        .iter()
        .position(|a| *a == name)
        .ok_or("Expected X, Y, Z, -X, -Y or -Z")?;
    let sign = if axis.starts_with('-') { -1. } else { 1. };
    Ok((index, sign))
}

struct Span<'a> {
    view: &'a str,
    ends: [f64; 2],
}

impl Document {
    pub fn registered_contours(
        &self,
        views: &[RegisteredView],
        tolerance_mm: f64,
        curve_mm: f64,
    ) -> Result<Value> {
        if views.is_empty() || views.len() > 32 {
            return Err("Expected 1 to 32 orthographic views".into());
        }

        if !tolerance_mm.is_finite() || tolerance_mm < 0. {
            return Err("tolerance_mm must be finite and nonnegative".into());
        }

        let mut names = BTreeSet::new();
        let mut spans: BTreeMap<(&str, &str), Vec<Span>> = BTreeMap::new();
        let mut profiles = Vec::new();
        for view in views {
            if view.name.trim().is_empty() || !names.insert(&view.name) {
                return Err("Each view needs a distinct nonempty name".into());
            }

            if !view.mm_per_unit.is_finite() || view.mm_per_unit <= 0. {
                return Err("mm_per_unit must be finite and positive".into());
            }

            if view.profiles.is_empty() {
                return Err("Each view needs at least one profile".into());
            }

            let (x, sx) = parse_axis(&view.axes[0])?;
            let (y, sy) = parse_axis(&view.axes[1])?;
            if x == y {
                return Err("View axes must be perpendicular".into());
            }

            // Mesh extrudes along the missing axis with cyclic coordinates, e.g. Y uses ZX.
            let normal = 3 - x - y;
            let u = (normal + 1) % 3;
            let v = (normal + 2) % 3;
            let scale = view.mm_per_unit / 1000.;
            for (feature, id) in &view.profiles {
                if feature.trim().is_empty() {
                    return Err("Profile names cannot be blank".into());
                }

                let mut contours = self.contour_paths(id, curve_mm / view.mm_per_unit)?;
                let mut bounds = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
                for point in contours.iter_mut().flat_map(|path| &mut path.points) {
                    let mut world = [0.; 3];
                    world[x] = (point[0] - view.origin[0]) * scale * sx;
                    world[y] = (point[1] - view.origin[1]) * scale * sy;
                    *point = [world[u], world[v]];
                    for (range, &value) in bounds.iter_mut().zip(point.iter()) {
                        if !value.is_finite() || value.abs() > 1e10 {
                            return Err("Registered coordinates exceed model range".into());
                        }

                        range[0] = range[0].min(value);
                        range[1] = range[1].max(value);
                    }
                }

                if !bounds[0][0].is_finite() {
                    return Err(format!("No contour points for {id}").into());
                }

                for (axis, ends) in [AXES[u], AXES[v]].into_iter().zip(bounds) {
                    let span = Span {
                        view: &view.name,
                        ends,
                    };
                    spans.entry((feature, axis)).or_default().push(span);
                }

                profiles.push(json!({
                    "feature":feature, "view":view.name, "id":id, "axis":AXES[normal],
                    "uv":[AXES[u], AXES[v]], "bounds":bounds, "contours":contours
                }));
            }
        }

        let mut checks = Vec::new();
        let mut consistent = true;
        for ((feature, axis), samples) in spans {
            for (i, a) in samples.iter().enumerate() {
                for b in &samples[i + 1..] {
                    let delta = [0, 1].map(|j| (b.ends[j] - a.ends[j]) * 1000.);
                    let pass = delta.iter().all(|v| v.abs() <= tolerance_mm + 1e-9);
                    consistent &= pass;
                    checks.push(json!({
                        "feature":feature,"axis":axis,"from":a.view,"to":b.view,
                        "delta_mm":delta,"pass":pass
                    }));
                }
            }
        }

        Ok(
            json!({"units":"m","views":views,"profiles":profiles,"curve_mm":curve_mm,
            "tolerance_mm":tolerance_mm,"consistent":(!checks.is_empty()).then_some(consistent),
            "checks":checks}),
        )
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    pub views: Vec<RegisteredView>,
    pub tolerance_mm: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curve_mm: Option<f64>,
    #[serde(default)]
    features: BTreeMap<String, Feature>,
    #[serde(default)]
    landmarks: BTreeMap<String, Landmark>,
    #[serde(default)]
    distances: Vec<Distance>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Feature {
    role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    material: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Landmark {
    // Each named view points to the centre of an independent drawn marker.
    marks: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_mm: Option<[f64; 3]>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Distance {
    from: String,
    to: String,
    length_mm: f64,
}

impl Registration {
    pub fn evaluate(&self, doc: &Document, camera: Option<GuideCamera>) -> Result<Value> {
        let curve = self.curve_mm.unwrap_or(0.25);
        let mut result = doc.registered_contours(&self.views, self.tolerance_mm, curve)?;
        for (name, feature) in &self.features {
            if !self
                .views
                .iter()
                .any(|view| view.profiles.contains_key(name))
            {
                return Err(format!("No registered profile for feature '{name}'").into());
            }

            if feature.role.trim().is_empty()
                || feature
                    .material
                    .as_ref()
                    .is_some_and(|m| m.trim().is_empty())
            {
                return Err("Construction roles and supplied material IDs cannot be blank".into());
            }
        }

        result["features"] = json!(self.features);
        let mut marks = BTreeMap::new();
        let mut checks = Vec::new();
        let mut consistent = result["consistent"].as_bool().unwrap_or(true);
        for (name, landmark) in &self.landmarks {
            let (point, comparisons) = landmark.resolve(name, self, doc, curve)?;
            checks.extend(comparisons);
            marks.insert(name, point);
        }

        for constraint in &self.distances {
            if constraint.length_mm < 0.
                || !constraint.length_mm.is_finite()
                || constraint.from == constraint.to
            {
                return Err(
                    "Distance requires different landmarks and a finite nonnegative length".into(),
                );
            }

            let lookup = |name: &String| {
                marks
                    .get(name)
                    .ok_or_else(|| format!("Unknown landmark '{name}'"))
            };
            let from = lookup(&constraint.from)?;
            let to = lookup(&constraint.to)?;
            let actual = norm(sub(*to, *from)) * 1000.;
            let delta = actual - constraint.length_mm;
            checks.push(json!({
                "distance":constraint,"actual_mm":actual,"delta_mm":delta,
                "pass":delta.abs() <= self.tolerance_mm + 1e-9
            }));
        }

        if !checks.is_empty() {
            consistent &= checks.iter().all(|check| check["pass"] == true);
            result["consistent"] = json!(consistent);
        }

        result["landmarks_m"] = json!(marks);
        result["constraints"] = json!(checks);
        if let Some(camera) = camera {
            result["guide"] = camera.project(&marks)?;
        }
        Ok(result)
    }
}

impl Landmark {
    fn resolve(
        &self,
        name: &str,
        registration: &Registration,
        doc: &Document,
        curve: f64,
    ) -> Result<([f64; 3], Vec<Value>)> {
        if name.trim().is_empty() || self.marks.len() < 2 {
            return Err("Each named landmark needs marks in two or more views".into());
        }

        let mut observations: [BTreeMap<&str, f64>; 3] = Default::default();
        for (view_name, id) in &self.marks {
            let view = registration
                .views
                .iter()
                .find(|v| v.name == *view_name)
                .ok_or_else(|| format!("Unknown view '{view_name}' for landmark '{name}'"))?;
            let paths = doc.contour_paths(id, curve / view.mm_per_unit)?;
            for i in 0..2 {
                let (axis, sign) = parse_axis(&view.axes[i])?;
                let mut low = f64::INFINITY;
                let mut high = f64::NEG_INFINITY;
                for point in paths.iter().flat_map(|path| &path.points) {
                    low = low.min(point[i]);
                    high = high.max(point[i]);
                }

                let centre = ((low + high) * 0.5 - view.origin[i]) * sign * view.mm_per_unit;
                if !centre.is_finite() || centre.abs() > 1e13 {
                    return Err(format!("No usable centre for landmark '{name}' on '{id}'").into());
                }
                observations[axis].insert(view_name, centre);
            }
        }

        let mut checks = Vec::new();
        let mut point = [0.; 3];
        for (i, samples) in observations.iter().enumerate() {
            let axis = AXES[i];
            if samples.is_empty() {
                return Err(format!("Landmark '{name}' needs a view spanning {axis}").into());
            }

            let mean = samples.values().sum::<f64>() / samples.len() as f64;
            point[i] = mean / 1000.;
            let min = samples.values().copied().fold(f64::INFINITY, f64::min);
            let max = samples.values().copied().fold(f64::NEG_INFINITY, f64::max);
            let target = self.target_mm.map(|target| target[i]);
            let error = target
                .map(|t| (min - t).abs().max((max - t).abs()))
                .unwrap_or(0.);
            let pass = (max - min).max(error) <= registration.tolerance_mm + 1e-9;
            checks.push(json!({
                "landmark":name,"axis":axis,"samples_mm":samples,"spread_mm":max-min,
                "target_mm":target,"pass":pass
            }));
        }
        Ok((point, checks))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GuideCamera {
    eye_m: [f64; 3],
    target_m: [f64; 3],
    up: [f64; 3],
    focal_px: f64,
    principal_px: [f64; 2],
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| a[i] - b[i])
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

fn cross([x, y, z]: [f64; 3], [a, b, c]: [f64; 3]) -> [f64; 3] {
    [y * c - z * b, z * a - x * c, x * b - y * a]
}

fn unit(a: [f64; 3]) -> Result<[f64; 3]> {
    let length = norm(a);
    if !length.is_finite() || length < 1e-9 {
        return Err("Invalid or parallel guide camera axes".into());
    }
    Ok(a.map(|v| v / length))
}

impl GuideCamera {
    fn project(&self, marks: &BTreeMap<&String, [f64; 3]>) -> Result<Value> {
        if marks.is_empty() || self.focal_px <= 0. || !self.focal_px.is_finite() {
            return Err("A perspective guide needs landmarks and positive focal_px".into());
        }

        let forward = unit(sub(self.target_m, self.eye_m))?;
        let right = unit(cross(forward, self.up))?;
        let up = cross(right, forward);
        let mut pixels = BTreeMap::new();
        for (name, point) in marks {
            let delta = sub(*point, self.eye_m);
            let depth = dot(delta, forward);
            if depth <= 1e-9 {
                pixels.insert(name, Value::Null);
                continue;
            }

            let scale = self.focal_px / depth;
            let x = self.principal_px[0] + dot(delta, right) * scale;
            let y = self.principal_px[1] - dot(delta, up) * scale;
            if !x.is_finite() || !y.is_finite() {
                return Err("Guide projection exceeds numerical range".into());
            }
            pixels.insert(name, json!([x, y]));
        }
        Ok(json!({"camera":self,"points_px":pixels}))
    }
}
