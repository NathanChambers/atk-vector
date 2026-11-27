use crate::{Document, Result, Shape};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Matrix(pub [f64; 6]);
impl Default for Matrix {
    fn default() -> Self {
        Self([1., 0., 0., 1., 0., 0.])
    }
}
impl Matrix {
    pub fn identity(&self) -> bool {
        *self == Self::default()
    }
    pub fn apply(self, x: f64, y: f64) -> [f64; 2] {
        let [a, b, c, d, e, f] = self.0;
        [a * x + c * y + e, b * x + d * y + f]
    }
    pub(crate) fn compose(self, rhs: Self) -> Self {
        let [a, b, c, d, _, _] = self.0;
        let [u, v, w, z, x, y] = rhs.0;
        let [e, f] = self.apply(x, y);
        Self([
            a * u + c * v,
            b * u + d * v,
            a * w + c * z,
            b * w + d * z,
            e,
            f,
        ])
    }
    pub fn validate(self) -> Result<()> {
        let [a, b, c, d, _, _] = self.0;
        let det = a * d - b * c;
        if !self.0.iter().all(|v| v.is_finite()) || det == 0. || !det.is_finite() {
            return Err("Transform must be finite and invertible".into());
        }
        Ok(())
    }
    pub fn svg(self) -> String {
        let [a, b, c, d, e, f] = self.0;
        format!("matrix({a} {b} {c} {d} {e} {f})")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transform {
    #[serde(default)]
    translate: [f64; 2],
    #[serde(default = "unit")]
    scale: [f64; 2],
    #[serde(default)]
    rotate: f64,
    #[serde(default)]
    pivot: [f64; 2],
}
fn unit() -> [f64; 2] {
    [1., 1.]
}
impl Transform {
    fn matrix(&self) -> Result<Matrix> {
        let (sin, cos) = self.rotate.to_radians().sin_cos();
        let [x, y] = self.pivot;
        let [sx, sy] = self.scale;
        let [a, b, c, d] = [cos * sx, sin * sx, -sin * sy, cos * sy];
        let m = Matrix([
            a,
            b,
            c,
            d,
            self.translate[0] + x - a * x - c * y,
            self.translate[1] + y - b * x - d * y,
        ]);
        m.validate()?;
        Ok(m)
    }
}

impl Document {
    pub fn shape(&self, id: &str) -> Result<&Shape> {
        let (l, s) = self
            .find_shape(id)
            .ok_or_else(|| format!("Unknown shape '{id}'"))?;
        Ok(&self.layers[l].shapes[s])
    }
    pub fn selection(&self, id: &str) -> Result<(usize, Vec<usize>)> {
        if let Some((l, i)) = self.find_shape(id) {
            return Ok((l, vec![i]));
        }
        for (l, layer) in self.layers.iter().enumerate() {
            let members: Vec<_> = layer
                .shapes
                .iter()
                .enumerate()
                .filter(|(_, s)| s.group.as_deref() == Some(id))
                .map(|(i, _)| i)
                .collect();
            if !members.is_empty() {
                return Ok((l, members));
            }
        }
        Err(format!("Unknown shape or group '{id}'").into())
    }
    pub fn group(&mut self, id: &str, ids: &[String]) -> Result<()> {
        if id.trim().is_empty() || self.selection(id).is_ok() {
            return Err("Group ID is empty or already used".into());
        }
        let first = ids.first().ok_or("Group needs at least one shape")?;
        let (owner, _) = self.find_shape(first).ok_or("Unknown group member")?;
        self.layers[owner].editable()?;
        let mut members = HashSet::new();
        for shape in ids {
            let (l, i) = self.find_shape(shape).ok_or("Unknown group member")?;
            if l != owner || self.layers[l].shapes[i].group.is_some() || !members.insert(i) {
                return Err("Group members must be distinct ungrouped shapes in one layer".into());
            }
        }
        for i in members {
            self.layers[owner].shapes[i].group = Some(id.to_owned());
        }
        Ok(())
    }
    pub fn ungroup(&mut self, id: &str) -> Result<()> {
        let (l, indices) = self.selection(id)?;
        self.layers[l].editable()?;
        if self.layers[l].shapes[indices[0]].group.as_deref() != Some(id) {
            return Err("Expected a group ID".into());
        }
        for i in indices {
            self.layers[l].shapes[i].group = None;
        }
        Ok(())
    }
    pub fn transform(&mut self, id: &str, change: Transform) -> Result<()> {
        let (l, indices) = self.selection(id)?;
        self.layers[l].editable()?;
        let matrix = change.matrix()?;
        for i in indices {
            let shape = &mut self.layers[l].shapes[i];
            shape.transform = matrix.compose(shape.transform);
            shape.transform.validate()?;
        }
        Ok(())
    }
    pub fn duplicate(
        &mut self,
        id: &str,
        new_id: &str,
        destination: Option<&str>,
    ) -> Result<Vec<String>> {
        if new_id.trim().is_empty() || self.selection(new_id).is_ok() {
            return Err("Duplicate requires a new ID".into());
        }
        let (l, indices) = self.selection(id)?;
        let dest = match destination {
            Some(id) => self.layer_index(id)?,
            None => l,
        };
        self.layers[dest].editable()?;
        let group = self.layers[l].shapes[indices[0]].group.as_deref() == Some(id);
        let mut mapping = HashMap::new();
        let mut copies = Vec::new();
        for i in &indices {
            let mut shape = self.layers[l].shapes[*i].clone();
            let name = if group {
                format!("{new_id}/{}", shape.id)
            } else {
                new_id.into()
            };
            if self.selection(&name).is_ok() {
                return Err(format!("ID '{name}' already exists").into());
            }
            mapping.insert(shape.id, name.clone());
            shape.id = name;
            shape.group = group.then(|| new_id.to_owned());
            copies.push(shape);
        }
        for shape in &mut copies {
            if let Some(replacement) = shape.clip.as_ref().and_then(|id| mapping.get(id)) {
                shape.clip = Some(replacement.clone());
            }
        }
        let ids = copies.iter().map(|s| s.id.clone()).collect();
        let insert = if l == dest {
            indices.last().unwrap() + 1
        } else {
            self.layers[dest].shapes.len()
        };
        self.layers[dest].shapes.splice(insert..insert, copies);
        Ok(ids)
    }
    pub fn set_fill(&mut self, id: &str, fill: crate::Paint) -> Result<()> {
        fill.validate()?;
        let (l, indices) = self.selection(id)?;
        self.layers[l].editable()?;
        if indices.iter().any(|&i| {
            matches!(
                self.layers[l].shapes[i].geometry,
                crate::Geometry::Instance { .. }
            )
        }) {
            return Err("Use set_symbol_fill to recolor a symbol part".into());
        }
        for index in indices {
            self.layers[l].shapes[index].fill = fill.clone();
        }
        Ok(())
    }
    pub fn clip(&mut self, id: &str, source: Option<String>) -> Result<()> {
        let (l, indices) = self.selection(id)?;
        self.layers[l].editable()?;
        if let Some(source) = &source {
            self.shape(source)?;
        }
        for i in indices {
            self.layers[l].shapes[i].clip = source.clone();
        }
        self.validate_links()
    }
    pub(crate) fn validate_links(&self) -> Result<()> {
        let mut shapes = HashMap::new();
        let mut groups = HashMap::new();
        for (index, layer) in self.layers.iter().enumerate() {
            for shape in &layer.shapes {
                shapes.insert(shape.id.as_str(), shape);
                if let Some(group) = &shape.group {
                    if group.trim().is_empty()
                        || groups
                            .insert(group.as_str(), index)
                            .is_some_and(|l| l != index)
                    {
                        return Err("A group requires a name and a single layer".into());
                    }
                }
            }
        }
        if groups.keys().any(|id| shapes.contains_key(id)) {
            return Err("Shape and group IDs must be distinct".into());
        }
        let mut resolved = HashSet::new();
        for shape in shapes.values().filter(|s| s.clip.is_some()) {
            let mut path = HashSet::new();
            let mut current = *shape;
            while let Some(id) = current.clip.as_deref() {
                if resolved.contains(current.id.as_str()) {
                    break;
                }
                if !path.insert(current.id.as_str()) {
                    return Err("Circular clip reference".into());
                }
                current = shapes
                    .get(id)
                    .ok_or_else(|| format!("Unknown clip source '{id}'"))?;
            }
            resolved.extend(path);
        }
        Ok(())
    }
}
