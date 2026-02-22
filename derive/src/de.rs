//! Deserialization derive implementation.
//!
//! Generates code compatible with miniserde's Deserialize trait, using
//! ::core:: types instead of miniserde's private module.

use crate::{attr, attr::DefaultKind, bound, fallback};
use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::{
    parse_quote, spanned::Spanned, Data, DataEnum, DataStruct, DeriveInput, Error, Fields,
    FieldsNamed, Result,
};

/// Token stream for the default value when a field is missing. Returns None if field has no default.
fn default_fill_expr(
    default: &Option<DefaultKind>,
    skip_deserializing: bool,
) -> Option<TokenStream> {
    if skip_deserializing {
        Some(quote! { ::core::default::Default::default })
    } else if let Some(DefaultKind::Standard) = default {
        Some(quote! { ::core::default::Default::default })
    } else if let Some(DefaultKind::Custom(path)) = default {
        Some(quote! { #path })
    } else {
        None
    }
}

/// Generate (state_body, key_match_body, finish_body) for structs with flatten.
fn generate_flatten_bodies(
    ident: &syn::Ident,
    _field_info: &[FieldInfo],
    direct_fields: &[&FieldInfo],
    flattened_fields: &[&FieldInfo],
    key_arms: &[TokenStream],
    _map_init_idents: &[&syn::Ident],
    _map_init_values: &[TokenStream],
    fieldname: &[&syn::Ident],
    ty_generics: &syn::TypeGenerics,
) -> Result<(TokenStream, TokenStream, TokenStream)> {

    // state_body: init direct fields + flattened fields (None) + buffer
    // skip_deserializing fields are pre-filled with Default::default()
    let map_inits: Vec<TokenStream> = direct_fields
        .iter()
        .map(|f| {
            let name = f.ident;
            let val = if f.skip_deserializing {
                quote! { ::core::option::Option::Some(::core::default::Default::default()) }
            } else if f.with.is_some() {
                quote! { ::core::option::Option::None }
            } else {
                quote! { miniserde::Deserialize::default() }
            };
            quote! { #name: #val, }
        })
        .chain(flattened_fields.iter().map(|f| {
            let name = f.ident;
            quote! { #name: ::core::option::Option::None, }
        }))
        .collect();

    let state_body = quote! {
        #(#map_inits)*
        __flatten_buffer: ::std::vec::Vec::new(),
        __flatten_key: ::core::option::Option::None,
        __flatten_value: ::core::option::Option::None,
        __out: &mut self.__out,
    };

    // key_match_body: direct keys => visitor; _ => shift, buffer, return value visitor
    let key_match_body = quote! {
        match __k {
            #(#key_arms)*
            _ => {
                if let (::core::option::Option::Some(__pk), ::core::option::Option::Some(__pv)) = (
                    self.__flatten_key.take(),
                    self.__flatten_value.take(),
                ) {
                    self.__flatten_buffer.push((__pk, __pv));
                }
                self.__flatten_key = ::core::option::Option::Some(__k.to_string());
                ::core::result::Result::Ok(miniserde::Deserialize::begin(&mut self.__flatten_value))
            }
        }
    };

    // finish_body: flush last key/value, process buffer for each flattened field, extract direct, construct
    let mut finish_parts: Vec<TokenStream> = vec![];

    // Flush last buffered pair
    finish_parts.push(quote! {
        if let (::core::option::Option::Some(__pk), ::core::option::Option::Some(__pv)) = (
            self.__flatten_key.take(),
            self.__flatten_value.take(),
        ) {
            self.__flatten_buffer.push((__pk, __pv));
        }
    });

    // Extract direct fields
    for f in direct_fields.iter() {
        let name = f.ident;
        if let Some(expr) = default_fill_expr(&f.default, f.skip_deserializing) {
            finish_parts.push(quote! {
                let #name = self.#name.take().unwrap_or_else(#expr);
            });
        } else {
            finish_parts.push(quote! {
                let #name = self.#name.take().ok_or(miniserde::Error)?;
            });
        }
    }

    // Process buffer for flattened fields (order matters: struct consumes, map reads all)
    for f in flattened_fields.iter() {
        let name = f.ident;
        let ty = f.ty;
        if f.is_map_type {
            finish_parts.push(quote! {
                let #name: #ty = {
                    let __obj = miniserde::json::Object::from_iter(
                        ::core::iter::Iterator::map(
                            ::core::iter::IntoIterator::into_iter(::core::clone::Clone::clone(&self.__flatten_buffer)),
                            |(__k, __v)| (__k, __v),
                        ),
                    );
                    midiserde::from_value(&miniserde::json::Value::Object(__obj))?
                };
            });
        } else {
            // Struct flatten: either filter by flatten_fields (when followed by another flatten)
            // or delegate all remaining keys (when last flattened field)
            match &f.flatten_fields {
                Some(fields) => {
                    let field_refs: Vec<TokenStream> = fields
                        .iter()
                        .map(|s| {
                            let lit = syn::LitStr::new(s, proc_macro2::Span::call_site());
                            quote! { #lit }
                        })
                        .collect();

                    finish_parts.push(quote! {
                        let #name: #ty = {
                            let __obj = miniserde::json::Object::from_iter(
                                self.__flatten_buffer.iter()
                                    .filter(|(__k, _)| [#(#field_refs),*].contains(&::core::ops::Deref::deref(__k)))
                                    .map(|(__k, __v)| (::core::clone::Clone::clone(__k), ::core::clone::Clone::clone(__v))),
                            );
                            self.__flatten_buffer.retain(|(__k, _)| ![#(#field_refs),*].contains(&::core::ops::Deref::deref(__k)));
                            midiserde::from_value(&miniserde::json::Value::Object(__obj))?
                        };
                    });
                }
                None => {
                    // Last flattened field: delegate all remaining keys to the struct
                    finish_parts.push(quote! {
                        let #name: #ty = {
                            let __obj = miniserde::json::Object::from_iter(
                                ::core::iter::Iterator::map(
                                    ::core::iter::IntoIterator::into_iter(::core::mem::take(&mut self.__flatten_buffer)),
                                    |(__k, __v)| (__k, __v),
                                ),
                            );
                            midiserde::from_value(&miniserde::json::Value::Object(__obj))?
                        };
                    });
                }
            }
        }
    }

    let finish_body = quote! {
        #(#finish_parts)*
        *self.__out = ::core::option::Option::Some(#ident #ty_generics {
            #(
                #fieldname,
            )*
        });
        ::core::result::Result::Ok(())
    };

    Ok((state_body, key_match_body, finish_body))
}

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
    rename_explicit: bool,
    default: Option<DefaultKind>,
    with: Option<syn::Path>,
    flatten: bool,
    flatten_fields: Option<Vec<String>>,
    is_map_type: bool,
    skip_serializing: bool,
    skip_deserializing: bool,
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
            let is_map = attr::is_flatten_map_type(&f.ty);
            Ok(FieldInfo {
                ident: f.ident.as_ref().unwrap(),
                ty: &f.ty,
                json_name: attrs.rename.unwrap(),
                rename_explicit: attrs.rename_explicit,
                default: attrs.default,
                with: with_path,
                flatten: attrs.flatten,
                flatten_fields: attrs.flatten_fields.clone(),
                is_map_type: is_map,
                skip_serializing: attrs.skip_serializing,
                skip_deserializing: attrs.skip_deserializing,
            })
        })
        .collect::<Result<_>>()?;

    // Validate flatten: struct without flatten_fields must be the last flattened field
    let flattened_indices: Vec<usize> = field_info
        .iter()
        .enumerate()
        .filter(|(_, f)| f.flatten)
        .map(|(i, _)| i)
        .collect();
    for (idx, &fi) in flattened_indices.iter().enumerate() {
        let f = &field_info[fi];
        let is_last = idx == flattened_indices.len() - 1;
        let fake_attrs = attr::FieldAttrs {
            rename: Some(f.json_name.clone()),
            rename_explicit: f.rename_explicit,
            default: f.default.clone(),
            with: if f.with.is_some() { Some(String::new()) } else { None },
            flatten: true,
            flatten_fields: f.flatten_fields.clone(),
            skip_serializing: f.skip_serializing,
            skip_deserializing: f.skip_deserializing,
            skip_serializing_if: None,
        };
        attr::validate_flatten_field(&fake_attrs, f.ty, f.ty.span(), is_last)?;
    }

    let has_flatten = field_info.iter().any(|f| f.flatten);

    let fieldname: Vec<_> = field_info.iter().map(|f| f.ident).collect();
    let fieldty: Vec<_> = field_info.iter().map(|f| f.ty).collect();
    let default_bounds: Vec<syn::WherePredicate> = field_info
        .iter()
        .filter(|f| {
            f.skip_deserializing || matches!(f.default, Some(DefaultKind::Standard))
        })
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

    let direct_fields: Vec<_> = field_info.iter().filter(|f| !f.flatten).collect();
    let flattened_fields: Vec<_> = field_info.iter().filter(|f| f.flatten).collect();

    // key() match arms: only for direct (non-flatten) fields that are not skip_deserializing
    let key_arms: Vec<TokenStream> = direct_fields
        .iter()
        .filter(|f| !f.skip_deserializing)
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

    // map() initializers: only for direct fields; flatten fields get values in finish()
    // skip_deserializing fields are pre-filled with Default::default()
    let (map_init_idents, map_init_values): (Vec<_>, Vec<TokenStream>) = direct_fields
        .iter()
        .map(|f| {
            (
                f.ident,
                if f.skip_deserializing {
                    quote! { ::core::option::Option::Some(::core::default::Default::default()) }
                } else if f.with.is_some() {
                    quote! { ::core::option::Option::None }
                } else {
                    quote! { miniserde::Deserialize::default() }
                },
            )
        })
        .unzip();

    let (state_body, key_match_body, finish_body, state_extra_fields) = if has_flatten {
        let (sb, kmb, fb) = generate_flatten_bodies(
            ident,
            &field_info,
            &direct_fields,
            &flattened_fields,
            &key_arms,
            &map_init_idents,
            &map_init_values,
            &fieldname,
            &ty_generics,
        )?;
        let state_extra = quote! {
            __flatten_buffer: ::std::vec::Vec::<(::std::string::String, miniserde::json::Value)>,
            __flatten_key: ::core::option::Option<::std::string::String>,
            __flatten_value: ::core::option::Option<miniserde::json::Value>,
        };
        (sb, kmb, fb, state_extra)
    } else {
        let finish_fields: Vec<TokenStream> = field_info
            .iter()
            .map(|f| {
                let name = f.ident;
                if let Some(expr) = default_fill_expr(&f.default, f.skip_deserializing) {
                    quote! {
                        let #name = self.#name.take().unwrap_or_else(#expr);
                    }
                } else {
                    quote! {
                        let #name = self.#name.take().ok_or(miniserde::Error)?;
                    }
                }
            })
            .collect();
        (
            quote! {
                #(
                    #map_init_idents: #map_init_values,
                )*
                __out: &mut self.__out,
            },
            quote! {
                match __k {
                    #(#key_arms)*
                    _ => ::core::result::Result::Ok(<dyn miniserde::de::Visitor>::ignore()),
                }
            },
            quote! {
                #(#finish_fields)*
                *self.__out = ::core::option::Option::Some(#ident {
                    #(
                        #fieldname,
                    )*
                });
                ::core::result::Result::Ok(())
            },
            quote! {},
        )
    };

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
                        #state_body
                    }))
                }
            }

            struct __State #wrapper_impl_generics #where_clause {
                #(
                    #fieldname: ::core::option::Option<#fieldty>,
                )*
                __out: &'__a mut ::core::option::Option<#ident #ty_generics>,
                #state_extra_fields
            }

            impl #wrapper_impl_generics miniserde::de::Map for __State #wrapper_ty_generics #bounded_where_clause {
                fn key(&mut self, __k: &::core::primitive::str) -> miniserde::Result<&mut dyn miniserde::de::Visitor> {
                    #key_match_body
                }

                fn finish(&mut self) -> miniserde::Result<()> {
                    #finish_body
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
