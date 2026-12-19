//! Serialize derive.
//!
//! `Serialize::begin` builds the map directly. `SerializeMapBuilder` uses the
//! same constructor. Skipped fields advance a loop instead of recursing.
//! Only flattened entries call a child's `create_ser_map`.

use proc_macro2::TokenStream;
use quote::quote;

use super::{const_item, wire_lit, Rt};
use crate::generics::{call_site_generics, with_lifetime_bound};
use crate::names::NameGen;
use crate::plan::{FieldPlan, Plan, SerPlan, StructPlan};

pub fn emit(plan: &Plan, body: &StructPlan) -> TokenStream {
    let mut names = NameGen::new(plan.reserved.iter().map(String::as_str));
    let rt = Rt { krate: &plan.krate };
    let ident = &plan.ident;
    let (impl_generics, ty_generics, where_clause) = plan.generics.split_for_impl();
    let bounded = &plan.bounded_where;
    let krate = &plan.krate;
    let ser = rt.ser();
    let ser_trait = rt.ser_trait();

    let lt = names.fresh_lifetime("midiserde_a");
    let wrapper = with_lifetime_bound(&plan.generics, &lt.to_string());
    let (wrapper_impl, wrapper_ty, _) = wrapper.split_for_impl();
    let ctor_generics = call_site_generics(&wrapper);
    let (ctor_impl, ctor_ty, ctor_where) = ctor_generics.split_for_impl();
    let mut ctor_ident = ident.clone();
    ctor_ident.set_span(proc_macro2::Span::call_site());
    let ctor_ty_generics = call_site_generics(&plan.generics);
    let (_, ctor_ty_generics, _) = ctor_ty_generics.split_for_impl();

    let map = names.fresh("MidiserdeMap");
    let data = names.fresh("midiserde_data");
    let step = names.fresh("midiserde_step");
    let ctor = names.fresh("midiserde_map");

    let visible: Vec<&FieldPlan> = body
        .fields
        .iter()
        .filter(|field| field.ser.is_some())
        .collect();
    let has_flatten = body.fields.iter().any(|field| field.flatten);

    let mut with_defs = Vec::new();
    let mut with_fields = Vec::new();
    let mut with_inits = Vec::new();
    let mut with_name = std::collections::HashMap::<String, syn::Ident>::new();
    for field in &visible {
        if let Some(SerPlan::DeriveAdapter { path, .. }) = &field.ser {
            let wrap = names.fresh("MidiserdeWith");
            let slot = names.fresh("midiserde_with");
            let field_ident = &field.ident;
            with_defs.push(quote! {
                struct #wrap #wrapper_impl (&#lt #ident #ty_generics) #where_clause;
                impl #wrapper_impl #ser_trait for #wrap #wrapper_ty #bounded {
                    fn begin(&self) -> #ser::Fragment<'_> {
                        #path::serialize(&self.0.#field_ident)
                    }
                }
            });
            with_fields.push(quote! { #slot: #wrap #wrapper_ty, });
            with_inits.push(quote! { #slot: #wrap(#data), });
            with_name.insert(field.ident.to_string(), slot);
        }
    }

    let (extra_fields, extra_inits, next_body) = if has_flatten {
        flatten_next(
            &visible,
            &SerParts {
                data: &data,
                step: &step,
                lt: &lt,
                ser: &ser,
                krate,
            },
            &with_name,
            &mut names,
        )
    } else {
        let body = plain_next(&visible, &data, &step, &with_name, &ser, &mut names);
        (TokenStream::new(), TokenStream::new(), body)
    };

    let ctor_fn = quote! {
        fn #ctor #ctor_impl (#data: &#lt #ctor_ident #ctor_ty_generics) -> #map #ctor_ty #ctor_where {
            #map {
                #data,
                #step: 0,
                #(#with_inits)*
                #extra_inits
            }
        }
    };
    let body_tokens = quote! {
        #(#with_defs)*

        struct #map #wrapper_impl #where_clause {
            #data: &#lt #ident #ty_generics,
            #step: ::core::primitive::usize,
            #(#with_fields)*
            #extra_fields
        }

        impl #wrapper_impl #ser::Map for #map #wrapper_ty #bounded {
            fn next(&mut self) -> ::core::option::Option<(::std::borrow::Cow<'_, ::core::primitive::str>, &dyn #ser_trait)> {
                #next_body
            }
        }

        #ctor_fn

        impl #impl_generics #krate::SerializeMapBuilder for #ident #ty_generics #bounded {
            fn create_ser_map(&self) -> ::std::boxed::Box<dyn #ser::Map + '_> {
                ::std::boxed::Box::new(#ctor(self))
            }
        }

        impl #impl_generics #ser_trait for #ident #ty_generics #bounded {
            fn begin(&self) -> #ser::Fragment<'_> {
                #ser::Fragment::Map(::std::boxed::Box::new(#ctor(self)))
            }
        }
    };

    const_item(plan.allow_deprecated, true, body_tokens)
}

