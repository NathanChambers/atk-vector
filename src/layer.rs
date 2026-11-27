use crate::{Document, Result, Shape};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
}

impl BlendMode {
    pub fn css(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Multiply => "multiply",
            Self::Screen => "screen",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Effect {
    Blur {
        radius: f32,
    },
    DropShadow {
        radius: f32,
        dx: f32,
        dy: f32,
        color: String,
    },
}

impl Effect {
    pub fn validate(&self) -> Result<()> {
        let radius = match self {
            Self::Blur { radius } => radius,
            Self::DropShadow {
                radius,
                color,
                dx,
                dy,
            } => {
                if !dx.is_finite() || !dy.is_finite() {
                    return Err("Shadow offsets must be finite".into());
                }
                if color.len() != 7
                    || !color.starts_with('#')
                    || !color[1..].bytes().all(|c| c.is_ascii_hexdigit())
                {
                    return Err("Shadow color requires #rrggbb".into());
                }
                radius
            }
        };
        if !(0.0..=250.0).contains(radius) {
            return Err("Effect radius must be between 0 and 250".into());
        }
        Ok(())
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct LayerChanges {
    pub name: Option<String>,
    pub visible: Option<bool>,
    pub locked: Option<bool>,
    pub opacity: Option<f32>,
    pub blend_mode: Option<BlendMode>,
    pub effects: Option<Vec<Effect>>,
}

#[derive(Serialize, Deserialize)]
pub struct Layer {
    pub id: String,
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub opacity: f32,
    pub blend_mode: BlendMode,
    pub effects: Vec<Effect>,
    pub shapes: Vec<Shape>,
}

impl Layer {
    pub fn new(id: String, name: String) -> Self {
        Self {
            id,
            name,
            visible: true,
            locked: false,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            effects: vec![],
            shapes: vec![],
        }
    }
    pub(crate) fn editable(&self) -> Result<()> {
        if self.locked {
            return Err(format!("Layer '{}' is locked", self.id).into());
        }
        Ok(())
    }
    pub fn update(&mut self, changes: LayerChanges) -> Result<()> {
        if changes.locked != Some(false) {
            self.editable()?;
        }
        if let Some(value) = changes.name {
            self.name = value;
        }
        if let Some(value) = changes.visible {
            self.visible = value;
        }
        if let Some(value) = changes.locked {
            self.locked = value;
        }
        if let Some(value) = changes.opacity {
            self.opacity = value;
        }
        if let Some(value) = changes.blend_mode {
            self.blend_mode = value;
        }
        if let Some(value) = changes.effects {
            self.effects = value;
        }
        Ok(())
    }
}

impl Document {
    pub fn layer_index(&self, id: &str) -> Result<usize> {
        self.layers
            .iter()
            .position(|layer| layer.id == id)
            .ok_or_else(|| format!("Unknown layer '{id}'").into())
    }
    pub(crate) fn find_shape(&self, id: &str) -> Option<(usize, usize)> {
        self.layers
            .iter()
            .enumerate()
            .find_map(|(layer_index, layer)| {
                layer
                    .shapes
                    .iter()
                    .position(|shape| shape.id == id)
                    .map(|index| (layer_index, index))
            })
    }
    pub fn put(&mut self, shape: Shape, layer: Option<&str>) -> Result<()> {
        if let Some((owner, index)) = self.find_shape(&shape.id) {
            if layer.is_some_and(|id| id != self.layers[owner].id) {
                return Err("Use move_shape to change layers".into());
            }
            self.layers[owner].editable()?;
            self.layers[owner].shapes[index] = shape;
        } else {
            let owner = self.layer_index(layer.unwrap_or("artwork"))?;
            self.layers[owner].editable()?;
            self.layers[owner].shapes.push(shape);
        }
        Ok(())
    }
    pub fn remove_shape(&mut self, id: &str) -> Result<()> {
        let (owner, index) = self.find_shape(id).ok_or("Unknown shape ID")?;
        self.layers[owner].editable()?;
        if self
            .layers
            .iter()
            .flat_map(|l| &l.shapes)
            .any(|s| s.clip.as_deref() == Some(id))
        {
            return Err("Detach dependent clips before removing their source".into());
        }
        self.layers[owner].shapes.remove(index);
        Ok(())
    }
    pub fn move_shape(&mut self, id: &str, layer: Option<&str>, index: usize) -> Result<()> {
        let (owner, old) = self.find_shape(id).ok_or("Unknown shape ID")?;
        let dest = match layer {
            Some(id) => self.layer_index(id)?,
            None => owner,
        };
        self.layers[owner].editable()?;
        self.layers[dest].editable()?;
        if dest != owner && self.layers[owner].shapes[old].group.is_some() {
            return Err("Ungroup the shape before moving it to another layer".into());
        }
        if index > self.layers[dest].shapes.len() - usize::from(owner == dest) {
            return Err("Shape index out of range".into());
        }
        let shape = self.layers[owner].shapes.remove(old);
        self.layers[dest].shapes.insert(index, shape);
        Ok(())
    }
    pub fn move_layer(&mut self, id: &str, index: usize) -> Result<()> {
        let old = self.layer_index(id)?;
        self.layers[old].editable()?;
        if index >= self.layers.len() {
            return Err("Layer index out of range".into());
        }
        let layer = self.layers.remove(old);
        self.layers.insert(index, layer);
        Ok(())
    }
    pub fn remove_layer(&mut self, id: &str) -> Result<()> {
        let index = self.layer_index(id)?;
        self.layers[index].editable()?;
        if id == "artwork" {
            return Err("Artwork is the default insertion layer".into());
        }
        if !self.layers[index].shapes.is_empty() {
            return Err("Move or remove the layer's shapes first".into());
        }
        self.layers.remove(index);
        Ok(())
    }
}
