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
use syn::{LitStr, Path};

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

fn const_item(allow_deprecated: bool, non_camel_case: bool, body: TokenStream) -> TokenStream {
    if allow_deprecated && non_camel_case {
        quote! {
            #[allow(deprecated, non_upper_case_globals, non_camel_case_types)]
            const _: () = { #body };
        }
    } else if allow_deprecated {
        quote! {
            #[allow(deprecated, non_upper_case_globals)]
            const _: () = { #body };
        }
    } else {
        quote! {
            const _: () = { #body };
        }
    }
}
