//! Parse the Rust fragments the builder accepts.

use midi_codegen_core::rust_identity;
use syn::{Expr, GenericArgument, Lit, PathArguments, Type, TypePath};

pub(crate) fn parse_ident(name: &str) -> Option<syn::Ident> {
    let ident = syn::parse_str::<syn::Ident>(name).ok()?;
    if !name_ok(&ident) {
        return None;
    }
    Some(ident)
}

pub(crate) fn name_ok(ident: &syn::Ident) -> bool {
    let identity = identity(ident);
    !matches!(identity.as_str(), "_" | "self" | "Self" | "super" | "crate")
}

/// Default JSON key: strip a raw prefix and keep the source spelling.
pub(crate) fn spelling(ident: &syn::Ident) -> String {
    ident.to_string().trim_start_matches("r#").to_owned()
}

/// Rust identity with a raw prefix removed and Unicode NFC applied.
pub(crate) fn identity(ident: &syn::Ident) -> String {
    rust_identity(&ident.to_string())
}

pub(crate) fn parse_field_type(src: &str) -> Option<Type> {
    let ty = syn::parse_str::<Type>(src).ok()?;
    type_ok(&ty).then(|| strip_type(ty))
}

fn type_ok(ty: &Type) -> bool {
    match ty {
        Type::Path(path) => path.attrs.is_empty() && path_type_ok(path),
        Type::Tuple(tuple) => tuple.attrs.is_empty() && tuple.elems.iter().all(type_ok),
        Type::Paren(paren) => paren.attrs.is_empty() && type_ok(&paren.elem),
        Type::Group(group) => type_ok(&group.elem),
        Type::Array(array) => {
            array.attrs.is_empty() && type_ok(&array.elem) && array_len_ok(&array.len)
        }
        _ => false,
    }
}

fn strip_type(ty: Type) -> Type {
    match ty {
        Type::Paren(paren) => strip_type(*paren.elem),
        Type::Group(group) => strip_type(*group.elem),
        Type::Path(mut path) => {
            if let Some(segment) = path.path.segments.last_mut() {
                if let PathArguments::AngleBracketed(args) = &mut segment.arguments {
                    for arg in &mut args.args {
                        if let GenericArgument::Type(inner) = arg {
                            *inner = strip_type(inner.clone());
                        }
                    }
                }
            }
            Type::Path(path)
        }
        Type::Tuple(mut tuple) => {
            for elem in &mut tuple.elems {
                *elem = strip_type(elem.clone());
            }
            Type::Tuple(tuple)
        }
        Type::Array(mut array) => {
            array.elem = Box::new(strip_type(*array.elem));
            Type::Array(array)
        }
        other => other,
    }
}

fn path_type_ok(path: &TypePath) -> bool {
    if path.qself.is_some() || !path_names_ok(&path.path) {
        return false;
    }
    let last = path.path.segments.len() - 1;
    path.path
        .segments
        .iter()
        .enumerate()
        .all(|(index, segment)| match &segment.arguments {
            PathArguments::None => true,
            PathArguments::AngleBracketed(args) if index == last => {
                !args.args.is_empty()
                    && args.args.iter().all(|arg| match arg {
                        GenericArgument::Type(ty) => type_ok(ty),
                        _ => false,
                    })
            }
            _ => false,
        })
}

/// `crate` or `self` first, then any number of `super`, then ordinary names.
/// The last segment is an ordinary name. An absolute path has no keywords.
///
/// syn rejects the other keywords, except `try`. It accepts `gen`, which is an
/// ordinary name before edition 2024.
fn path_names_ok(path: &syn::Path) -> bool {
    let count = path.segments.len();
    let mut super_ok = path.leading_colon.is_none();
    count > 0
        && path.segments.iter().enumerate().all(|(index, segment)| {
            let name = rust_identity(&segment.ident.to_string());
            let ok = match name.as_str() {
                "crate" | "self" => super_ok && index == 0 && count > 1,
                "super" => super_ok && index + 1 < count,
                "Self" | "_" => false,
                _ => segment.ident != "try",
            };
            super_ok = super_ok && matches!(name.as_str(), "self" | "super");
            ok
        })
}

fn array_len_ok(expr: &Expr) -> bool {
    match expr {
        Expr::Lit(lit) => {
            if !lit.attrs.is_empty() {
                return false;
            }
            match &lit.lit {
                Lit::Int(int) => {
                    let raw = int.to_string();
                    let digits = raw.replace('_', "");
                    int.suffix().is_empty()
                        && !digits.is_empty()
                        && digits.bytes().all(|b| b.is_ascii_digit())
                        && int.base10_parse::<usize>().is_ok()
                }
                _ => false,
            }
        }
        Expr::Group(group) => group.attrs.is_empty() && array_len_ok(&group.expr),
        _ => false,
    }
}

/// Absolute crate path: `::midiserde`, `::midi`.
pub(crate) fn parse_crate_path(src: &str) -> Option<syn::Path> {
    parse_module_path(src).filter(|path| path.leading_colon.is_some())
}

/// Adapter module path. Relative, `crate::`, `self::`, `super::`, or absolute.
pub(crate) fn parse_module_path(src: &str) -> Option<syn::Path> {
    let path = syn::parse_str::<syn::Path>(src).ok()?;
    let plain = path
        .segments
        .iter()
        .all(|segment| matches!(segment.arguments, PathArguments::None));
    (plain && path_names_ok(&path)).then_some(path)
}
