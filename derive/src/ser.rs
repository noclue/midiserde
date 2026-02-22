//! Serialization derive implementation.

use crate::{attr, bound, fallback};
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{
    parse_quote, Data, DataStruct, DeriveInput, Error, Fields, FieldsNamed, Result,
};

/// Generate map_next_body for structs without flatten.
fn generate_normal_ser(field_info: &[FieldInfo]) -> (TokenStream,) {
    let match_arms: Vec<TokenStream> = field_info
        .iter()
        .filter(|f| !f.skip_serializing)
        .enumerate()
        .map(|(i, f)| {
            let json_key = &f.json_name;
            let field_ident = f.ident;
            let body = if f.with.is_some() {
                let field_name = format_ident!("__with_{}", f.ident);
                quote! {
                    ::core::option::Option::Some((
                        ::std::borrow::Cow::Borrowed(#json_key),
                        &self.#field_name,
                    ))
                }
            } else {
                quote! {
                    ::core::option::Option::Some((
                        ::std::borrow::Cow::Borrowed(#json_key),
                        &self.data.#field_ident,
                    ))
                }
            };
            if let Some(ref path) = f.skip_serializing_if {
                quote! {
                    #i => {
                        let __val = &self.data.#field_ident;
                        if #path(__val) {
                            return self.next();
                        }
                        #body
                    },
                }
            } else {
                quote! { #i => #body, }
            }
        })
        .collect();

    let next_body = quote! {
        let __state = self.state;
        self.state = __state + 1;
        match __state {
            #(#match_arms)*
            _ => ::core::option::Option::None,
        }
    };

    (next_body,)
}

/// Generate (map_struct_extra, map_init_extra, map_next_body) for structs with flatten.
/// Uses to_value + iteration to avoid self-referential borrow: we serialize the flattened
/// field to Value::Object first (owned), then iterate and yield (k, &v) pairs.
fn generate_flatten_ser(field_info: &[FieldInfo]) -> (TokenStream, TokenStream, TokenStream) {
    let mut state_arms = vec![];

    for (i, f) in field_info
        .iter()
        .filter(|f| !f.skip_serializing)
        .enumerate()
    {
        if f.flatten {
            let ident = f.ident;
            let flatten_body = quote! {
                let __val = midiserde::to_value(&self.data.#ident);
                if let miniserde::json::Value::Object(__obj) = __val {
                    self.__flatten_map_entries = ::core::option::Option::Some(
                        __obj.into_iter().collect::<::std::vec::Vec<_>>(),
                    );
                    self.__flatten_map_idx = 0;
                    return self.next();
                }
                ::core::option::Option::None
            };
            let arm_body = if let Some(ref path) = f.skip_serializing_if {
                quote! {
                    let __val = &self.data.#ident;
                    if #path(__val) {
                        return self.next();
                    }
                    #flatten_body
                }
            } else {
                flatten_body
            };
            state_arms.push(quote! {
                #i => {
                    #arm_body
                },
            });
        } else {
            let json_key = &f.json_name;
            let field_ident = f.ident;
            let entry_body = if f.with.is_some() {
                let field_name = format_ident!("__with_{}", f.ident);
                quote! {
                    ::core::option::Option::Some((
                        ::std::borrow::Cow::Borrowed(#json_key),
                        &self.#field_name,
                    ))
                }
            } else {
                quote! {
                    ::core::option::Option::Some((
                        ::std::borrow::Cow::Borrowed(#json_key),
                        &self.data.#field_ident,
                    ))
                }
            };
            let arm_body = if let Some(ref path) = f.skip_serializing_if {
                quote! {
                    let __val = &self.data.#field_ident;
                    if #path(__val) {
                        return self.next();
                    }
                    #entry_body
                }
            } else {
                entry_body
            };
            state_arms.push(quote! {
                #i => #arm_body,
            });
        }
    }

    let struct_extra = quote! {
        __flatten_map_entries: ::core::option::Option<::std::vec::Vec<(::std::string::String, miniserde::json::Value)>>,
        __flatten_map_idx: ::core::primitive::usize,
        __flatten_map_last: ::core::option::Option<miniserde::json::Value>,
    };

    let init_extra = quote! {
        __flatten_map_entries: ::core::option::Option::None,
        __flatten_map_idx: 0,
        __flatten_map_last: ::core::option::Option::None,
    };

    let next_body = quote! {
        let __flatten_result = self.__flatten_map_entries.as_ref().and_then(|__e| {
            let __idx = self.__flatten_map_idx;
            let __len = __e.len();
            if __idx < __len {
                ::core::option::Option::Some((
                    ::core::clone::Clone::clone(&__e[__idx].0),
                    ::core::clone::Clone::clone(&__e[__idx].1),
                    __idx + 1 >= __len,
                ))
            } else {
                ::core::option::Option::None
            }
        });
        if let ::core::option::Option::Some((__k, __v, __last)) = __flatten_result {
            self.__flatten_map_idx += 1;
            if __last {
                self.__flatten_map_entries = ::core::option::Option::None;
            }
            self.__flatten_map_last = ::core::option::Option::Some(__v);
            return ::core::option::Option::Some((
                ::std::borrow::Cow::Owned(__k),
                self.__flatten_map_last.as_ref().unwrap() as &dyn miniserde::Serialize,
            ));
        } else if self.__flatten_map_entries.is_some() {
            self.__flatten_map_entries = ::core::option::Option::None;
        }
        let __state = self.state;
        self.state = __state + 1;
        match __state {
            #(#state_arms)*
            _ => ::core::option::Option::None,
        }
    };

    (struct_extra, init_extra, next_body)
}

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
    flatten: bool,
    skip_serializing: bool,
    skip_serializing_if: Option<syn::Path>,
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
                flatten: attrs.flatten,
                skip_serializing: attrs.skip_serializing,
                skip_serializing_if: attrs.skip_serializing_if.clone(),
            })
        })
        .collect::<Result<_>>()?;

    let has_flatten = field_info.iter().any(|f| f.flatten);

    let wrapper_generics = bound::with_lifetime_bound(&input.generics, "'__a");
    let (wrapper_impl_generics, wrapper_ty_generics, _) = wrapper_generics.split_for_impl();
    let bound = parse_quote!(miniserde::Serialize);
    let bounded_where_clause = bound::where_clause_with_bound(&input.generics, bound);

    // Generate wrapper structs for `with` fields so we can return &dyn Serialize
    let with_wrapper_defs: Vec<TokenStream> = field_info
        .iter()
        .filter(|f| f.with.is_some() && !f.skip_serializing)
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
        .filter(|f| f.with.is_some() && !f.skip_serializing)
        .map(|f| {
            let wrapper_name = format_ident!("__With_{}", f.ident);
            let field_name = format_ident!("__with_{}", f.ident);
            quote! { #field_name: #wrapper_name<'__a>, }
        })
        .collect();

    // Initializers for those extra fields
    let with_map_inits: Vec<TokenStream> = field_info
        .iter()
        .filter(|f| f.with.is_some() && !f.skip_serializing)
        .map(|f| {
            let wrapper_name = format_ident!("__With_{}", f.ident);
            let field_name = format_ident!("__with_{}", f.ident);
            let ident = f.ident;
            quote! { #field_name: #wrapper_name(&self.#ident), }
        })
        .collect();

    // Map::next() - different logic for has_flatten vs normal
    let (map_struct_extra, map_init_extra, map_next_body) = if has_flatten {
        generate_flatten_ser(&field_info)
    } else {
        let (body,) = generate_normal_ser(&field_info);
        (quote! {}, quote! {}, body)
    };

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
                        #map_init_extra
                    }))
                }
            }

            struct __Map #wrapper_impl_generics #where_clause {
                data: &'__a #ident #ty_generics,
                state: ::core::primitive::usize,
                #(#with_map_fields)*
                #map_struct_extra
            }

            impl #wrapper_impl_generics miniserde::ser::Map for __Map #wrapper_ty_generics #bounded_where_clause {
                fn next(&mut self) -> ::core::option::Option<(::std::borrow::Cow<'_, ::core::primitive::str>, &dyn miniserde::Serialize)> {
                    #map_next_body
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
