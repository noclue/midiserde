//! Attribute parsing for #[mini(...)] attributes.

use proc_macro2::{Ident, Span, TokenStream};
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

/// Validate a flatten field for the Deserialize derive.
///
/// Rejects rename, default, with, and skip on flatten fields, which are not
/// implemented. Any type implementing `FlattenDeserialize` may be flattened;
/// the inner struct's own `accepts_key` routes its keys.
pub fn validate_flatten_field(attrs: &FieldAttrs, field_span: Span) -> Result<()> {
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
    Ok(())
}

/// Parsed field-level attributes.
#[derive(Default)]
pub struct FieldAttrs {
    pub rename: Option<String>,
    /// True if user explicitly wrote #[mini(rename = "...")] (used to reject rename+flatten).
    pub rename_explicit: bool,
    /// `Some(kind)` when #[mini(default)] or #[mini(default = "path")] is present.
    pub default: Option<DefaultKind>,
    /// The `with = "path"` literal. Its span points diagnostics at the attribute.
    pub with: Option<LitStr>,
    /// True if #[mini(flatten)] is present.
    pub flatten: bool,
    /// For struct flatten: field names to consume, e.g. ["limit", "offset", "total"].
    /// Required when flatten type is not HashMap/BTreeMap (cannot infer fields).
    pub flatten_fields: Option<Vec<String>>,
    pub skip_serializing: bool,
    pub skip_deserializing: bool,
    pub skip_serializing_if: Option<syn::Path>,
}

/// `#[mini(stream)]` on a struct opts into `SendSerialize` and `SendFlatten`.
///
/// Other container attributes are ignored. Field attributes are parsed
/// separately, so a `#[mini(rename)]` on a field is not seen here.
pub fn stream_requested(attrs: &[Attribute]) -> Result<bool> {
    let mut stream = false;
    for attr in attrs {
        if !attr.path().is_ident("mini") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if !meta.path.is_ident("stream") {
                return Ok(());
            }
            if stream {
                return Err(meta.error("duplicate stream attribute"));
            }
            if meta.input.peek(syn::Token![=]) {
                return Err(meta.error("#[mini(stream)] takes no value"));
            }
            stream = true;
            Ok(())
        })?;
    }
    Ok(stream)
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
                result.with = Some(s);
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

/// Makes a deprecated `midiserde::with::*` adapter warn where it is used.
///
/// The derive output is wrapped in `#[allow(deprecated)]`, like miniserde's,
/// which also hides deprecation of the adapter a field names. This returns a
/// separate item that names each such adapter's `begin` outside that allow,
/// so the warning points at the `with = "..."` literal.
///
/// Lint attributes that mention `deprecated` are copied from the container
/// onto the probe item, and from each field onto its probe statement, so
/// `#[allow(deprecated)]` on the struct or the field silences the warning as
/// it would for any other item. `#[expect(...)]` is copied as `#[allow(...)]`:
/// an expectation on the copy would be reported separately from the user's.
///
/// Both derives emit the same statement (`begin`) at the same span, so a
/// struct deriving both gets one warning per field, not two.
///
/// Only paths written as `midiserde::with::...` are checked: a proc macro
/// cannot resolve imports or crate renames, and only midiserde's adapters are
/// known to be non-generic, so naming `begin` without type arguments compiles.
pub fn with_deprecation_check<'a>(
    container_attrs: &[Attribute],
    fields: impl IntoIterator<Item = (&'a Path, &'a [Attribute])>,
) -> proc_macro2::TokenStream {
    let checks: Vec<_> = fields
        .into_iter()
        .filter(|(path, _)| {
            let mut segments = path.segments.iter().map(|s| s.ident.to_string());
            segments.next().as_deref() == Some("midiserde")
                && segments.next().as_deref() == Some("with")
        })
        .map(|(path, attrs)| {
            let lints = deprecation_lints(attrs);
            let begin = Ident::new("begin", path.span());
            quote::quote! {
                #(#lints)*
                let _ = #path::#begin;
            }
        })
        .collect();
    if checks.is_empty() {
        return proc_macro2::TokenStream::new();
    }
    let lints = deprecation_lints(container_attrs);
    quote::quote! {
        #(#lints)*
        const _: () = {
            #(#checks)*
        };
    }
}

/// Lint-level attributes (`allow`, `expect`, `warn`, `deny`, `forbid`) that
/// name `deprecated` or the `warnings` group, with `expect` turned into `allow`.
fn deprecation_lints(attrs: &[Attribute]) -> Vec<Attribute> {
    const LEVELS: [&str; 5] = ["allow", "expect", "warn", "deny", "forbid"];
    attrs
        .iter()
        .filter(|attr| LEVELS.iter().any(|level| attr.path().is_ident(level)))
        .filter(|attr| {
            let mut names_deprecated = false;
            // A lint list that does not parse is left to rustc to report on
            // the original attribute.
            let _ = attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("deprecated") || meta.path.is_ident("warnings") {
                    names_deprecated = true;
                }
                // Skip a `reason = "..."` value.
                if meta.input.peek(syn::Token![=]) {
                    let _: syn::Expr = meta.value()?.parse()?;
                }
                Ok(())
            });
            names_deprecated
        })
        .map(|attr| {
            let mut attr = attr.clone();
            if attr.path().is_ident("expect") {
                if let syn::Meta::List(list) = &mut attr.meta {
                    list.path = Ident::new("allow", list.path.span()).into();
                }
            }
            attr
        })
        .collect()
}

/// A compile-time warning at `span`.
///
/// Stable proc macros cannot emit warnings, so this references a
/// `#[deprecated]` item whose note is `message`; rustc reports it as a
/// `deprecated` warning at `span`. Both derives emit the same tokens for the
/// same problem, and rustc prints identical diagnostics once.
///
/// Like `with_deprecation_check`, it copies `deprecated` lint attributes from
/// the container and the field, so `#[allow(deprecated)]` on either silences
/// it under `#![deny(deprecated)]`.
///
/// Used for mistakes that should be errors but compiled in released
/// versions, so rejecting them would break builds.
pub fn warning(
    container_attrs: &[Attribute],
    field_attrs: &[Attribute],
    span: Span,
    message: &str,
) -> TokenStream {
    let container_lints = deprecation_lints(container_attrs);
    let field_lints = deprecation_lints(field_attrs);
    let item = Ident::new("midiserde_attribute_warning", span);
    quote::quote_spanned! {span=>
        #(#container_lints)*
        const _: () = {
            #[deprecated(note = #message)]
            #[allow(non_camel_case_types)]
            struct midiserde_attribute_warning;
            #(#field_lints)*
            let _ = #item;
        };
    }
}

/// Warns about fields that would write or read the same JSON key.
///
/// `fields` holds each field's JSON key, the span to report, and its
/// attributes, for the fields this derive writes (Serialize) or reads
/// (Deserialize). The warning is at the later field. Keys inside a flattened
/// struct are not visible to the derive, so they are not checked.
pub fn duplicate_key_warnings<'a>(
    container_attrs: &[Attribute],
    fields: impl IntoIterator<Item = (&'a str, Span, &'a [Attribute])>,
) -> Vec<TokenStream> {
    let mut seen = std::collections::HashSet::new();
    fields
        .into_iter()
        .filter(|(key, _, _)| !seen.insert(*key))
        .map(|(key, span, field_attrs)| {
            warning(
                container_attrs,
                field_attrs,
                span,
                &format!(
                    "another field already uses the JSON key `{key}`: serialization writes the key twice, and deserialization never fills this field; rename one of them. This will be an error in a future release"
                ),
            )
        })
        .collect()
}