fn plain_next(
    visible: &[&FieldPlan],
    data: &syn::Ident,
    step: &syn::Ident,
    with_name: &std::collections::HashMap<String, syn::Ident>,
    ser: &TokenStream,
    names: &mut NameGen,
) -> TokenStream {
    let count = visible.len();
    let arms: Vec<_> = visible
        .iter()
        .enumerate()
        .map(|(index, field)| {
            let yield_value = yield_direct(field, data, with_name, ser);
            match skip_if(field) {
                Some(path) => {
                    let field_ident = &field.ident;
                    quote! {
                        #index => {
                            if #path(&self.#data.#field_ident) {
                                continue;
                            }
                            return #yield_value;
                        }
                    }
                }
                None => quote! {
                    #index => { return #yield_value; }
                },
            }
        })
        .collect();
    let at = names.fresh("midiserde_at");
    quote! {
        loop {
            let #at = self.#step;
            if #at >= #count {
                return ::core::option::Option::None;
            }
            self.#step = #at + 1;
            match #at {
                #(#arms)*
                _ => return ::core::option::Option::None,
            }
        }
    }
}

fn skip_if(field: &FieldPlan) -> Option<&syn::Path> {
    match &field.ser {
        Some(SerPlan::SkipIf(path)) => Some(path),
        Some(SerPlan::DeriveAdapter {
            skip_if: Some(path),
            ..
        }) => Some(path),
        _ => None,
    }
}

fn yield_direct(
    field: &FieldPlan,
    data: &syn::Ident,
    with_name: &std::collections::HashMap<String, syn::Ident>,
    _ser: &TokenStream,
) -> TokenStream {
    let lit = wire_lit(&field.wire);
    let field_ident = &field.ident;
    if let Some(slot) = with_name.get(&field.ident.to_string()) {
        quote! {
            ::core::option::Option::Some((
                ::std::borrow::Cow::Borrowed(#lit),
                &self.#slot,
            ))
        }
    } else {
        quote! {
            ::core::option::Option::Some((
                ::std::borrow::Cow::Borrowed(#lit),
                &self.#data.#field_ident,
            ))
        }
    }
}

struct SerParts<'a> {
    data: &'a syn::Ident,
    step: &'a syn::Ident,
    lt: &'a syn::Lifetime,
    ser: &'a TokenStream,
    krate: &'a syn::Path,
}

fn flatten_next(
    visible: &[&FieldPlan],
    parts: &SerParts<'_>,
    with_name: &std::collections::HashMap<String, syn::Ident>,
    names: &mut NameGen,
) -> (TokenStream, TokenStream, TokenStream) {
    let data = parts.data;
    let step = parts.step;
    let lt = parts.lt;
    let ser = parts.ser;
    let krate = parts.krate;
    let mut extra_fields = Vec::new();
    let mut extra_inits = Vec::new();
    let mut blocks = Vec::new();
    let mut flat_slots = std::collections::HashMap::<String, syn::Ident>::new();

    for (index, field) in visible.iter().enumerate() {
        let next = index + 1;
        if field.flatten {
            let slot = names.fresh("midiserde_flat");
            let field_ident = &field.ident;
            extra_fields.push(quote! {
                #slot: ::core::option::Option<::std::boxed::Box<dyn #ser::Map + #lt>>,
            });
            extra_inits.push(quote! { #slot: ::core::option::Option::None, });
            let borrow = names.fresh("midiserde_borrow");
            let child = names.fresh("midiserde_child");
            let entry = names.fresh("midiserde_entry");
            let skip = match &field.ser {
                Some(SerPlan::Flatten {
                    skip_if: Some(path),
                }) => quote! {
                    if !#path(&self.#data.#field_ident) {
                        let #borrow = self.#data;
                        self.#slot = ::core::option::Option::Some(
                            #krate::SerializeMapBuilder::create_ser_map(&#borrow.#field_ident),
                        );
                    }
                },
                _ => quote! {
                    let #borrow = self.#data;
                    self.#slot = ::core::option::Option::Some(
                        #krate::SerializeMapBuilder::create_ser_map(&#borrow.#field_ident),
                    );
                },
            };
            blocks.push(quote! {
                if self.#step == #index {
                    if self.#slot.is_none() {
                        #skip
                    }
                    if let ::core::option::Option::Some(ref mut #child) = self.#slot {
                        if let ::core::option::Option::Some(#entry) = #child.next() {
                            return ::core::option::Option::Some(#entry);
                        }
                    }
                    self.#step = #next;
                }
            });
            flat_slots.insert(field.ident.to_string(), slot);
        } else {
            let yield_value = yield_direct(field, data, with_name, ser);
            let field_ident = &field.ident;
            let block = match skip_if(field) {
                Some(path) => quote! {
                    if self.#step == #index {
                        self.#step = #next;
                        if !#path(&self.#data.#field_ident) {
                            return #yield_value;
                        }
                    }
                },
                None => quote! {
                    if self.#step == #index {
                        self.#step = #next;
                        return #yield_value;
                    }
                },
            };
            blocks.push(block);
        }
    }

    let _ = flat_slots;
    let extra_fields = quote! { #(#extra_fields)* };
    let extra_inits = quote! { #(#extra_inits)* };
    let next_body = quote! {
        #(#blocks)*
        ::core::option::Option::None
    };
    (extra_fields, extra_inits, next_body)
}
