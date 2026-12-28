//! Generic parameter and where clause manipulation for derived impls.

use proc_macro2::TokenStream;
use syn::{parse_quote, GenericParam, Generics, WhereClause, WherePredicate};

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
