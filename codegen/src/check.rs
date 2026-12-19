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
        Type::Path(path) => path_type_ok(path),
        Type::Tuple(tuple) => tuple.elems.iter().all(type_ok),
        Type::Paren(paren) => type_ok(&paren.elem),
        Type::Group(group) => type_ok(&group.elem),
        Type::Array(array) => type_ok(&array.elem) && array_len_ok(&array.len),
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
    if path.qself.is_some() || path.path.segments.is_empty() {
        return false;
    }
    let last = path.path.segments.len() - 1;
    for (index, segment) in path.path.segments.iter().enumerate() {
        if segment.ident == "Self" {
            return false;
        }
        match &segment.arguments {
            PathArguments::None => {}
            PathArguments::AngleBracketed(args) if index == last => {
                if !args.args.iter().all(|arg| match arg {
                    GenericArgument::Type(ty) => type_ok(ty),
                    _ => false,
                }) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

fn array_len_ok(expr: &Expr) -> bool {
    match expr {
        Expr::Lit(lit) => match &lit.lit {
            Lit::Int(int) => {
                let raw = int.to_string();
                let digits = raw.replace('_', "");
                int.suffix().is_empty()
                    && !digits.is_empty()
                    && digits.bytes().all(|b| b.is_ascii_digit())
            }
            _ => false,
        },
        Expr::Group(group) => array_len_ok(&group.expr),
        _ => false,
    }
}

/// Absolute crate path: `::midiserde`, `::midi`.
pub(crate) fn parse_crate_path(src: &str) -> Option<syn::Path> {
    let path = syn::parse_str::<syn::Path>(src).ok()?;
    if path.leading_colon.is_none() || path.segments.is_empty() {
        return None;
    }
    path.segments
        .iter()
        .all(|segment| {
            let name = rust_identity(&segment.ident.to_string());
            !matches!(name.as_str(), "Self" | "self" | "super" | "crate" | "_")
                && matches!(segment.arguments, PathArguments::None)
        })
        .then_some(path)
}

/// Adapter module path. Relative, `crate::`, `self::`, `super::`, or absolute.
pub(crate) fn parse_module_path(src: &str) -> Option<syn::Path> {
    let path = syn::parse_str::<syn::Path>(src).ok()?;
    if path.segments.is_empty() {
        return None;
    }
    module_segments(&path).then_some(path)
}

fn module_segments(path: &syn::Path) -> bool {
    let mut segments = path.segments.iter();
    let Some(first) = segments.next() else {
        return false;
    };
    if !plain_segment(first) {
        return false;
    }
    let first_name = rust_identity(&first.ident.to_string());
    if path.leading_colon.is_some() {
        if keyword_segment(&first_name) {
            return false;
        }
    } else if reserved_name(&first_name)
        && !(keyword_segment(&first_name) && path.segments.len() > 1)
    {
        return false;
    }
    segments.all(|segment| {
        let name = rust_identity(&segment.ident.to_string());
        plain_segment(segment) && !keyword_segment(&name) && name != "_"
    })
}

fn plain_segment(segment: &syn::PathSegment) -> bool {
    segment.ident != "Self" && matches!(segment.arguments, PathArguments::None)
}

fn keyword_segment(name: &str) -> bool {
    matches!(name, "Self" | "self" | "super" | "crate")
}

fn reserved_name(name: &str) -> bool {
    matches!(name, "Self" | "self" | "super" | "crate" | "_")
}
