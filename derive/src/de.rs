//! Deserialization derive implementation.
//!
//! For every struct, generates:
//! - `miniserde::Deserialize` + `Visitor` + `__State` (standard miniserde place pattern)
//! - `__KeyMap` + `de::Map` (standalone key-routing map)
//! - `midiserde::FlattenMap<T>` (typed build + accepts_key for flatten routing)
//! - `midiserde::FlattenDeserialize` (factory for FlattenMap)
//!
//! __State wraps __KeyMap so flatten and non-flatten structs share identical
//! key-routing logic. Flatten parents use FlattenMap builders for struct
//! flatten fields and only buffer for HashMap flatten (if present).

use crate::{attr, attr::DefaultKind, bound, fallback};
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{
    parse_quote, spanned::Spanned, Data, DataEnum, DataStruct, DeriveInput, Error, Fields,
    FieldsNamed, Result,
};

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

struct FieldInfo<'a> {
    ident: &'a syn::Ident,
    ty: &'a syn::Type,
    json_name: String,
    rename_explicit: bool,
    default: Option<DefaultKind>,
    with: Option<syn::Path>,
    flatten: bool,
    #[allow(dead_code)]
    flatten_fields: Option<Vec<String>>,
    is_map_type: bool,
    skip_serializing: bool,
    skip_deserializing: bool,
}

