//! Shared emission entry point. Derive and builder differences are fields on [`Plan`].
//!
//! Struct emission still has three lowerings: derive deserialize, derive
//! serialize, and builder output. They share plan types, naming, runtime paths
//! and enum emission. A later pass can extract field storage, key routing,
//! adapter wrappers and serialization steps behind explicit policies.

mod derive_de;
mod derive_ser;
mod enums;
mod generated;

use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::{Ident, LitStr, Path};

use crate::names::rust_identity;
use crate::plan::{Body, Contracts, Plan};

pub fn emit(plan: &Plan) -> TokenStream {
    match &plan.body {
        Body::Enum(body) => enums::emit(plan, body),
        Body::Struct(body) => match body.contracts {
            Contracts::DeserializeFlatten => derive_de::emit(plan, body),
            Contracts::SerializeFlatten => derive_ser::emit(plan, body),
            Contracts::None => generated::emit(plan, body),
        },
    }
}

struct Rt<'a> {
    krate: &'a Path,
}

impl Rt<'_> {
    fn de(&self) -> TokenStream {
        let krate = self.krate;
        quote! { #krate::protocol::de }
    }

    fn ser(&self) -> TokenStream {
        let krate = self.krate;
        quote! { #krate::protocol::ser }
    }

    fn de_trait(&self) -> TokenStream {
        let krate = self.krate;
        quote! { #krate::Deserialize }
    }

    fn ser_trait(&self) -> TokenStream {
        let krate = self.krate;
        quote! { #krate::Serialize }
    }

    fn result(&self) -> TokenStream {
        let krate = self.krate;
        quote! { #krate::protocol::Result }
    }

    fn err(&self) -> TokenStream {
        let krate = self.krate;
        quote! { #krate::protocol::Error }
    }

    fn value(&self) -> TokenStream {
        let krate = self.krate;
        quote! { #krate::json::Value }
    }
}

fn wire_lit(wire: &str) -> LitStr {
    LitStr::new(wire, Span::call_site())
}

/// Wrap the impls in `const _`, allowing the lints they can trip.
///
/// The helpers repeat the caller's field names, lifetimes and type parameters,
/// so rustc checks those names again here. An `allow` is an error under
/// `#![forbid(..)]`, so emit the naming ones only for a name that needs them.
fn const_item(plan: &Plan, body: TokenStream) -> TokenStream {
    let deprecated = plan
        .allow_deprecated
        .then(|| quote! { deprecated, non_upper_case_globals, });
    let fields = match &plan.body {
        Body::Struct(body) => body.fields.as_slice(),
        Body::Enum(_) => &[],
    };
    let snake = fields.iter().all(|field| is_snake_case(&field.ident))
        && plan
            .generics
            .lifetimes()
            .all(|param| is_snake_case(&param.lifetime.ident));
    let camel = plan
        .generics
        .type_params()
        .all(|param| is_camel_case(&param.ident));
    let snake = (!snake).then(|| quote! { non_snake_case, });
    let camel = (!camel).then(|| quote! { non_camel_case_types, });
    let allow = (deprecated.is_some() || snake.is_some() || camel.is_some())
        .then(|| quote! { #[allow(#deprecated #snake #camel)] });
    quote! {
        #allow
        const _: () = { #body };
    }
}

/// `false` for every name `non_snake_case` reports.
fn is_snake_case(ident: &Ident) -> bool {
    let name = rust_identity(&ident.to_string());
    let name = name.trim_matches('_');
    !name.contains("__") && !name.chars().any(char::is_uppercase)
}

/// `false` for every name `non_camel_case_types` reports, and for a few it
/// accepts, such as `T_1`.
fn is_camel_case(ident: &Ident) -> bool {
    let name = rust_identity(&ident.to_string());
    let name = name.trim_matches('_');
    !name.contains('_') && !name.starts_with(char::is_lowercase)
}
