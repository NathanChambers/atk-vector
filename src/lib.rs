mod editing;
mod geometry_tools;
mod layer;
mod outline;
mod registration;
pub use registration::{GuideCamera, RegisteredView, Registration};
mod paint;
pub use editing::{Matrix, Transform};
pub use geometry_tools::BooleanOp;
pub use layer::{BlendMode, Effect, Layer, LayerChanges};
pub use paint::Paint;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
mod symbols;
use std::{
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn session_dir(project: &Path, session: &str) -> Result<PathBuf> {
    if session.is_empty()
        || !session
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err("Session IDs allow letters, digits, hyphens and underscores".into());
    }
    Ok(project.join(".vector").join("sessions").join(session))
}

#[derive(Serialize, Deserialize)]
pub struct Document {
    pub version: u32,
    #[serde(default)]
    pub revision: u64,
    pub width: u32,
    pub height: u32,
    pub layers: Vec<Layer>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub symbols: BTreeMap<String, Vec<Shape>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration: Option<Registration>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            symbols: BTreeMap::new(),
            registration: None,
            version: 2,
            revision: 0,
            width: 800,
            height: 600,
            layers: vec![Layer::new("artwork".into(), "Artwork".into())],
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Shape {
    pub id: String,
    #[serde(default = "default_fill")]
    pub fill: Paint,
    #[serde(default = "default_stroke")]
    pub stroke: Paint,
    #[serde(default = "default_width")]
    pub stroke_width: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Matrix::identity")]
    pub transform: Matrix,
    #[serde(flatten)]
    pub geometry: Geometry,
}

fn default_fill() -> Paint {
    "#3546a0".into()
}
fn default_stroke() -> Paint {
    "none".into()
}
fn default_width() -> f64 {
    1.0
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Geometry {
    Instance {
        symbol: String,
    },
    Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    Ellipse {
        cx: f64,
        cy: f64,
        rx: f64,
        ry: f64,
    },
    Path {
        d: String,
    },
}

impl Document {
    pub fn lock_session(dir: &Path) -> Result<fs::File> {
        fs::create_dir_all(dir)?;
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("write.lock"))?;
        file.lock()?;
        Ok(file)
    }

    pub fn save(&mut self, dir: &Path) -> Result<()> {
        self.revision += 1;

        let temp = dir.join("document.tmp");
        fs::write(&temp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(temp, dir.join("document.json"))?;
        Ok(())
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let bytes = fs::read(dir.join("document.json"))?;
        let mut stored: serde_json::Value = serde_json::from_slice(&bytes)?;
        match stored["version"].as_u64() {
            Some(1) => {
                let mut layer = Layer::new("artwork".into(), "Artwork".into());
                layer.shapes = serde_json::from_value(stored["shapes"].take())?;
                stored["layers"] = serde_json::to_value([layer])?;
                stored["version"] = 2.into();
            }
            Some(2..=5) => {}
            _ => return Err("Unsupported document version".into()),
        }
        let doc: Self = serde_json::from_value(stored)?;
        doc.validate()?;
        Ok(doc)
    }

    pub fn validate(&self) -> Result<()> {
        if self.width == 0 || self.height == 0 {
            return Err("Artboard dimensions must be positive".into());
        }
        let mut ids = std::collections::HashSet::new();
        let mut layer_ids = std::collections::HashSet::new();
        for layer in &self.layers {
            if layer.id.trim().is_empty()
                || layer.name.trim().is_empty()
                || layer
                    .name
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}'))
                || !layer_ids.insert(layer.id.as_str())
            {
                return Err("Layers require unique IDs and nonempty names".into());
            }
            if !(0.0..=1.0).contains(&layer.opacity) {
                return Err("Layer opacity must be between 0 and 1".into());
            }
            for effect in &layer.effects {
                effect.validate()?;
            }
        }
        if !layer_ids.contains("artwork") {
            return Err("Missing default artwork layer".into());
        }
        for shape in self.layers.iter().flat_map(|layer| &layer.shapes) {
            if shape.id.trim().is_empty() || !ids.insert(&shape.id) {
                return Err("Shapes require unique, nonempty IDs".into());
            }
            if let Geometry::Instance { symbol } = &shape.geometry {
                if !self.symbols.contains_key(symbol) {
                    return Err(format!("Unknown symbol '{symbol}'").into());
                }
            }
            shape.validate_geometry()?;
        }
        self.validate_symbols()?;
        self.validate_links()
    }
}
impl Shape {
    fn validate_geometry(&self) -> Result<()> {
        let shape = self;
        shape.fill.validate()?;
        shape.stroke.validate()?;
        shape.transform.validate()?;
        if shape.stroke_width < 0.0 {
            return Err("Negative stroke width".into());
        }
        match &shape.geometry {
            Geometry::Rect { width, height, .. } if *width <= 0.0 || *height <= 0.0 => {
                return Err("Rectangle dimensions must be positive".into());
            }
            Geometry::Ellipse { rx, ry, .. } if *rx <= 0.0 || *ry <= 0.0 => {
                return Err("Ellipse radii must be positive".into());
            }
            Geometry::Path { d }
                if !d.trim_start().starts_with(['M', 'm'])
                    || !d.bytes().all(|c| {
                        c.is_ascii_digit()
                            || b"MmLlHhVvCcSsQqTtAaZzEe+-,.".contains(&c)
                            || c.is_ascii_whitespace()
                    }) =>
            {
                return Err("Expected SVG path data starting with moveto".into());
            }
            _ => {}
        }
        Ok(())
    }
}
impl Document {
    pub fn svg(&self) -> String {
        self.render_svg(false)
    }

