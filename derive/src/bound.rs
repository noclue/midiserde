//! Generic parameter and where clause manipulation for derived impls.

use proc_macro2::{Span, TokenStream};
use syn::punctuated::Punctuated;
use syn::{
    parse_quote, GenericParam, Generics, Lifetime, LifetimeParam, TypeParamBound, WhereClause,
    WherePredicate,
};

/// Add a lifetime bound to all type parameters (for the Map/State struct).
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

/// Build a where clause that bounds all type params with the given bound.
pub fn where_clause_with_bound(generics: &Generics, bound: TokenStream) -> WhereClause {
    let new_predicates: Vec<WherePredicate> = generics
        .type_params()
        .map(|param| {
            let param = &param.ident;
            parse_quote!(#param : #bound)
        })
        .collect();

    let mut generics = generics.clone();
    generics.make_where_clause();
    generics
        .where_clause
        .as_mut()
        .unwrap()
        .predicates
        .extend(new_predicates);
    generics.where_clause.unwrap()
}

/// Add `T: 'static` for every type parameter and `'a: 'static` for every
/// lifetime parameter to `where_clause`.
///
/// For impls that return `Box<dyn Trait>`, whose object lifetime defaults to
/// `'static`. Only those impls get the bounds, so other impls stay usable
/// with borrowed type arguments.
pub fn with_static_bounds(generics: &Generics, where_clause: &WhereClause) -> WhereClause {
    let mut where_clause = where_clause.clone();
    where_clause
        .predicates
        .extend(generics.params.iter().filter_map(|param| match param {
            GenericParam::Type(param) => {
                let ident = &param.ident;
                Some::<WherePredicate>(parse_quote!(#ident: 'static))
            }
            GenericParam::Lifetime(param) => {
                let lifetime = &param.lifetime;
                Some(parse_quote!(#lifetime: 'static))
            }
            GenericParam::Const(_) => None,
        }));
    where_clause
}
