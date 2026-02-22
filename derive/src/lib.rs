//! Procedural derive macros for midiserde.

mod attr;
mod bound;
mod de;
mod fallback;
mod ser;

use proc_macro::TokenStream;
use syn::parse_macro_input;

#[proc_macro_derive(Deserialize, attributes(mini))]
pub fn derive_deserialize(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as syn::DeriveInput);
    de::derive(&input).into()
}

#[proc_macro_derive(Serialize, attributes(mini))]
pub fn derive_serialize(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as syn::DeriveInput);
    ser::derive(&input).into()
}