    pub fn viewer_svg(&self) -> String {
        self.render_svg(true)
    }

    fn render_svg(&self, viewer: bool) -> String {
        let mut svg = self.svg_header();
        if self.layers.iter().any(|layer| !layer.effects.is_empty()) {
            write!(
                svg,
                r#"<defs><clipPath id="artboard"><rect width="{}" height="{}"/></clipPath></defs>"#,
                self.width, self.height
            )
            .unwrap();
        }
        for (index, layer) in self.layers.iter().enumerate() {
            if !viewer && !layer.visible {
                continue;
            }

            write!(
                svg,
                r#"<g opacity="{}" style="mix-blend-mode:{}""#,
                layer.opacity,
                layer.blend_mode.css()
            )
            .unwrap();
            if viewer {
                write!(svg, r#" data-layer-index="{index}""#).unwrap();
                if !layer.visible {
                    svg.push_str(r#" display="none""#);
                }
            }
            svg.push('>');
            let name = layer
                .name
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            write!(svg, "<title>{name}</title>").unwrap();
            if layer.effects.is_empty() {
                self.write_shapes(index, &mut svg);
            } else {
                write!(svg,r#"<defs><filter id="fx-{index}" filterUnits="userSpaceOnUse" x="0" y="0" width="{}" height="{}" color-interpolation-filters="sRGB">"#,self.width,self.height).unwrap();
                let mut input = String::from("SourceGraphic");
                for (n, effect) in layer.effects.iter().enumerate() {
                    let output = format!("stage-{n}");
                    match effect {
                        Effect::Blur {radius} => write!(svg,r#"<feGaussianBlur in="{input}" stdDeviation="{radius}" result="{output}"/>"#).unwrap(),
                        Effect::DropShadow {radius,dx,dy,color} => {
                            write!(svg,r#"<feGaussianBlur in="{input}" stdDeviation="{radius}"/><feOffset dx="{dx}" dy="{dy}" result="offset"/>"#).unwrap();
                            write!(svg,r#"<feFlood flood-color="{color}"/><feComposite in2="offset" operator="in"/><feMerge result="{output}"><feMergeNode/><feMergeNode in="{input}"/></feMerge>"#).unwrap();
                        }
                    }
                    input = output;
                }
                write!(
                    svg,
                    r#"</filter></defs><g filter="url(#fx-{index})"><g clip-path="url(#artboard)">"#
                )
                .unwrap();
                self.write_shapes(index, &mut svg);
                svg.push_str("</g></g>");
            }
            svg.push_str("</g>");
        }
        svg.push_str("</svg>");
        svg
    }
    pub fn svg_header(&self) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="0 0 {} {}">"#,
            self.width, self.height, self.width, self.height
        )
    }
}
impl Geometry {
    pub fn svg_tag(&self) -> String {
        match self {
            Geometry::Rect {
                x,
                y,
                width,
                height,
            } => format!(r#"rect x="{x}" y="{y}" width="{width}" height="{height}""#),
            Geometry::Ellipse { cx, cy, rx, ry } => {
                format!(r#"ellipse cx="{cx}" cy="{cy}" rx="{rx}" ry="{ry}""#)
            }
            Geometry::Instance { .. } => unreachable!("instances render their symbol parts"),
            Geometry::Path { d } => format!(r#"path d="{d}""#),
        }
    }
}
impl Shape {
    pub fn geometry_tag(&self) -> String {
        let mut tag = self.geometry.svg_tag();
        if !self.transform.identity() {
            write!(tag, r#" transform="{}""#, self.transform.svg()).unwrap();
        }
        tag
    }
}
impl Document {
    pub fn write_shapes(&self, layer_index: usize, svg: &mut String) {
        for (index, shape) in self.layers[layer_index].shapes.iter().enumerate() {
            let prefix = format!("s-{layer_index}-{index}");
            let mut source = shape.clip.as_deref();
            let mut depth = 0;
            while let Some(id) = source {
                let mask = self.shape(id).expect("validated clip reference");
                let key = format!("clip-{prefix}-{depth}");
                write!(
                    svg,
                    r#"<defs><clipPath id="{key}" clipPathUnits="userSpaceOnUse">"#
                )
                .unwrap();
                for part in self.parts(mask) {
                    write!(svg, "<{}/>", part.geometry_tag()).unwrap();
                }
                write!(svg, r#"</clipPath></defs><g clip-path="url(#{key})">"#).unwrap();
                source = mask.clip.as_deref();
                depth += 1;
            }
            for (i, part) in self.parts(shape).enumerate() {
                part.write_svg(svg, &format!("{prefix}-{i}"));
            }
            for _ in 0..depth {
                svg.push_str("</g>");
            }
        }
    }
}
impl Shape {
    pub fn write_svg(&self, svg: &mut String, prefix: &str) {
        let fill = self.fill.svg(svg, &format!("fill-{prefix}"));
        let stroke = self.stroke.svg(svg, &format!("stroke-{prefix}"));
        write!(
            svg,
            r#"<{} fill="{fill}" stroke="{stroke}" stroke-width="{}"/>"#,
            self.geometry_tag(),
            self.stroke_width
        )
        .unwrap();
    }
}

pub mod viewer_context;
