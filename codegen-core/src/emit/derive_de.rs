//! Deserialize derive: keymap, flatten contracts, `make_place!`.
//!
//! Duplicate keys keep the last successful value. Missing `Option<T>` is filled
//! by `midiserde::__private::derive_default`, including aliases and generics.

use proc_macro2::TokenStream;
use quote::quote;

use super::{const_item, wire_lit, Rt};
use crate::generics::with_lifetime_bound;
use crate::names::NameGen;
use crate::plan::{FieldPlan, Plan, Reader, StructPlan};

pub fn emit(plan: &Plan, body: &StructPlan) -> TokenStream {
    let mut names = NameGen::new(plan.reserved.iter().map(String::as_str));
    let rt = Rt { krate: &plan.krate };
    let ident = &plan.ident;
    let (impl_generics, ty_generics, where_clause) = plan.generics.split_for_impl();
    let bounded = &plan.bounded_where;
    let static_where = &plan.static_where;
    let krate = &plan.krate;
    let de = rt.de();
    let de_trait = rt.de_trait();
    let result = rt.result();
    let err = rt.err();

    let lt = names.fresh_lifetime("midiserde_a");
    let wrapper = with_lifetime_bound(&plan.generics, &lt.to_string());
    let (wrapper_impl, wrapper_ty, _) = wrapper.split_for_impl();

    let place = names.fresh("MidiserdePlace");
    let keymap = names.fresh("MidiserdeKey");
    let state = names.fresh("MidiserdeState");
    let keys_field = names.fresh("midiserde_keys");
    let out = names.fresh("midiserde_out");
    let new = names.fresh("midiserde_new");
    let create = names.fresh("midiserde_create");
    let key_arg = names.fresh("midiserde_key");

    let direct: Vec<&FieldPlan> = body.fields.iter().filter(|f| !f.flatten).collect();
    // Catch-all maps accept every key, so flattened structs must see a key first.
    let mut flattened: Vec<&FieldPlan> = body.fields.iter().filter(|f| f.flatten).collect();
    flattened.sort_by_key(|field| field.flatten_is_map);

    let mut flat_fields = Vec::new();
    for field in &flattened {
        flat_fields.push((field, names.fresh("midiserde_flat")));
    }

    let keymap_direct: Vec<_> = direct
        .iter()
        .map(|field| {
            let name = &field.ident;
            let ty = &field.ty;
            quote! { #name: ::core::option::Option<#ty>, }
        })
        .collect();
    let keymap_flat: Vec<_> = flat_fields
        .iter()
        .map(|(field, fname)| {
            let ty = &field.ty;
            quote! { #fname: ::std::boxed::Box<dyn #krate::FlattenMap<#ty>>, }
        })
        .collect();

    let new_direct: Vec<_> = direct
        .iter()
        .map(|field| {
            let name = &field.ident;
            let init = &field.de.as_ref().expect("direct field").init;
            quote! { #name: #init, }
        })
        .collect();
    let new_flat: Vec<_> = flat_fields
        .iter()
        .map(|(field, fname)| {
            let ty = &field.ty;
            quote! { #fname: <#ty as #krate::FlattenDeserialize>::create_flatten_map(), }
        })
        .collect();

    let key_arms: Vec<_> = direct
        .iter()
        .filter(|field| {
            field
                .de
                .as_ref()
                .and_then(|de| de.reader.as_ref())
                .is_some()
        })
        .map(|field| {
            let name = &field.ident;
            let lit = wire_lit(&field.wire);
            let reader = field.de.as_ref().unwrap().reader.as_ref().unwrap();
            let begin = match reader {
                Reader::Adapter(path) => quote! { #path::begin(&mut self.#name) },
                Reader::Deserialize => quote! { #de_trait::begin(&mut self.#name) },
                Reader::AdapterSeen(_) | Reader::AdapterCollapse(_) => {
                    unreachable!("derive fields do not use builder slots")
                }
            };
            quote! { #lit => ::core::result::Result::Ok(#begin), }
        })
        .collect();

    let flat_checks: Vec<_> = flat_fields
        .iter()
        .map(|(_, fname)| {
            quote! {
                if self.#fname.accepts_key(#key_arg) {
                    return self.#fname.key(#key_arg);
                }
            }
        })
        .collect();
    let key_fallback = if flat_checks.is_empty() {
        quote! { _ => ::core::result::Result::Ok(<dyn #de::Visitor>::ignore()), }
    } else {
        quote! {
            #key_arg => {
                #(#flat_checks)*
                ::core::result::Result::Ok(<dyn #de::Visitor>::ignore())
            }
        }
    };

    let finish_flat: Vec<_> = flat_fields
        .iter()
        .map(|(_, fname)| quote! { self.#fname.finish()?; })
        .collect();

    let inst_direct: Vec<_> = direct
        .iter()
        .map(|field| {
            let name = &field.ident;
            let missing = &field.de.as_ref().expect("direct field").missing;
            match missing {
                crate::plan::Missing::OrElse(expr) => {
                    quote! { let #name = self.#name.take().unwrap_or_else(#expr); }
                }
                crate::plan::Missing::Error => {
                    quote! { let #name = self.#name.take().ok_or(#err)?; }
                }
                _ => unreachable!("derive missing policy"),
            }
        })
        .collect();
    let inst_flat: Vec<_> = flat_fields
        .iter()
        .map(|(field, fname)| {
            let name = &field.ident;
            quote! { let #name = self.#fname.build()?; }
        })
        .collect();
    let all_names: Vec<_> = body.fields.iter().map(|field| &field.ident).collect();

    let direct_lits: Vec<_> = direct
        .iter()
        .filter(|field| {
            field
                .de
                .as_ref()
                .and_then(|de| de.reader.as_ref())
                .is_some()
        })
        .map(|field| {
            let lit = wire_lit(&field.wire);
            quote! { #lit }
        })
        .collect();
    let accepts_flat: Vec<_> = flat_fields
        .iter()
        .map(|(_, fname)| quote! { || self.#fname.accepts_key(#key_arg) })
        .collect();
    let accepts_body = match (direct_lits.is_empty(), accepts_flat.is_empty()) {
        (true, true) => quote! { false },
        (false, true) => quote! { ::core::matches!(#key_arg, #(#direct_lits)|*) },
        (true, false) => {
            let (first, rest) = accepts_flat.split_first().unwrap();
            let first_name = &flat_fields[0].1;
            // `first` is `|| self.flat.accepts_key`. Use the first call alone.
            let _ = first;
            quote! { self.#first_name.accepts_key(#key_arg) #(#rest)* }
        }
        (false, false) => {
            quote! { ::core::matches!(#key_arg, #(#direct_lits)|*) #(#accepts_flat)* }
        }
    };

    let body_tokens = quote! {
        #krate::protocol::make_place!(#place);

        struct #keymap #impl_generics #where_clause {
            #(#keymap_direct)*
            #(#keymap_flat)*
        }

        impl #impl_generics #keymap #ty_generics #bounded {
            fn #new() -> Self {
                Self {
                    #(#new_direct)*
                    #(#new_flat)*
                }
            }

            fn #create(&mut self) -> #result<#ident #ty_generics> {
                #(#inst_direct)*
                #(#inst_flat)*
                ::core::result::Result::Ok(#ident {
                    #(#all_names,)*
                })
            }
        }

        impl #impl_generics #de::Map for #keymap #ty_generics #bounded {
            fn key(&mut self, #key_arg: &::core::primitive::str) -> #result<&mut dyn #de::Visitor> {
                match #key_arg {
                    #(#key_arms)*
                    #key_fallback
                }
            }

            fn finish(&mut self) -> #result<()> {
                #(#finish_flat)*
                ::core::result::Result::Ok(())
            }
        }

        impl #impl_generics #krate::FlattenMap<#ident #ty_generics> for #keymap #ty_generics #bounded {
            fn accepts_key(&self, #key_arg: &::core::primitive::str) -> ::core::primitive::bool {
                #accepts_body
            }

            fn build(&mut self) -> #result<#ident #ty_generics> {
                self.#create()
            }
        }

        impl #impl_generics #krate::FlattenDeserialize for #ident #ty_generics #static_where {
            fn create_flatten_map() -> ::std::boxed::Box<dyn #krate::FlattenMap<Self>> {
                ::std::boxed::Box::new(#keymap::#new())
            }
        }

        impl #impl_generics #de_trait for #ident #ty_generics #bounded {
            fn begin(#out: &mut ::core::option::Option<Self>) -> &mut dyn #de::Visitor {
                #place::new(#out)
            }
        }

        impl #impl_generics #de::Visitor for #place<#ident #ty_generics> #bounded {
            fn map(&mut self) -> #result<::std::boxed::Box<dyn #de::Map + '_>> {
                ::core::result::Result::Ok(::std::boxed::Box::new(#state {
                    #keys_field: #keymap::#new(),
                    #out: &mut self.out,
                }))
            }
        }

        struct #state #wrapper_impl #where_clause {
            #keys_field: #keymap #ty_generics,
            #out: &#lt mut ::core::option::Option<#ident #ty_generics>,
        }

        impl #wrapper_impl #de::Map for #state #wrapper_ty #bounded {
            fn key(&mut self, #key_arg: &::core::primitive::str) -> #result<&mut dyn #de::Visitor> {
                self.#keys_field.key(#key_arg)
            }

            fn finish(&mut self) -> #result<()> {
                self.#keys_field.finish()?;
                *self.#out = ::core::option::Option::Some(self.#keys_field.#create()?);
                ::core::result::Result::Ok(())
            }
        }
    };

    const_item(plan.allow_deprecated, false, body_tokens)
}
