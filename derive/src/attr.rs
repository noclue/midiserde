//! Attribute parsing for #[mini(...)] attributes.

use proc_macro2::Ident;
use syn::{spanned::Spanned, Attribute, Field, LitStr, Path, Result, Type, Variant};

/// How to fill a field when it is missing during deserialization.
#[derive(Clone)]
pub enum DefaultKind {
    /// Use `Default::default()`.
    Standard,
    /// Use a custom function `fn() -> T`.
    Custom(Path),
}

/// Returns true if the type is HashMap<K, V> or BTreeMap<K, V> (flatten map types).
pub fn is_flatten_map_type(ty: &Type) -> bool {
    let path = match ty {
        Type::Path(p) => &p.path,
        _ => return false,
    };
    let seg = match path.segments.last() {
        Some(s) => s,
        None => return false,
    };
    let name = seg.ident.to_string();
    (name == "HashMap" || name == "BTreeMap")
        && matches!(seg.arguments, syn::PathArguments::AngleBracketed(_))
}

/// Validate flatten field: must be struct or map.
/// Struct requires flatten_fields only when followed by another flattened field (e.g. HashMap).
/// When the struct is the last flatten, all remaining keys are delegated to it.
/// Rejects rename, default, with on flatten fields (not implemented).
pub fn validate_flatten_field(
    attrs: &FieldAttrs,
    ty: &Type,
    field_span: proc_macro2::Span,
    is_last_flatten: bool,
) -> Result<()> {
    if !attrs.flatten {
        return Ok(());
    }
    if attrs.rename_explicit {
        return Err(syn::Error::new(
            field_span,
            "#[mini(rename)] cannot be used with #[mini(flatten)]; apply rename to the inner struct's fields instead",
        ));
    }
    if attrs.default.is_some() {
        return Err(syn::Error::new(
            field_span,
            "#[mini(default)] cannot be used with #[mini(flatten)]",
        ));
    }
    if attrs.with.is_some() {
        return Err(syn::Error::new(
            field_span,
            "#[mini(with)] cannot be used with #[mini(flatten)]",
        ));
    }
    if attrs.skip_serializing || attrs.skip_deserializing {
        return Err(syn::Error::new(
            field_span,
            "#[mini(skip)] / #[mini(skip_serializing)] / #[mini(skip_deserializing)] cannot be used with #[mini(flatten)]",
        ));
    }
    if is_flatten_map_type(ty) {
        return Ok(());
    }
    if attrs.flatten_fields.is_some() {
        return Ok(());
    }
    if is_last_flatten {
        return Ok(());
    }
    Err(syn::Error::new(
        field_span,
        "#[mini(flatten)] on a struct followed by another flattened field requires field names; use #[mini(flatten = \"a, b, c\")]",
    ))
}

/// Parsed field-level attributes.
#[derive(Default)]
pub struct FieldAttrs {
    pub rename: Option<String>,
    /// True if user explicitly wrote #[mini(rename = "...")] (used to reject rename+flatten).
    pub rename_explicit: bool,
    /// `Some(kind)` when #[mini(default)] or #[mini(default = "path")] is present.
    pub default: Option<DefaultKind>,
    pub with: Option<String>,
    /// True if #[mini(flatten)] is present.
    pub flatten: bool,
    /// For struct flatten: field names to consume, e.g. ["limit", "offset", "total"].
    /// Required when flatten type is not HashMap/BTreeMap (cannot infer fields).
    pub flatten_fields: Option<Vec<String>>,
    pub skip_serializing: bool,
    pub skip_deserializing: bool,
    pub skip_serializing_if: Option<syn::Path>,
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
                result.rename_explicit = true;
                Ok(())
            } else if meta.path.is_ident("default") {
                if result.default.is_some() {
                    return Err(meta.error("duplicate default attribute"));
                }
                result.default = Some(if let Ok(value) = meta.value() {
                    let s: LitStr = value.parse()?;
                    DefaultKind::Custom(syn::parse_str(&s.value())?)
                } else {
                    DefaultKind::Standard
                });
                Ok(())
            } else if meta.path.is_ident("with") {
                let s: LitStr = meta.value()?.parse()?;
                if result.with.is_some() {
                    return Err(meta.error("duplicate with attribute"));
                }
                result.with = Some(s.value());
                Ok(())
            } else if meta.path.is_ident("flatten") {
                if result.flatten {
                    return Err(meta.error("duplicate flatten attribute"));
                }
                result.flatten = true;
                if let Ok(s) = meta.value().and_then(|v| v.parse::<LitStr>()) {
                    let fields: Vec<String> = s
                        .value()
                        .split(',')
                        .map(|f| f.trim().to_owned())
                        .filter(|f| !f.is_empty())
                        .collect();
                    if fields.is_empty() {
                        return Err(meta.error("flatten field list must not be empty"));
                    }
                    result.flatten_fields = Some(fields);
                }
                Ok(())
            } else if meta.path.is_ident("skip") {
                result.skip_serializing = true;
                result.skip_deserializing = true;
                Ok(())
            } else if meta.path.is_ident("skip_serializing") {
                result.skip_serializing = true;
                Ok(())
            } else if meta.path.is_ident("skip_deserializing") {
                result.skip_deserializing = true;
                Ok(())
            } else if meta.path.is_ident("skip_serializing_if") {
                let s: LitStr = meta.value()?.parse()?;
                if result.skip_serializing_if.is_some() {
                    return Err(meta.error("duplicate skip_serializing_if attribute"));
                }
                result.skip_serializing_if = Some(syn::parse_str(&s.value())?);
                Ok(())
            } else {
                Err(meta.error(
                    "unsupported attribute; expected rename, default, default = \"path\", with, flatten, skip, skip_serializing, skip_deserializing, or skip_serializing_if",
                ))
            }
        })?;
    }

    Ok(result)
}

/// Validate skip field: cannot combine skip with with; skip_serializing_if with skip_serializing.
pub fn validate_skip_field(attrs: &FieldAttrs, field_span: proc_macro2::Span) -> Result<()> {
    if attrs.skip_serializing && attrs.skip_serializing_if.is_some() {
        return Err(syn::Error::new(
            field_span,
            "#[mini(skip_serializing_if)] cannot be used with #[mini(skip_serializing)] or #[mini(skip)]",
        ));
    }
    if attrs.with.is_none() {
        return Ok(());
    }
    if attrs.skip_serializing {
        return Err(syn::Error::new(
            field_span,
            "#[mini(skip_serializing)] or #[mini(skip)] cannot be used with #[mini(with)]",
        ));
    }
    if attrs.skip_deserializing {
        return Err(syn::Error::new(
            field_span,
            "#[mini(skip_deserializing)] or #[mini(skip)] cannot be used with #[mini(with)]",
        ));
    }
    Ok(())
}

/// Determine the JSON key and attributes for a field.
pub fn name_of_field(field: &Field) -> Result<FieldAttrs> {
    let mut attrs = parse_field_attrs(&field.attrs)?;
    if attrs.rename.is_none() {
        attrs.rename = Some(unraw(field.ident.as_ref().unwrap()));
    }
    validate_skip_field(&attrs, field.ty.span())?;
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
