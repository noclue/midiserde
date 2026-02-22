//! Attribute parsing for #[mini(...)] attributes.

use proc_macro2::Ident;
use syn::{Attribute, Field, LitStr, Result, Variant};

/// Parsed field-level attributes.
#[derive(Default)]
pub struct FieldAttrs {
    pub rename: Option<String>,
    pub default: bool,
    pub with: Option<String>,
}

/// Find #[mini(...)] attributes on a field.
fn parse_field_attrs(attrs: &[Attribute]) -> Result<FieldAttrs> {
    let mut result = FieldAttrs::default();

    for attr in attrs {
        if !attr.path().is_ident("mini") {
            continue;
        }

        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename") {
                let s: LitStr = meta.value()?.parse()?;
                if result.rename.is_some() {
                    return Err(meta.error("duplicate rename attribute"));
                }
                result.rename = Some(s.value());
                Ok(())
            } else if meta.path.is_ident("default") {
                result.default = true;
                Ok(())
            } else if meta.path.is_ident("with") {
                let s: LitStr = meta.value()?.parse()?;
                if result.with.is_some() {
                    return Err(meta.error("duplicate with attribute"));
                }
                result.with = Some(s.value());
                Ok(())
            } else {
                Err(meta.error("unsupported attribute; expected rename, default, or with"))
            }
        })?;
    }

    Ok(result)
}

/// Determine the JSON key and attributes for a field.
pub fn name_of_field(field: &Field) -> Result<FieldAttrs> {
    let mut attrs = parse_field_attrs(&field.attrs)?;
    if attrs.rename.is_none() {
        attrs.rename = Some(unraw(field.ident.as_ref().unwrap()));
    }
    Ok(attrs)
}

fn parse_variant_attrs(attrs: &[Attribute]) -> Result<Option<String>> {
    let mut rename = None;

    for attr in attrs {
        if !attr.path().is_ident("mini") {
            continue;
        }

        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename") {
                let s: LitStr = meta.value()?.parse()?;
                if rename.is_some() {
                    return Err(meta.error("duplicate rename attribute"));
                }
                rename = Some(s.value());
                Ok(())
            } else {
                Err(meta.error("unsupported attribute on variant; expected rename"))
            }
        })?;
    }

    Ok(rename)
}

/// Determine the JSON string for a variant, respecting #[mini(rename = "...")].
pub fn name_of_variant(var: &Variant) -> Result<String> {
    let rename = parse_variant_attrs(&var.attrs)?;
    Ok(rename.unwrap_or_else(|| unraw(&var.ident)))
}

fn unraw(ident: &Ident) -> String {
    ident.to_string().trim_start_matches("r#").to_owned()
}
