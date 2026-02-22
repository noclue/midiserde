//! Deserialization derive implementation.
//!
//! Generates code compatible with miniserde's Deserialize trait, using
//! ::core:: types instead of miniserde's private module.

use crate::{attr, bound, fallback};
use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::{
    parse_quote, Data, DataEnum, DataStruct, DeriveInput, Error, Fields, FieldsNamed, Result,
};

pub fn derive(input: &DeriveInput) -> TokenStream {
    match try_expand(input) {
        Ok(expanded) => expanded,
        Err(error) => fallback::de(input, error),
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
    default: bool,
    with: Option<syn::Path>,
}

pub fn derive_struct(input: &DeriveInput, fields: &FieldsNamed) -> Result<TokenStream> {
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
                default: attrs.default,
                with: with_path,
            })
        })
        .collect::<Result<_>>()?;

    let fieldname: Vec<_> = field_info.iter().map(|f| f.ident).collect();
    let fieldty: Vec<_> = field_info.iter().map(|f| f.ty).collect();
    let default_bounds: Vec<syn::WherePredicate> = field_info
        .iter()
        .filter(|f| f.default)
        .map(|f| {
            let ty = f.ty;
            parse_quote!(#ty: ::core::default::Default)
        })
        .collect();

    let wrapper_generics = bound::with_lifetime_bound(&input.generics, "'__a");
    let (wrapper_impl_generics, wrapper_ty_generics, _) = wrapper_generics.split_for_impl();
    let bound = parse_quote!(miniserde::Deserialize);
    let mut bounded_where_clause = bound::where_clause_with_bound(&input.generics, bound);
    for b in default_bounds {
        bounded_where_clause.predicates.push(b);
    }

    // key() match arms: use module::begin() for `with` fields, Deserialize::begin() otherwise
    let key_arms: Vec<TokenStream> = field_info
        .iter()
        .map(|f| {
            let name = f.ident;
            let json_key = &f.json_name;
            if let Some(with_path) = &f.with {
                quote! {
                    #json_key => ::core::result::Result::Ok(#with_path::begin(&mut self.#name)),
                }
            } else {
                quote! {
                    #json_key => ::core::result::Result::Ok(miniserde::Deserialize::begin(&mut self.#name)),
                }
            }
        })
        .collect();

    // map() initializers: use None for `with` fields (avoids requiring inner type: Deserialize)
    let (map_init_idents, map_init_values): (Vec<_>, Vec<TokenStream>) = field_info
        .iter()
        .map(|f| {
            (
                f.ident,
                if f.with.is_some() {
                    quote! { ::core::option::Option::None }
                } else {
                    quote! { miniserde::Deserialize::default() }
                },
            )
        })
        .unzip();

    let finish_fields: Vec<TokenStream> = field_info
        .iter()
        .map(|f| {
            let name = f.ident;
            if f.default {
                quote! {
                    let #name = self.#name.take().unwrap_or_else(::core::default::Default::default);
                }
            } else {
                quote! {
                    let #name = self.#name.take().ok_or(miniserde::Error)?;
                }
            }
        })
        .collect();

    Ok(quote! {
        #[allow(deprecated, non_upper_case_globals)]
        const _: () = {
            #[repr(C)]
            struct __Visitor #impl_generics #where_clause {
                __out: ::core::option::Option<#ident #ty_generics>,
            }

            impl #impl_generics miniserde::Deserialize for #ident #ty_generics #bounded_where_clause {
                fn begin(__out: &mut ::core::option::Option<Self>) -> &mut dyn miniserde::de::Visitor {
                    unsafe {
                        &mut *::core::ptr::addr_of_mut!(*__out).cast::<__Visitor #ty_generics>()
                    }
                }
            }

            impl #impl_generics miniserde::de::Visitor for __Visitor #ty_generics #bounded_where_clause {
                fn map(&mut self) -> miniserde::Result<::std::boxed::Box<dyn miniserde::de::Map + '_>> {
                    Ok(::std::boxed::Box::new(__State {
                        #(
                            #map_init_idents: #map_init_values,
                        )*
                        __out: &mut self.__out,
                    }))
                }
            }

            struct __State #wrapper_impl_generics #where_clause {
                #(
                    #fieldname: ::core::option::Option<#fieldty>,
                )*
                __out: &'__a mut ::core::option::Option<#ident #ty_generics>,
            }

            impl #wrapper_impl_generics miniserde::de::Map for __State #wrapper_ty_generics #bounded_where_clause {
                fn key(&mut self, __k: &::core::primitive::str) -> miniserde::Result<&mut dyn miniserde::de::Visitor> {
                    match __k {
                        #(#key_arms)*
                        _ => ::core::result::Result::Ok(<dyn miniserde::de::Visitor>::ignore()),
                    }
                }

                fn finish(&mut self) -> miniserde::Result<()> {
                    #(#finish_fields)*
                    *self.__out = ::core::option::Option::Some(#ident {
                        #(
                            #fieldname,
                        )*
                    });
                    ::core::result::Result::Ok(())
                }
            }
        };
    })
}

pub fn derive_enum(input: &DeriveInput, enumeration: &DataEnum) -> Result<TokenStream> {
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
            #[repr(C)]
            struct __Visitor {
                __out: ::core::option::Option<#ident>,
            }

            impl miniserde::Deserialize for #ident {
                fn begin(__out: &mut ::core::option::Option<Self>) -> &mut dyn miniserde::de::Visitor {
                    unsafe {
                        &mut *::core::ptr::addr_of_mut!(*__out).cast::<__Visitor>()
                    }
                }
            }

            impl miniserde::de::Visitor for __Visitor {
                fn string(&mut self, s: &::core::primitive::str) -> miniserde::Result<()> {
                    let value = match s {
                        #( #names => #ident::#var_idents, )*
                        _ => return ::core::result::Result::Err(miniserde::Error),
                    };
                    self.__out = ::core::option::Option::Some(value);
                    ::core::result::Result::Ok(())
                }
            }
        };
    })
}
