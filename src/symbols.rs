use crate::{Document, Geometry, Paint, Result, Shape};
use std::{borrow::Cow, collections::HashSet};

fn validate_definition(id: &str, parts: &[Shape]) -> Result<()> {
    if id.trim().is_empty() || parts.is_empty() {
        return Err("Symbols require a name and at least one part".into());
    }
    let mut ids = HashSet::new();
    for part in parts {
        if part.id.trim().is_empty() || !ids.insert(&part.id) {
            return Err("Symbol parts require unique, nonempty local IDs".into());
        }
        if part.group.is_some()
            || part.clip.is_some()
            || matches!(part.geometry, Geometry::Instance { .. })
        {
            return Err("Symbol parts must be standalone primitive shapes".into());
        }
        part.validate_geometry()?;
    }
    Ok(())
}

impl Document {
    pub(crate) fn validate_symbols(&self) -> Result<()> {
        for (id, parts) in &self.symbols {
            validate_definition(id, parts)?;
        }
        Ok(())
    }

    pub fn define_symbol(&mut self, id: String, parts: Vec<Shape>) -> Result<()> {
        validate_definition(&id, &parts)?;
        self.symbols.insert(id, parts);
        self.version = self.version.max(4);
        Ok(())
    }

    pub fn set_symbol_fill(&mut self, symbol: &str, part: &str, fill: Paint) -> Result<()> {
        fill.validate()?;
        let parts = self.symbols.get_mut(symbol).ok_or("Unknown symbol")?;
        let shape = parts
            .iter_mut()
            .find(|s| s.id == part)
            .ok_or("Unknown symbol part")?;
        shape.fill = fill;
        Ok(())
    }

    pub fn remove_symbol(&mut self, id: &str) -> Result<()> {
        if self
            .layers
            .iter()
            .flat_map(|l| &l.shapes)
            .any(|s| matches!(&s.geometry, Geometry::Instance {symbol} if symbol == id))
        {
            return Err("Remove instances before deleting their symbol".into());
        }
        self.symbols.remove(id).ok_or("Unknown symbol")?;
        Ok(())
    }

    pub(crate) fn parts<'a>(&'a self, shape: &'a Shape) -> impl Iterator<Item = Cow<'a, Shape>> {
        let definition = match &shape.geometry {
            Geometry::Instance { symbol } => Some(&self.symbols[symbol]),
            _ => None,
        };
        let primitive = definition.is_none().then_some(Cow::Borrowed(shape));
        primitive
            .into_iter()
            .chain(definition.into_iter().flatten().map(move |part| {
                let mut positioned = part.clone();
                positioned.transform = shape.transform.compose(part.transform);
                Cow::Owned(positioned)
            }))
    }
}
