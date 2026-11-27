use crate::{Geometry, Result};
use clipper2_rust::{PathD, PointD};
use std::f64::consts::{PI, TAU};

pub struct Contour {
    pub points: PathD,
    pub closed: bool,
}
fn point(x: f64, y: f64) -> PointD {
    PointD::new(x, y)
}
fn mid(a: PointD, b: PointD) -> PointD {
    point((a.x + b.x) * 0.5, (a.y + b.y) * 0.5)
}
fn reflected(control: Option<PointD>, at: PointD) -> PointD {
    control.map_or(at, |p| point(2. * at.x - p.x, 2. * at.y - p.y))
}
fn distance(p: PointD, a: PointD, b: PointD) -> f64 {
    let (x, y) = (b.x - a.x, b.y - a.y);
    let length = x * x + y * y;
    let t = if length == 0. {
        0.
    } else {
        (((p.x - a.x) * x + (p.y - a.y) * y) / length).clamp(0., 1.)
    };
    (p.x - a.x - x * t).hypot(p.y - a.y - y * t)
}
fn cubic(
    out: &mut PathD,
    a: PointD,
    b: PointD,
    c: PointD,
    d: PointD,
    tolerance: f64,
    depth: u32,
) -> Result<()> {
    if distance(b, a, d).max(distance(c, a, d)) <= tolerance {
        out.push(d);
        return Ok(());
    }
    if depth >= 24 || out.len() > 1_000_000 {
        return Err("Curve exceeds geometry precision budget".into());
    }
    let (ab, bc, cd) = (mid(a, b), mid(b, c), mid(c, d));
    let (left, right) = (mid(ab, bc), mid(bc, cd));
    let center = mid(left, right);
    cubic(out, a, ab, left, center, tolerance, depth + 1)?;
    cubic(out, center, right, cd, d, tolerance, depth + 1)
}

fn steps(radius: f64, angle: f64, tolerance: f64) -> Result<usize> {
    let step = (2. * (1. - (tolerance / radius).min(1.)).acos()).min(PI / 2.);
    let count = (angle.abs() / step).ceil().max(1.);
    if !count.is_finite() || count > 1_000_000. {
        return Err("Arc exceeds geometry precision budget".into());
    }
    Ok(count as usize)
}
struct Arc {
    rx: f64,
    ry: f64,
    rotation: f64,
    large: bool,
    sweep: bool,
}
impl Arc {
    fn flatten(&self, out: &mut PathD, start: PointD, end: PointD, tolerance: f64) -> Result<()> {
        if start == end {
            return Ok(());
        }
        let (mut rx, mut ry) = (self.rx.abs(), self.ry.abs());
        if rx == 0. || ry == 0. {
            out.push(end);
            return Ok(());
        }
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let (dx, dy) = ((start.x - end.x) / 2., (start.y - end.y) / 2.);
        let (mut u, mut v) = ((cos * dx + sin * dy) / rx, (-sin * dx + cos * dy) / ry);
        let r = u.hypot(v);
        if r > 1. {
            rx *= r;
            ry *= r;
            u /= r;
            v /= r;
        }
        let norm = u * u + v * v;
        let sign = if self.large == self.sweep { -1. } else { 1. };
        let k = sign * ((1. - norm).max(0.) / norm).sqrt();
        let (cx, cy) = (k * v, -k * u);
        let center = mid(start, end);
        let origin = point(
            center.x + cos * rx * cx - sin * ry * cy,
            center.y + sin * rx * cx + cos * ry * cy,
        );
        let first = (v - cy).atan2(u - cx);
        let mut angle = ((-v - cy).atan2(-u - cx) - first).rem_euclid(TAU);
        if !self.sweep {
            angle -= TAU;
        }
        let count = steps(rx.max(ry), angle, tolerance)?;
        for i in 1..count {
            let (s, c) = (first + angle * i as f64 / count as f64).sin_cos();
            out.push(point(
                origin.x + cos * rx * c - sin * ry * s,
                origin.y + sin * rx * c + cos * ry * s,
            ));
        }
        out.push(end);
        Ok(())
    }
}

