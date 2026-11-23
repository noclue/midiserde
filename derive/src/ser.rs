//! Serialization derive implementation.
//!
//! For every struct, generates:
//! - `miniserde::Serialize` via `SerializeMapBuilder::create_ser_map`
//! - `midiserde::SerializeMapBuilder` (factory for `ser::Map`)
//!
//! All flatten fields (struct and map) use `SerializeMapBuilder::create_ser_map`
//! for streaming serialization with no intermediate Value allocation.

use crate::{attr, bound, fallback};
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{parse_quote, Data, DataStruct, DeriveInput, Error, Fields, FieldsNamed, Result};

struct FieldInfo<'a> {
    ident: &'a syn::Ident,
    /// The field's own attributes, for copying lint levels onto generated code.
    attrs: &'a [syn::Attribute],
    ty: &'a syn::Type,
    json_name: String,
    rename_explicit: bool,
    with: Option<syn::Path>,
    flatten: bool,
    skip_serializing: bool,
    skip_serializing_if: Option<syn::Path>,
}

/// Generate the Map::next() body for structs without flatten.
fn generate_normal_next(field_info: &[FieldInfo]) -> TokenStream {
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
                            // `self.state` already points at the next field.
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

    quote! {
        let __state = self.state;
        self.state = __state + 1;
        match __state {
            #(#match_arms)*
            _ => ::core::option::Option::None,
        }
    }
}

