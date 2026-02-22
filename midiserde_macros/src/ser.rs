//! Serialization derive implementation.

use crate::{attr, bound, fallback};
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{
    parse_quote, Data, DataStruct, DeriveInput, Error, Fields, FieldsNamed, Result,
};

pub fn derive(input: &DeriveInput) -> TokenStream {
    match try_expand(input) {
        Ok(expanded) => expanded,
        Err(error) => fallback::ser(input, error),
    }
}

fn try_expand(input: &DeriveInput) -> Result<TokenStream> {
    match &input.data {
        Data::Struct(DataStruct {
            fields: Fields::Named(fields),
            ..
        }) => derive_struct(input, fields),
        Data::Enum(enumeration) => derive_enum(input, enumeration),
        Data::Struct(_) => Err(Error::new(
            Span::call_site(),
            "currently only structs with named fields are supported",
        )),
        Data::Union(_) => Err(Error::new(
            Span::call_site(),
            "currently only structs and enums are supported by this derive",
        )),
    }
}

struct FieldInfo<'a> {
    ident: &'a syn::Ident,
    ty: &'a syn::Type,
    json_name: String,
    with: Option<syn::Path>,
}

fn derive_struct(input: &DeriveInput, fields: &FieldsNamed) -> Result<TokenStream> {
    let ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    let field_info: Vec<FieldInfo> = fields
        .named
        .iter()
        .map(|f| {
            let attrs = attr::name_of_field(f)?;
            let with_path = attrs
                .with
                .as_ref()
                .map(|w| syn::parse_str::<syn::Path>(w))
                .transpose()?;
            Ok(FieldInfo {
                ident: f.ident.as_ref().unwrap(),
                ty: &f.ty,
                json_name: attrs.rename.unwrap(),
                with: with_path,
            })
        })
        .collect::<Result<_>>()?;

    let wrapper_generics = bound::with_lifetime_bound(&input.generics, "'__a");
    let (wrapper_impl_generics, wrapper_ty_generics, _) = wrapper_generics.split_for_impl();
    let bound = parse_quote!(miniserde::Serialize);
    let bounded_where_clause = bound::where_clause_with_bound(&input.generics, bound);

    // Generate wrapper structs for `with` fields so we can return &dyn Serialize
    let with_wrapper_defs: Vec<TokenStream> = field_info
        .iter()
        .filter(|f| f.with.is_some())
        .map(|f| {
            let wrapper_name = format_ident!("__With_{}", f.ident);
            let ty = f.ty;
            let with_path = f.with.as_ref().unwrap();
            quote! {
                struct #wrapper_name<'__w>(pub &'__w #ty);
                impl<'__w> miniserde::Serialize for #wrapper_name<'__w> {
                    fn begin(&self) -> miniserde::ser::Fragment {
                        #with_path::serialize(self.0)
                    }
                }
            }
        })
        .collect();

    // Extra fields on __Map for `with` wrappers
    let with_map_fields: Vec<TokenStream> = field_info
        .iter()
        .filter(|f| f.with.is_some())
        .map(|f| {
            let wrapper_name = format_ident!("__With_{}", f.ident);
            let field_name = format_ident!("__with_{}", f.ident);
            quote! { #field_name: #wrapper_name<'__a>, }
        })
        .collect();

    // Initializers for those extra fields
    let with_map_inits: Vec<TokenStream> = field_info
        .iter()
        .filter(|f| f.with.is_some())
        .map(|f| {
            let wrapper_name = format_ident!("__With_{}", f.ident);
            let field_name = format_ident!("__with_{}", f.ident);
            let ident = f.ident;
            quote! { #field_name: #wrapper_name(&self.#ident), }
        })
        .collect();

    // Map::next() match arms
    let match_arms: Vec<TokenStream> = field_info
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let json_key = &f.json_name;
            if f.with.is_some() {
                let field_name = format_ident!("__with_{}", f.ident);
                quote! {
                    #i => ::core::option::Option::Some((
                        ::std::borrow::Cow::Borrowed(#json_key),
                        &self.#field_name,
                    )),
                }
            } else {
                let ident = f.ident;
                quote! {
                    #i => ::core::option::Option::Some((
                        ::std::borrow::Cow::Borrowed(#json_key),
                        &self.data.#ident,
                    )),
                }
            }
        })
        .collect();

    Ok(quote! {
        #[allow(deprecated, non_upper_case_globals, non_camel_case_types)]
        const _: () = {
            #(#with_wrapper_defs)*

            impl #impl_generics miniserde::Serialize for #ident #ty_generics #bounded_where_clause {
                fn begin(&self) -> miniserde::ser::Fragment {
                    miniserde::ser::Fragment::Map(::std::boxed::Box::new(__Map {
                        data: self,
                        state: 0,
                        #(#with_map_inits)*
                    }))
                }
            }

            struct __Map #wrapper_impl_generics #where_clause {
                data: &'__a #ident #ty_generics,
                state: ::core::primitive::usize,
                #(#with_map_fields)*
            }

            impl #wrapper_impl_generics miniserde::ser::Map for __Map #wrapper_ty_generics #bounded_where_clause {
                fn next(&mut self) -> ::core::option::Option<(::std::borrow::Cow<'_, ::core::primitive::str>, &dyn miniserde::Serialize)> {
                    let __state = self.state;
                    self.state = __state + 1;
                    match __state {
                        #(#match_arms)*
                        _ => ::core::option::Option::None,
                    }
                }
            }
        };
    })
}

fn derive_enum(input: &DeriveInput, enumeration: &syn::DataEnum) -> Result<TokenStream> {
    if input.generics.lt_token.is_some() || input.generics.where_clause.is_some() {
        return Err(Error::new(
            Span::call_site(),
            "Enums with generics are not supported",
        ));
    }

    let ident = &input.ident;

    let var_idents = enumeration
        .variants
        .iter()
        .map(|variant| match variant.fields {
            Fields::Unit => Ok(&variant.ident),
            _ => Err(Error::new_spanned(
                variant,
                "Invalid variant: only simple enum variants without fields are supported",
            )),
        })
        .collect::<Result<Vec<_>>>()?;
    let names = enumeration
        .variants
        .iter()
        .map(attr::name_of_variant)
        .collect::<Result<Vec<_>>>()?;

    Ok(quote! {
        #[allow(deprecated, non_upper_case_globals)]
        const _: () = {
            impl miniserde::Serialize for #ident {
                fn begin(&self) -> miniserde::ser::Fragment {
                    match self {
                        #(
                            #ident::#var_idents => {
                                miniserde::ser::Fragment::Str(::std::borrow::Cow::Borrowed(#names))
                            }
                        )*
                    }
                }
            }
        };
    })
}