struct Scanner<'a> {
    input: &'a [u8],
}
impl Scanner<'_> {
    fn peek(&mut self) -> Option<u8> {
        while self
            .input
            .first()
            .is_some_and(|c| c.is_ascii_whitespace() || *c == b',')
        {
            self.input = &self.input[1..];
        }
        self.input.first().copied()
    }
    fn flag(&mut self) -> Result<bool> {
        let flag = match self.peek() {
            Some(b'0') => false,
            Some(b'1') => true,
            _ => return Err("Expected SVG arc flag".into()),
        };
        self.input = &self.input[1..];
        Ok(flag)
    }
    fn number(&mut self) -> Result<f64> {
        self.peek();
        let bytes = self.input;
        let mut i = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if bytes.get(i) == Some(&b'.') {
            i += 1;
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        if matches!(bytes.get(i), Some(b'e' | b'E')) {
            i += 1;
            if matches!(bytes.get(i), Some(b'+' | b'-')) {
                i += 1;
            }
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        let value: f64 = std::str::from_utf8(&bytes[..i])?.parse()?;
        if !value.is_finite() {
            return Err("Nonfinite path coordinate".into());
        }
        self.input = &bytes[i..];
        Ok(value)
    }
    fn pair(&mut self, origin: PointD) -> Result<PointD> {
        Ok(point(self.number()? + origin.x, self.number()? + origin.y))
    }
}

fn parse(d: &str, tolerance: f64) -> Result<Vec<Contour>> {
    let mut scan = Scanner {
        input: d.as_bytes(),
    };
    let mut contours = Vec::new();
    let mut points = Vec::new();
    let zero = point(0., 0.);
    let mut at = zero;
    let mut command = b'M';
    let (mut cubic_control, mut quad_control) = (None, None);
    while let Some(byte) = scan.peek() {
        if byte.is_ascii_alphabetic() {
            command = byte;
            scan.input = &scan.input[1..];
        }
        let origin = if command.is_ascii_lowercase() {
            at
        } else {
            zero
        };
        let op = command.to_ascii_uppercase();
        if points.is_empty() && op != b'M' {
            points.push(at);
        }
        let (mut next_cubic, mut next_quad) = (None, None);
        match op {
            b'M' => {
                if !points.is_empty() {
                    contours.push(Contour {
                        points: std::mem::take(&mut points),
                        closed: false,
                    });
                }
                at = scan.pair(origin)?;
                points.push(at);
                command = if command == b'm' { b'l' } else { b'L' };
            }
            b'L' | b'H' | b'V' => {
                at = match op {
                    b'H' => point(origin.x + scan.number()?, at.y),
                    b'V' => point(at.x, origin.y + scan.number()?),
                    _ => scan.pair(origin)?,
                };
                points.push(at);
            }
            b'C' | b'S' => {
                let b = if op == b'C' {
                    scan.pair(origin)?
                } else {
                    reflected(cubic_control, at)
                };
                let c = scan.pair(origin)?;
                let end = scan.pair(origin)?;
                cubic(&mut points, at, b, c, end, tolerance, 0)?;
                at = end;
                next_cubic = Some(c);
            }
            b'Q' | b'T' => {
                let q = if op == b'Q' {
                    scan.pair(origin)?
                } else {
                    reflected(quad_control, at)
                };
                let end = scan.pair(origin)?;
                let b = point((at.x + 2. * q.x) / 3., (at.y + 2. * q.y) / 3.);
                let c = point((end.x + 2. * q.x) / 3., (end.y + 2. * q.y) / 3.);
                cubic(&mut points, at, b, c, end, tolerance, 0)?;
                at = end;
                next_quad = Some(q);
            }
            b'A' => {
                let arc = Arc {
                    rx: scan.number()?,
                    ry: scan.number()?,
                    rotation: scan.number()?,
                    large: scan.flag()?,
                    sweep: scan.flag()?,
                };
                let end = scan.pair(origin)?;
                arc.flatten(&mut points, at, end, tolerance)?;
                at = end;
            }
            b'Z' => {
                at = points[0];
                contours.push(Contour {
                    points: std::mem::take(&mut points),
                    closed: true,
                });
                command = 0;
            }
            _ => return Err("Invalid or missing SVG path command".into()),
        }
        cubic_control = next_cubic;
        quad_control = next_quad;
    }
    if !points.is_empty() {
        contours.push(Contour {
            points,
            closed: false,
        });
    }
    Ok(contours)
}

pub fn flatten(geometry: &Geometry, tolerance: f64) -> Result<Vec<Contour>> {
    let points = match geometry {
        Geometry::Rect {
            x,
            y,
            width,
            height,
        } => vec![
            point(*x, *y),
            point(x + width, *y),
            point(x + width, y + height),
            point(*x, y + height),
        ],
        Geometry::Ellipse { cx, cy, rx, ry } => {
            let count = steps(rx.max(*ry), TAU, tolerance)?.div_ceil(4) * 4;
            (0..count)
                .map(|i| {
                    let (s, c) = (TAU * i as f64 / count as f64).sin_cos();
                    point(cx + rx * c, cy + ry * s)
                })
                .collect()
        }
        Geometry::Instance { .. } => return Err("Resolve instance parts before flattening".into()),
        Geometry::Path { d } => return parse(d, tolerance),
    };
    Ok(vec![Contour {
        points,
        closed: true,
    }])
}
