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

/// Derive `miniserde::Serialize`.
///
/// `#[mini(with = "path")]` calls `path::serialize`. A sequence or map from
/// that adapter is collected into an owned tree before serialization
/// continues, including `json::to_string`. Scalar results are unchanged.
///
/// `#[mini(stream)]` on a struct opts into `SendSerialize` and `SendFlatten`.
/// Field bounds replace `Self` with a witness so a struct that contains itself
/// still compiles. Mutually recursive structs need a manual `unsafe impl`
/// instead of the attribute. See the `midiserde` crate documentation.
#[proc_macro_derive(Serialize, attributes(mini))]
pub fn derive_serialize(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as syn::DeriveInput);
    ser::derive(&input).into()
}
