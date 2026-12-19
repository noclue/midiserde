//! Lifetime and where-clause helpers shared with the derive crate.

use proc_macro2::Span;
use syn::punctuated::Punctuated;
use syn::{
    GenericParam, Generics, Lifetime, LifetimeParam, Type, TypeParamBound, WhereClause,
    WherePredicate,
};

/// Add `lifetime` as a leading parameter and bound every existing type and
/// lifetime parameter by it.
pub fn with_lifetime_bound(generics: &Generics, lifetime: &str) -> Generics {
    let bound = Lifetime::new(lifetime, Span::call_site());
    let param = LifetimeParam {
        attrs: Vec::new(),
        lifetime: bound.clone(),
        colon_token: None,
        bounds: Punctuated::new(),
    };

    let params = Some(GenericParam::Lifetime(param))
        .into_iter()
        .chain(generics.params.iter().cloned().map(|mut param| {
            match &mut param {
                GenericParam::Lifetime(param) => {
                    param.bounds.push(bound.clone());
                }
                GenericParam::Type(param) => {
                    param.bounds.push(TypeParamBound::Lifetime(bound.clone()));
                }
                GenericParam::Const(_) => {}
            }
            param
        }))
        .collect();

    Generics {
        params,
        ..generics.clone()
    }
}

/// Copy generic parameters onto call-site spans so a generated constructor
/// does not look like a second bound location on the caller's type parameters.
pub fn call_site_generics(generics: &Generics) -> Generics {
    let mut generics = generics.clone();
    for param in &mut generics.params {
        match param {
            GenericParam::Type(param) => param.ident.set_span(Span::call_site()),
            GenericParam::Lifetime(param) => {
                param.lifetime = Lifetime::new(&param.lifetime.to_string(), Span::call_site());
            }
            GenericParam::Const(param) => param.ident.set_span(Span::call_site()),
        }
    }
    if let Some(where_clause) = &mut generics.where_clause {
        *where_clause = call_site_where(where_clause);
    }
    generics
}

fn call_site_where(clause: &WhereClause) -> WhereClause {
    let mut clause = clause.clone();
    for predicate in &mut clause.predicates {
        if let WherePredicate::Type(predicate) = predicate {
            if let Type::Path(path) = &mut predicate.bounded_ty {
                if let Some(segment) = path.path.segments.first_mut() {
                    segment.ident.set_span(Span::call_site());
                }
            }
        }
    }
    clause
}
