//! Fresh identifiers that do not collide with the caller's names.

use proc_macro2::Span;
use quote::format_ident;
use std::collections::HashSet;
use syn::{GenericParam, Generics, Ident, Path, Type};

pub struct NameGen {
    forbidden: HashSet<String>,
}

impl NameGen {
    pub fn new(reserved: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        let mut forbidden = HashSet::new();
        for name in reserved {
            forbidden.insert(normalize(name.as_ref()));
        }
        Self { forbidden }
    }

    pub fn fresh(&mut self, base: &str) -> Ident {
        let mut i = 0u32;
        loop {
            let candidate = if i == 0 {
                base.to_owned()
            } else {
                format!("{base}{i}")
            };
            if self.forbidden.insert(normalize(&candidate)) {
                return format_ident!("{}", candidate);
            }
            i += 1;
        }
    }

    /// A lifetime `'base` or `'baseN` that is not already reserved.
    pub fn fresh_lifetime(&mut self, base: &str) -> syn::Lifetime {
        let mut i = 0u32;
        loop {
            let candidate = if i == 0 {
                format!("'{base}")
            } else {
                format!("'{base}{i}")
            };
            if self.forbidden.insert(candidate.clone()) {
                return syn::Lifetime::new(&candidate, Span::call_site());
            }
            i += 1;
        }
    }
}

fn normalize(name: &str) -> String {
    rust_identity(name)
}

/// Rust identifier identity: strip a raw prefix, then Unicode NFC.
///
/// rustc treats NFC-equivalent spellings as the same name. Wire strings stay
/// exact and must not go through this function.
pub fn rust_identity(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    name.trim_start_matches("r#").nfc().collect()
}

pub fn reserve_generics(generics: &Generics, out: &mut Vec<String>) {
    for param in &generics.params {
        match param {
            GenericParam::Type(param) => out.push(param.ident.to_string()),
            GenericParam::Lifetime(param) => out.push(param.lifetime.to_string()),
            GenericParam::Const(param) => out.push(param.ident.to_string()),
        }
    }
}

pub fn reserve_type(ty: &Type, out: &mut Vec<String>) {
    match ty {
        Type::Path(path) => {
            if let Some(qself) = &path.qself {
                reserve_type(&qself.ty, out);
            }
            reserve_path(&path.path, out);
        }
        Type::Reference(ty) => reserve_type(&ty.elem, out),
        Type::Ptr(ty) => reserve_type(&ty.elem, out),
        Type::Slice(ty) => reserve_type(&ty.elem, out),
        Type::Array(ty) => reserve_type(&ty.elem, out),
        Type::Tuple(ty) => {
            for elem in &ty.elems {
                reserve_type(elem, out);
            }
        }
        Type::Paren(ty) => reserve_type(&ty.elem, out),
        Type::Group(ty) => reserve_type(&ty.elem, out),
        Type::TraitObject(ty) => {
            for bound in &ty.bounds {
                if let syn::TypeParamBound::Trait(bound) = bound {
                    reserve_path(&bound.path, out);
                }
            }
        }
        _ => {}
    }
}

pub fn reserve_path(path: &Path, out: &mut Vec<String>) {
    for segment in &path.segments {
        out.push(segment.ident.to_string());
        if let syn::PathArguments::AngleBracketed(args) = &segment.arguments {
            for arg in &args.args {
                if let syn::GenericArgument::Type(ty) = arg {
                    reserve_type(ty, out);
                }
            }
        }
    }
}
