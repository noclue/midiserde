//! Fresh identifiers that do not collide with the caller's names.

use proc_macro2::{Span, TokenStream, TokenTree};
use quote::{format_ident, ToTokens};
use std::collections::HashSet;
use syn::{Generics, Ident, Path, Type};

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
    if let Some(rest) = name.strip_prefix('\'') {
        format!("'{}", rust_identity(rest))
    } else {
        rust_identity(name)
    }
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
    reserve_tokens(generics.to_token_stream(), out);
    // `Generics` does not print its `where` clause.
    reserve_tokens(generics.where_clause.to_token_stream(), out);
}

pub fn reserve_type(ty: &Type, out: &mut Vec<String>) {
    reserve_tokens(ty.to_token_stream(), out);
}

pub fn reserve_path(path: &Path, out: &mut Vec<String>) {
    reserve_tokens(path.to_token_stream(), out);
}

/// Reserve every identifier and lifetime in `tokens`. Keywords and associated
/// type names are reserved too, which costs nothing.
fn reserve_tokens(tokens: TokenStream, out: &mut Vec<String>) {
    let mut lifetime = false;
    for token in tokens {
        match &token {
            TokenTree::Ident(ident) if lifetime => out.push(format!("'{ident}")),
            TokenTree::Ident(ident) => out.push(ident.to_string()),
            TokenTree::Group(group) => reserve_tokens(group.stream(), out),
            TokenTree::Punct(_) | TokenTree::Literal(_) => {}
        }
        lifetime = matches!(&token, TokenTree::Punct(punct) if punct.as_char() == '\'');
    }
}
