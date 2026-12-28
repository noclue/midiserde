//! Generation diagnostics. Codes are stable; wording is not.

use crate::Direction;
use std::fmt;

/// Where a descriptor came from. The location is opaque text, not a file read.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Origin {
    pub source: String,
    pub location: String,
}

impl Origin {
    pub fn new(source: impl Into<String>, location: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            location: location.into(),
        }
    }
}

/// A name plus the origin to print, if the caller supplied one.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Site {
    pub name: String,
    pub origin: Option<Origin>,
}

/// One problem found while checking a model.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Diagnostic {
    pub code: &'static str,
    pub model: String,
    pub direction: Direction,
    pub primary: Site,
    pub related: Option<Site>,
    pub message: String,
}

/// Every problem from one `build` call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostics {
    items: Vec<Diagnostic>,
}

impl Diagnostics {
    pub(crate) fn from_items(mut items: Vec<Ranked>) -> Self {
        items.sort_by(|a, b| (a.phase, a.index, a.diag.code).cmp(&(b.phase, b.index, b.diag.code)));
        Self {
            items: items.into_iter().map(|item| item.diag).collect(),
        }
    }

    pub(crate) fn one(diag: Diagnostic) -> Self {
        Self { items: vec![diag] }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Diagnostic> {
        self.items.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

pub(crate) struct Ranked {
    pub phase: u8,
    pub index: usize,
    pub diag: Diagnostic,
}

pub(crate) const MODEL: u8 = 0;
pub(crate) const ENTRY: u8 = 1;
pub(crate) const CATCH: u8 = 2;

impl fmt::Display for Diagnostics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, diag) in self.items.iter().enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            write!(f, "{diag}")?;
        }
        Ok(())
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}: {}", self.code, self.message)?;
        write_site(f, &self.primary)?;
        if let Some(related) = &self.related {
            write_site(f, related)?;
        }
        Ok(())
    }
}

fn write_site(f: &mut fmt::Formatter<'_>, site: &Site) -> fmt::Result {
    match &site.origin {
        Some(origin) => writeln!(f, "  {}:{} {}", origin.source, origin.location, site.name),
        None => writeln!(f, "  {}", site.name),
    }
}

impl std::error::Error for Diagnostics {}

pub(crate) fn site(name: impl Into<String>, origin: Option<Origin>) -> Site {
    Site {
        name: name.into(),
        origin,
    }
}
