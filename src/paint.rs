use crate::Result;
use serde::{Deserialize, Serialize};
use std::fmt::Write;

#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Paint {
    Solid(String),
    Gradient(Gradient),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Gradient {
    Linear {
        from: [f64; 2],
        to: [f64; 2],
        stops: Vec<Stop>,
    },
    Radial {
        center: [f64; 2],
        radius: f64,
        stops: Vec<Stop>,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stop {
    pub offset: f64,
    pub color: String,
    #[serde(default = "opaque")]
    pub opacity: f64,
}
fn opaque() -> f64 {
    1.0
}

fn valid_color(color: &str) -> bool {
    color
        .strip_prefix('#')
        .is_some_and(|v| matches!(v.len(), 3 | 6) && v.bytes().all(|c| c.is_ascii_hexdigit()))
}
impl From<&str> for Paint {
    fn from(s: &str) -> Self {
        Self::Solid(s.into())
    }
}
impl Paint {
    pub fn painted(&self) -> bool {
        !matches!(self,Self::Solid(s) if s=="none")
    }
    pub fn validate(&self) -> Result<()> {
        let stops = match self {
            Self::Solid(s) if s == "none" || valid_color(s) => return Ok(()),
            Self::Solid(_) => return Err("Expected none, a hex color, or a gradient".into()),
            Self::Gradient(Gradient::Linear { from, to, stops }) => {
                if from == to || !from.iter().chain(to).all(|v| v.is_finite()) {
                    return Err("Invalid linear gradient axis".into());
                }
                stops
            }
            Self::Gradient(Gradient::Radial {
                center,
                radius,
                stops,
            }) => {
                if *radius <= 0. || !radius.is_finite() || !center.iter().all(|v| v.is_finite()) {
                    return Err("Invalid radial gradient circle".into());
                }
                stops
            }
        };
        if stops.len() < 2 {
            return Err("A gradient requires at least two stops".into());
        }
        let mut previous = 0.;
        for stop in stops {
            if !(previous..=1.).contains(&stop.offset)
                || !(0.0..=1.).contains(&stop.opacity)
                || !valid_color(&stop.color)
            {
                return Err("Invalid or unordered gradient stop".into());
            }
            previous = stop.offset;
        }
        Ok(())
    }

    pub fn svg(&self, svg: &mut String, id: &str) -> String {
        let (element, attributes, stops) = match self {
            Self::Solid(s) => return s.clone(),
            Self::Gradient(Gradient::Linear {
                from: [x1, y1],
                to: [x2, y2],
                stops,
            }) => (
                "linearGradient",
                format!(r#"x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}""#),
                stops,
            ),
            Self::Gradient(Gradient::Radial {
                center: [cx, cy],
                radius,
                stops,
            }) => (
                "radialGradient",
                format!(r#"cx="{cx}" cy="{cy}" r="{radius}""#),
                stops,
            ),
        };
        write!(
            svg,
            r#"<defs><{element} id="{id}" gradientUnits="userSpaceOnUse" {attributes}>"#
        )
        .unwrap();
        for stop in stops {
            write!(
                svg,
                r#"<stop offset="{}" stop-color="{}" stop-opacity="{}"/>"#,
                stop.offset, stop.color, stop.opacity
            )
            .unwrap();
        }
        write!(svg, "</{element}></defs>").unwrap();
        format!("url(#{id})")
    }
}
