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
        .chain(
            generics
                .params
                .iter()
                .cloned()
                .map(|mut param| {
                    match &mut param {
                        GenericParam::Lifetime(param) => {
                            param.bounds.push(bound.clone());
                        }
                        GenericParam::Type(param) => {
                            param
                                .bounds
                                .push(TypeParamBound::Lifetime(bound.clone()));
                        }
                        GenericParam::Const(_) => {}
                    }
                    param
                }),
        )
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