fn validate_flattened(field_info: &[FieldInfo]) -> Result<()> {
    let flattened: Vec<_> = field_info.iter().filter(|f| f.flatten).collect();
    let map_count = flattened.iter().filter(|f| f.is_map_type).count();
    if map_count > 1 {
        let second = flattened.iter().filter(|f| f.is_map_type).nth(1).unwrap();
        return Err(Error::new(
            second.ty.span(),
            "at most one #[mini(flatten)] map (HashMap/BTreeMap) field is supported",
        ));
    }
    for f in &flattened {
        let fake_attrs = attr::FieldAttrs {
            rename: Some(f.json_name.clone()),
            rename_explicit: f.rename_explicit,
            default: f.default.clone(),
            with: if f.with.is_some() {
                Some(String::new())
            } else {
                None
            },
            flatten: true,
            flatten_fields: f.flatten_fields.clone(),
            skip_serializing: f.skip_serializing,
            skip_deserializing: f.skip_deserializing,
            skip_serializing_if: None,
        };
        // Pass is_last=true so the old field-list requirement is never triggered
        attr::validate_flatten_field(&fake_attrs, f.ty, f.ty.span(), true)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn generate_keymap_code(
    ident: &syn::Ident,
    field_info: &[FieldInfo],
    direct_fields: &[&FieldInfo],
    struct_flatten_fields: &[&FieldInfo],
    map_flatten_field: Option<&FieldInfo>,
    has_map_flatten: bool,
    impl_generics: &syn::ImplGenerics,
    ty_generics: &syn::TypeGenerics,
    where_clause: Option<&syn::WhereClause>,
    bounded_where_clause: &syn::WhereClause,
) -> TokenStream {
    // --- struct __KeyMap fields ---
    let keymap_direct_fields: Vec<TokenStream> = direct_fields
        .iter()
        .map(|f| {
            let name = f.ident;
            let ty = f.ty;
            quote! { #name: ::core::option::Option<#ty>, }
        })
        .collect();

    let keymap_flatten_fields: Vec<TokenStream> = struct_flatten_fields
        .iter()
        .map(|f| {
            let fname = format_ident!("__flatten_{}", f.ident);
            let ty = f.ty;
            quote! { #fname: ::std::boxed::Box<dyn midiserde::FlattenMap<#ty>>, }
        })
        .collect();

    let keymap_buffer_fields = if has_map_flatten {
        quote! {
            __flatten_buffer: ::std::vec::Vec<(::std::string::String, miniserde::json::Value)>,
            __flatten_key: ::core::option::Option<::std::string::String>,
            __flatten_value: ::core::option::Option<miniserde::json::Value>,
        }
    } else {
        quote! {}
    };

    // --- __new() ---
    let new_direct: Vec<TokenStream> = direct_fields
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
        .collect();

    let new_flatten: Vec<TokenStream> = struct_flatten_fields
        .iter()
        .map(|f| {
            let fname = format_ident!("__flatten_{}", f.ident);
            let ty = f.ty;
            quote! { #fname: <#ty as midiserde::FlattenDeserialize>::create_flatten_map(), }
        })
        .collect();

    let new_buffer = if has_map_flatten {
        quote! {
            __flatten_buffer: ::std::vec::Vec::new(),
            __flatten_key: ::core::option::Option::None,
            __flatten_value: ::core::option::Option::None,
        }
    } else {
        quote! {}
    };

    // --- key() match arms ---
    let key_direct_arms: Vec<TokenStream> = direct_fields
        .iter()
        .filter(|f| !f.skip_deserializing)
        .map(|f| {
            let name = f.ident;
            let json_key = &f.json_name;
            if let Some(with_path) = &f.with {
                quote! { #json_key => ::core::result::Result::Ok(#with_path::begin(&mut self.#name)), }
            } else {
                quote! { #json_key => ::core::result::Result::Ok(miniserde::Deserialize::begin(&mut self.#name)), }
            }
        })
        .collect();

    let key_flatten_checks: Vec<TokenStream> = struct_flatten_fields
        .iter()
        .map(|f| {
            let fname = format_ident!("__flatten_{}", f.ident);
            quote! {
                if self.#fname.accepts_key(__k) {
                    return self.#fname.key(__k);
                }
            }
        })
        .collect();

    let key_fallback = if has_map_flatten {
        quote! {
            __k => {
                #(#key_flatten_checks)*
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
    } else if !key_flatten_checks.is_empty() {
        quote! {
            __k => {
                #(#key_flatten_checks)*
                ::core::result::Result::Ok(<dyn miniserde::de::Visitor>::ignore())
            }
        }
    } else {
        quote! {
            _ => ::core::result::Result::Ok(<dyn miniserde::de::Visitor>::ignore()),
        }
    };

    // --- finish() ---
    let finish_validations: Vec<TokenStream> = direct_fields
        .iter()
        .filter(|f| !f.skip_deserializing && f.default.is_none())
        .map(|f| {
            let name = f.ident;
            quote! {
                if self.#name.is_none() {
                    return ::core::result::Result::Err(miniserde::Error);
                }
            }
        })
        .collect();

    let finish_flush = if has_map_flatten {
        quote! {
            if let (::core::option::Option::Some(__pk), ::core::option::Option::Some(__pv)) = (
                self.__flatten_key.take(),
                self.__flatten_value.take(),
            ) {
                self.__flatten_buffer.push((__pk, __pv));
            }
        }
    } else {
        quote! {}
    };

    let finish_flatten: Vec<TokenStream> = struct_flatten_fields
        .iter()
        .map(|f| {
            let fname = format_ident!("__flatten_{}", f.ident);
            quote! { self.#fname.finish()?; }
        })
        .collect();

    // --- __create_instance() ---
    let inst_direct: Vec<TokenStream> = direct_fields
        .iter()
        .map(|f| {
            let name = f.ident;
            if let Some(expr) = default_fill_expr(&f.default, f.skip_deserializing) {
                quote! { let #name = self.#name.take().unwrap_or_else(#expr); }
            } else {
                quote! { let #name = self.#name.take().ok_or(miniserde::Error)?; }
            }
        })
        .collect();

    let inst_flatten: Vec<TokenStream> = struct_flatten_fields
        .iter()
        .map(|f| {
            let name = f.ident;
            let fname = format_ident!("__flatten_{}", f.ident);
            quote! { let #name = self.#fname.build()?; }
        })
        .collect();

    let inst_map = if let Some(f) = map_flatten_field {
        let name = f.ident;
        let ty = f.ty;
        quote! {
            let #name: #ty = {
                let __obj = miniserde::json::Object::from_iter(
                    ::core::mem::take(&mut self.__flatten_buffer),
                );
                midiserde::from_value(&miniserde::json::Value::Object(__obj))?
            };
        }
    } else {
        quote! {}
    };

    let all_fieldnames: Vec<_> = field_info.iter().map(|f| f.ident).collect();

    // --- accepts_key() ---
    let direct_key_lits: Vec<TokenStream> = direct_fields
        .iter()
        .filter(|f| !f.skip_deserializing)
        .map(|f| {
            let lit = syn::LitStr::new(&f.json_name, Span::call_site());
            quote! { #lit }
        })
        .collect();

    let accepts_flatten: Vec<TokenStream> = struct_flatten_fields
        .iter()
        .map(|f| {
            let fname = format_ident!("__flatten_{}", f.ident);
            quote! { || self.#fname.accepts_key(__k) }
        })
        .collect();

    let accepts_key_body = match (direct_key_lits.is_empty(), accepts_flatten.is_empty()) {
        (true, true) => quote! { false },
        (false, true) => quote! { ::core::matches!(__k, #(#direct_key_lits)|*) },
        (true, false) => {
            // strip leading || from first element
            let first_fname = format_ident!("__flatten_{}", struct_flatten_fields[0].ident);
            let rest = &accepts_flatten[1..];
            quote! { self.#first_fname.accepts_key(__k) #(#rest)* }
        }
        (false, false) => {
            quote! { ::core::matches!(__k, #(#direct_key_lits)|*) #(#accepts_flatten)* }
        }
    };

    // --- Emit ---
    quote! {
        struct __KeyMap #impl_generics #where_clause {
            #(#keymap_direct_fields)*
            #(#keymap_flatten_fields)*
            #keymap_buffer_fields
        }

        impl #impl_generics __KeyMap #ty_generics #bounded_where_clause {
            fn __new() -> Self {
                Self {
                    #(#new_direct)*
                    #(#new_flatten)*
                    #new_buffer
                }
            }

            fn __create_instance(&mut self) -> miniserde::Result<#ident #ty_generics> {
                #(#inst_direct)*
                #(#inst_flatten)*
                #inst_map
                ::core::result::Result::Ok(#ident {
                    #(#all_fieldnames,)*
                })
            }
        }

        impl #impl_generics miniserde::de::Map for __KeyMap #ty_generics #bounded_where_clause {
            fn key(&mut self, __k: &::core::primitive::str) -> miniserde::Result<&mut dyn miniserde::de::Visitor> {
                match __k {
                    #(#key_direct_arms)*
                    #key_fallback
                }
            }

            fn finish(&mut self) -> miniserde::Result<()> {
                #(#finish_validations)*
                #finish_flush
                #(#finish_flatten)*
                ::core::result::Result::Ok(())
            }
        }

        impl #impl_generics midiserde::FlattenMap<#ident #ty_generics> for __KeyMap #ty_generics #bounded_where_clause {
            fn accepts_key(&self, __k: &::core::primitive::str) -> ::core::primitive::bool {
                #accepts_key_body
            }

            fn build(&mut self) -> miniserde::Result<#ident #ty_generics> {
                self.__create_instance()
            }
        }

        impl #impl_generics midiserde::FlattenDeserialize for #ident #ty_generics #bounded_where_clause {
            fn create_flatten_map() -> ::std::boxed::Box<dyn midiserde::FlattenMap<Self>> {
                ::std::boxed::Box::new(__KeyMap::__new())
            }
        }
    }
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

    validate_flattened(&field_info)?;

    let direct_fields: Vec<_> = field_info.iter().filter(|f| !f.flatten).collect();
    let struct_flatten_fields: Vec<_> = field_info
        .iter()
        .filter(|f| f.flatten && !f.is_map_type)
        .collect();
    let map_flatten_field: Option<&FieldInfo> =
        field_info.iter().find(|f| f.flatten && f.is_map_type);
    let has_map_flatten = map_flatten_field.is_some();

    let bound = parse_quote!(miniserde::Deserialize);
    let mut bounded_where_clause = bound::where_clause_with_bound(&input.generics, bound);

    for f in &field_info {
        if f.skip_deserializing || matches!(f.default, Some(DefaultKind::Standard)) {
            let ty = f.ty;
            bounded_where_clause
                .predicates
                .push(parse_quote!(#ty: ::core::default::Default));
        }
    }
    for f in &struct_flatten_fields {
        let ty = f.ty;
        bounded_where_clause
            .predicates
            .push(parse_quote!(#ty: midiserde::FlattenDeserialize));
    }

    let wrapper_generics = bound::with_lifetime_bound(&input.generics, "'__a");
    let (wrapper_impl_generics, wrapper_ty_generics, _) = wrapper_generics.split_for_impl();

    let keymap_code = generate_keymap_code(
        ident,
        &field_info,
        &direct_fields,
        &struct_flatten_fields,
        map_flatten_field,
        has_map_flatten,
        &impl_generics,
        &ty_generics,
        where_clause,
        &bounded_where_clause,
    );

    Ok(quote! {
        #[allow(deprecated, non_upper_case_globals)]
        const _: () = {
            #keymap_code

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
                    ::core::result::Result::Ok(::std::boxed::Box::new(__State {
                        __key_map: __KeyMap::__new(),
                        __out: &mut self.__out,
                    }))
                }
            }

            struct __State #wrapper_impl_generics #where_clause {
                __key_map: __KeyMap #ty_generics,
                __out: &'__a mut ::core::option::Option<#ident #ty_generics>,
            }

            impl #wrapper_impl_generics miniserde::de::Map for __State #wrapper_ty_generics #bounded_where_clause {
                fn key(&mut self, __k: &::core::primitive::str) -> miniserde::Result<&mut dyn miniserde::de::Visitor> {
                    self.__key_map.key(__k)
                }

                fn finish(&mut self) -> miniserde::Result<()> {
                    self.__key_map.finish()?;
                    *self.__out = ::core::option::Option::Some(self.__key_map.__create_instance()?);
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
