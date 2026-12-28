//! Fallback impls when attribute parsing fails (reduces cascading errors).

use proc_macro2::TokenStream;
use quote::quote;
use syn::DeriveInput;

/// Emit a compile error and a dummy Serialize impl so other code still type-checks.
pub fn ser(input: &DeriveInput, error: syn::Error) -> TokenStream {
    let ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    let error = error.into_compile_error();

    quote! {
        #error

        #[allow(deprecated)]
        impl #impl_generics midiserde::Serialize for #ident #ty_generics #where_clause {
            fn begin(&self) -> midiserde::protocol::ser::Fragment<'_> {
                ::core::unreachable!()
            }
        }
    }
}

/// Emit a compile error and a dummy Deserialize impl so other code still type-checks.
pub fn de(input: &DeriveInput, error: syn::Error) -> TokenStream {
    let ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    let error = error.into_compile_error();

    quote! {
        #error

        #[allow(deprecated)]
        impl #impl_generics midiserde::Deserialize for #ident #ty_generics #where_clause {
            fn begin(__out: &mut ::core::option::Option<Self>) -> &mut dyn midiserde::protocol::de::Visitor {
                ::core::unreachable!()
            }
        }
    }
}