/// Generate (struct_extra, init_extra, next_body) for structs with flatten.
///
/// All flatten fields (struct and map): streaming via SerializeMapBuilder.
/// Each flatten gets its own `Option<Box<dyn ser::Map + '__a>>` storage. The
/// next() body is a sequential if-chain (NOT a loop) so that borrows on
/// different storage fields never overlap.
fn generate_flatten_next(field_info: &[FieldInfo]) -> (TokenStream, TokenStream, TokenStream) {
    let visible: Vec<&FieldInfo> = field_info.iter().filter(|f| !f.skip_serializing).collect();

    let mut struct_extra_fields = vec![];
    let mut init_extra_fields = vec![];
    let mut state_blocks = vec![];
    let mut flatten_counter = 0usize;

    for (state_idx, f) in visible.iter().enumerate() {
        let next_state = state_idx + 1;

        if f.flatten {
            let flat_name = format_ident!("__flatten_{}", flatten_counter);
            flatten_counter += 1;
            let ident = f.ident;

            struct_extra_fields.push(quote! {
                #flat_name: ::core::option::Option<::std::boxed::Box<dyn miniserde::ser::Map + '__a>>,
            });
            init_extra_fields.push(quote! {
                #flat_name: ::core::option::Option::None,
            });

            let init_logic = if let Some(ref path) = f.skip_serializing_if {
                quote! {
                    if !#path(&self.data.#ident) {
                        let __d = self.data;
                        self.#flat_name = ::core::option::Option::Some(
                            midiserde::SerializeMapBuilder::create_ser_map(&__d.#ident),
                        );
                    }
                }
            } else {
                quote! {
                    let __d = self.data;
                    self.#flat_name = ::core::option::Option::Some(
                        midiserde::SerializeMapBuilder::create_ser_map(&__d.#ident),
                    );
                }
            };

            state_blocks.push(quote! {
                if self.state == #state_idx {
                    if self.#flat_name.is_none() {
                        #init_logic
                    }
                    if let ::core::option::Option::Some(ref mut __m) = self.#flat_name {
                        if let ::core::option::Option::Some(__entry) = __m.next() {
                            return ::core::option::Option::Some(__entry);
                        }
                    }
                    self.state = #next_state;
                }
            });
        } else {
            // Direct field
            let json_key = &f.json_name;
            let field_ident = f.ident;

            let return_expr = if f.with.is_some() {
                let field_name = format_ident!("__with_{}", f.ident);
                quote! {
                    return ::core::option::Option::Some((
                        ::std::borrow::Cow::Borrowed(#json_key),
                        &self.#field_name,
                    ))
                }
            } else {
                quote! {
                    return ::core::option::Option::Some((
                        ::std::borrow::Cow::Borrowed(#json_key),
                        &self.data.#field_ident,
                    ))
                }
            };

            let block = if let Some(ref path) = f.skip_serializing_if {
                quote! {
                    if self.state == #state_idx {
                        self.state = #next_state;
                        if !#path(&self.data.#field_ident) {
                            #return_expr;
                        }
                    }
                }
            } else {
                quote! {
                    if self.state == #state_idx {
                        self.state = #next_state;
                        #return_expr;
                    }
                }
            };
            state_blocks.push(block);
        }
    }

    let struct_extra = quote! { #(#struct_extra_fields)* };
    let init_extra = quote! { #(#init_extra_fields)* };

    let next_body = quote! {
        #(#state_blocks)*
        ::core::option::Option::None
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
                .map(|w| w.parse::<syn::Path>())
                .transpose()?;
            Ok(FieldInfo {
                ident: f.ident.as_ref().unwrap(),
                attrs: &f.attrs,
                ty: &f.ty,
                json_name: attrs.rename.unwrap(),
                rename_explicit: attrs.rename_explicit,
                with: with_path,
                flatten: attrs.flatten,
                skip_serializing: attrs.skip_serializing,
                skip_serializing_if: attrs.skip_serializing_if.clone(),
            })
        })
        .collect::<Result<_>>()?;

    let has_flatten = field_info.iter().any(|f| f.flatten);

    // Mistakes that released versions accepted. They warn instead of failing,
    // so existing builds keep compiling.
    let mut warnings = attr::duplicate_key_warnings(
        &input.attrs,
        field_info
            .iter()
            .filter(|f| !f.flatten && !f.skip_serializing)
            .map(|f| (f.json_name.as_str(), f.ident.span(), f.attrs)),
    );
    for f in field_info.iter().filter(|f| f.flatten) {
        if f.rename_explicit {
            warnings.push(attr::warning(
                &input.attrs,
                f.attrs,
                f.ident.span(),
                "#[mini(rename)] is ignored on a #[mini(flatten)] field; apply rename to the inner struct's fields instead. This will be an error in a future release",
            ));
        }
        if f.with.is_some() {
            warnings.push(attr::warning(
                &input.attrs,
                f.attrs,
                f.ident.span(),
                "#[mini(with)] is ignored on a #[mini(flatten)] field. This will be an error in a future release",
            ));
        }
    }

    let wrapper_generics = bound::with_lifetime_bound(&input.generics, "'__a");
    let (wrapper_impl_generics, wrapper_ty_generics, _) = wrapper_generics.split_for_impl();
    let bound = parse_quote!(miniserde::Serialize);
    let mut bounded_where_clause = bound::where_clause_with_bound(&input.generics, bound);

    for f in &field_info {
        if f.flatten {
            let ty = f.ty;
            bounded_where_clause
                .predicates
                .push(parse_quote!(#ty: midiserde::SerializeMapBuilder));
        }
    }

    // `with` wrappers. Each borrows the whole struct, like `__Map`, so it can
    // carry the struct's generics without unused parameters, and calls the
    // adapter directly so deref coercion of the field still applies.
    // `validate_skip_field` rejects `with` on skipped fields, and flatten
    // fields ignore `with` (see the warning above), so they get no wrapper.
    let with_fields: Vec<&FieldInfo> = field_info
        .iter()
        .filter(|f| f.with.is_some() && !f.flatten)
        .collect();

    let with_wrapper_defs: Vec<TokenStream> = with_fields
        .iter()
        .map(|f| {
            let wrapper_name = format_ident!("__With_{}", f.ident);
            let field = f.ident;
            let with_path = f.with.as_ref().unwrap();
            quote! {
                struct #wrapper_name #wrapper_impl_generics (&'__a #ident #ty_generics) #where_clause;
                impl #wrapper_impl_generics miniserde::Serialize for #wrapper_name #wrapper_ty_generics #bounded_where_clause {
                    fn begin(&self) -> miniserde::ser::Fragment<'_> {
                        #with_path::serialize(&self.0.#field)
                    }
                }
            }
        })
        .collect();

    let with_map_fields: Vec<TokenStream> = with_fields
        .iter()
        .map(|f| {
            let wrapper_name = format_ident!("__With_{}", f.ident);
            let field_name = format_ident!("__with_{}", f.ident);
            quote! { #field_name: #wrapper_name #wrapper_ty_generics, }
        })
        .collect();

    let with_map_inits: Vec<TokenStream> = with_fields
        .iter()
        .map(|f| {
            let wrapper_name = format_ident!("__With_{}", f.ident);
            let field_name = format_ident!("__with_{}", f.ident);
            quote! { #field_name: #wrapper_name(self), }
        })
        .collect();

    let (map_struct_extra, map_init_extra, map_next_body) = if has_flatten {
        generate_flatten_next(&field_info)
    } else {
        let body = generate_normal_next(&field_info);
        (quote! {}, quote! {}, body)
    };

    let deprecation_check = attr::with_deprecation_check(
        &input.attrs,
        // Flatten fields ignore `with`, so the adapter is not referenced.
        field_info
            .iter()
            .filter(|f| !f.flatten)
            .filter_map(|f| f.with.as_ref().map(|with| (with, f.attrs))),
    );

    Ok(quote! {
        #deprecation_check
        #(#warnings)*

        #[allow(deprecated, non_upper_case_globals, non_camel_case_types)]
        const _: () = {
            #(#with_wrapper_defs)*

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

            impl #impl_generics midiserde::SerializeMapBuilder for #ident #ty_generics #bounded_where_clause {
                fn create_ser_map(&self) -> ::std::boxed::Box<dyn miniserde::ser::Map + '_> {
                    ::std::boxed::Box::new(__Map {
                        data: self,
                        state: 0,
                        #(#with_map_inits)*
                        #map_init_extra
                    })
                }
            }

            impl #impl_generics miniserde::Serialize for #ident #ty_generics #bounded_where_clause {
                fn begin(&self) -> miniserde::ser::Fragment {
                    miniserde::ser::Fragment::Map(
                        <Self as midiserde::SerializeMapBuilder>::create_ser_map(self),
                    )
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
