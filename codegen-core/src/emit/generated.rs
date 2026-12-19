//! Builder output: explicit presence, rejected duplicates, optional capture.
//!
//! No flatten traits and no `derive_default`. Inactive directions emit nothing.

use proc_macro2::TokenStream;
use quote::quote;
use syn::Ident;

use super::{const_item, wire_lit, Rt};
use crate::names::NameGen;
use crate::plan::{
    DePlan, DeSlot, Duplicates, FieldPlan, Missing, Plan, Reader, SerPlan, StructPlan,
    UnknownFieldsPlan,
};

const CHUNK: usize = 6;

struct SeenNames {
    kind: Ident,
    place: Ident,
    delegate: Ident,
}

pub fn emit(plan: &Plan, body: &StructPlan) -> TokenStream {
    let mut names = NameGen::new(plan.reserved.iter().map(String::as_str));
    let rt = Rt { krate: &plan.krate };
    let mut items = TokenStream::new();
    if plan.direction.deserialize() {
        items.extend(emit_de(plan, body, &rt, &mut names));
    }
    if plan.direction.serialize() {
        items.extend(emit_ser(plan, body, &rt, &mut names));
    }
    const_item(false, false, items)
}

fn emit_de(plan: &Plan, body: &StructPlan, rt: &Rt, names: &mut NameGen) -> TokenStream {
    let ident = &plan.ident;
    let krate = &plan.krate;
    let de = rt.de();
    let de_trait = rt.de_trait();
    let result = rt.result();
    let err = rt.err();
    let value = rt.value();
    let lt = names.fresh_lifetime("midiserde_a");
    let place = names.fresh("MidiserdePlace");
    let read = names.fresh("MidiserdeRead");
    let out = names.fresh("midiserde_out");
    let key = names.fresh("midiserde_key");

    let mut seen = Vec::new();
    for (index, field) in body.fields.iter().enumerate() {
        if matches!(
            field.de.as_ref().and_then(|de| de.reader.as_ref()),
            Some(Reader::AdapterCollapse(_))
        ) {
            seen.push((
                index,
                SeenNames {
                    kind: names.fresh("MidiserdeSeen"),
                    place: names.fresh("MidiserdeSeenPlace"),
                    delegate: names.fresh("midiserde_delegate"),
                },
            ));
        }
    }
    let seen_items: Vec<_> = seen
        .iter()
        .map(|(index, seen_names)| seen_item(&body.fields[*index], seen_names, rt, krate, names))
        .collect();

    let capture = match &body.unknown {
        UnknownFieldsPlan::Capture(name) => Some(name),
        _ => None,
    };
    let pending = capture.as_ref().map(|_| names.fresh("midiserde_pending"));
    let flush_name = capture.as_ref().map(|_| names.fresh("midiserde_flush"));

    let slot_fields: Vec<_> = body
        .fields
        .iter()
        .enumerate()
        .map(|(index, field)| {
            let de_plan = field.de.as_ref().expect("deserialize field");
            let name = &field.ident;
            let ty = slot_ty(&field.ty, de_plan, seen_for(&seen, index));
            quote! { #name: #ty, }
        })
        .collect();
    let slot_inits: Vec<_> = body
        .fields
        .iter()
        .map(|field| {
            let name = &field.ident;
            let init = &field.de.as_ref().expect("deserialize field").init;
            quote! { #name: #init, }
        })
        .collect();
    let extra_field = capture.as_ref().map(|cap| {
        quote! { #cap: ::std::collections::BTreeMap<::std::string::String, #value>, }
    });
    let extra_init = capture
        .as_ref()
        .map(|cap| quote! { #cap: ::std::collections::BTreeMap::new(), });
    let pending_field = pending.as_ref().map(|pending| {
        quote! {
            #pending: ::core::option::Option<(
                ::std::string::String,
                ::core::option::Option<#value>,
            )>,
        }
    });
    let pending_init = pending
        .as_ref()
        .map(|pending| quote! { #pending: ::core::option::Option::None, });

    let flush_fn = match (&flush_name, &pending, &capture) {
        (Some(flush), Some(pending), Some(cap)) => {
            let pending_key = names.fresh("midiserde_k");
            let pending_slot = names.fresh("midiserde_slot");
            quote! {
                fn #flush(&mut self) -> #result<()> {
                    if let ::core::option::Option::Some((#pending_key, #pending_slot)) = self.#pending.take()
                    {
                        self.#cap.insert(#pending_key, #pending_slot.ok_or(#err)?);
                    }
                    ::core::result::Result::Ok(())
                }
            }
        }
        _ => TokenStream::new(),
    };
    let flush_call = flush_name.as_ref().map(|flush| quote! { self.#flush()?; });

    let entry = names.fresh("midiserde_keys");
    let key_fns = key_methods(body, &entry, &key, &seen, pending.as_ref(), rt, names);

    let finish_fields: Vec<_> = body
        .fields
        .iter()
        .enumerate()
        .map(|(index, field)| {
            let name = &field.ident;
            let expr = finish_expr(field, seen_for(&seen, index), &err, names);
            quote! { #name: #expr, }
        })
        .collect();
    let finish_extra = capture
        .as_ref()
        .map(|cap| quote! { #cap: ::core::mem::take(&mut self.#cap), });

    quote! {
        #(#seen_items)*
        #krate::protocol::make_place!(#place);

        impl #de_trait for #ident {
            fn begin(#out: &mut ::core::option::Option<Self>) -> &mut dyn #de::Visitor {
                #place::new(#out)
            }
        }

        impl #de::Visitor for #place<#ident> {
            fn map(&mut self) -> #result<::std::boxed::Box<dyn #de::Map + '_>> {
                ::core::result::Result::Ok(::std::boxed::Box::new(#read {
                    #out: &mut self.out,
                    #(#slot_inits)*
                    #extra_init
                    #pending_init
                }))
            }
        }

        struct #read<#lt> {
            #out: &#lt mut ::core::option::Option<#ident>,
            #(#slot_fields)*
            #extra_field
            #pending_field
        }

        impl<#lt> #read<#lt> {
            #flush_fn
            #key_fns
        }

        impl<#lt> #de::Map for #read<#lt> {
            fn key(&mut self, #key: &::core::primitive::str) -> #result<&mut dyn #de::Visitor> {
                #flush_call
                self.#entry(#key)
            }

            fn finish(&mut self) -> #result<()> {
                #flush_call
                *self.#out = ::core::option::Option::Some(#ident {
                    #(#finish_fields)*
                    #finish_extra
                });
                ::core::result::Result::Ok(())
            }
        }
    }
}

fn seen_for(seen: &[(usize, SeenNames)], index: usize) -> Option<&SeenNames> {
    seen.iter()
        .find(|(at, _)| *at == index)
        .map(|(_, names)| names)
}

fn slot_ty(ty: &syn::Type, de: &DePlan, seen: Option<&SeenNames>) -> TokenStream {
    match de.slot {
        DeSlot::Plain => quote! { ::core::option::Option<#ty> },
        DeSlot::Double => quote! { ::core::option::Option<::core::option::Option<#ty>> },
        DeSlot::Seen => {
            let kind = &seen.expect("seen slot").kind;
            quote! { ::core::option::Option<#kind<#ty>> }
        }
    }
}

fn seen_item(
    field: &FieldPlan,
    seen: &SeenNames,
    rt: &Rt,
    krate: &syn::Path,
    names: &mut NameGen,
) -> TokenStream {
    let kind = &seen.kind;
    let place = &seen.place;
    let delegate = &seen.delegate;
    let ty = &field.ty;
    let path = match field.de.as_ref().and_then(|de| de.reader.as_ref()) {
        Some(Reader::AdapterCollapse(path)) => path,
        _ => unreachable!("seen reader"),
    };
    let de = rt.de();
    let result = rt.result();
    let flag = names.fresh("midiserde_b");
    let text = names.fresh("midiserde_s");
    let signed = names.fresh("midiserde_n");
    let unsigned = names.fresh("midiserde_n");
    let float = names.fresh("midiserde_n");
    let inner = names.fresh("midiserde_inner");
    quote! {
        enum #kind<__T> {
            Null,
            Reading(::core::option::Option<__T>),
        }
        #krate::protocol::make_place!(#place);
        impl #de::Visitor for #place<#kind<#ty>> {
            fn null(&mut self) -> #result<()> {
                self.out = ::core::option::Option::Some(#kind::Null);
                ::core::result::Result::Ok(())
            }
            fn boolean(&mut self, #flag: ::core::primitive::bool) -> #result<()> {
                self.#delegate().boolean(#flag)
            }
            fn string(&mut self, #text: &::core::primitive::str) -> #result<()> {
                self.#delegate().string(#text)
            }
            fn negative(&mut self, #signed: ::core::primitive::i64) -> #result<()> {
                self.#delegate().negative(#signed)
            }
            fn nonnegative(&mut self, #unsigned: ::core::primitive::u64) -> #result<()> {
                self.#delegate().nonnegative(#unsigned)
            }
            fn float(&mut self, #float: ::core::primitive::f64) -> #result<()> {
                self.#delegate().float(#float)
            }
            fn seq(&mut self) -> #result<::std::boxed::Box<dyn #de::Seq + '_>> {
                self.#delegate().seq()
            }
            fn map(&mut self) -> #result<::std::boxed::Box<dyn #de::Map + '_>> {
                self.#delegate().map()
            }
        }
        impl #place<#kind<#ty>> {
            fn #delegate(&mut self) -> &mut dyn #de::Visitor {
                match self.out.insert(#kind::Reading(::core::option::Option::None)) {
                    #kind::Reading(#inner) => #path::begin(#inner),
                    #kind::Null => ::core::unreachable!(),
                }
            }
        }
    }
}

fn finish_expr(
    field: &FieldPlan,
    seen: Option<&SeenNames>,
    err: &TokenStream,
    names: &mut NameGen,
) -> TokenStream {
    let name = &field.ident;
    let value = names.fresh("midiserde_value");
    match &field.de.as_ref().expect("deserialize field").missing {
        Missing::Error => quote! { self.#name.take().ok_or(#err)? },
        Missing::Keep => quote! { self.#name.take() },
        Missing::Flatten => quote! { self.#name.take().flatten() },
        Missing::OrElse(expr) => quote! { self.#name.take().unwrap_or_else(#expr) },
        Missing::AdapterRequired => quote! {
            self.#name
                .take()
                .and_then(|#value| #value)
                .ok_or(#err)?
        },
        Missing::AdapterOptional => quote! {
            match self.#name.take() {
                ::core::option::Option::None => ::core::option::Option::None,
                ::core::option::Option::Some(#value) => {
                    ::core::option::Option::Some(#value.ok_or(#err)?)
                }
            }
        },
        Missing::SeenAdapter => {
            let kind = &seen.expect("seen finish").kind;
            quote! {
                match self.#name.take() {
                    ::core::option::Option::None
                    | ::core::option::Option::Some(#kind::Null) => ::core::option::Option::None,
                    ::core::option::Option::Some(#kind::Reading(#value)) => {
                        ::core::option::Option::Some(#value.ok_or(#err)?)
                    }
                }
            }
        }
    }
}

fn key_methods(
    body: &StructPlan,
    entry: &Ident,
    key: &Ident,
    seen: &[(usize, SeenNames)],
    pending: Option<&Ident>,
    rt: &Rt,
    names: &mut NameGen,
) -> TokenStream {
    let de = rt.de();
    let de_trait = rt.de_trait();
    let result = rt.result();
    let err = rt.err();
    let groups: Vec<Vec<TokenStream>> = body
        .fields
        .iter()
        .enumerate()
        .filter_map(|(index, field)| {
            let reader = field.de.as_ref().and_then(|de| de.reader.as_ref())?;
            Some(key_arms(
                field,
                reader,
                seen_for(seen, index),
                body.duplicates,
                &de_trait,
                &err,
            ))
        })
        .collect();
    if groups.is_empty() {
        let unknown = unknown_arm(body, key, pending, &de, &de_trait, &err, names);
        return quote! {
            fn #entry(&mut self, #key: &::core::primitive::str) -> #result<&mut dyn #de::Visitor> {
                match #key {
                    #unknown
                }
            }
        };
    }
    let unknown = unknown_arm(body, key, pending, &de, &de_trait, &err, names);
    let unknown_value = unknown_expr(body, key, pending, &de, &de_trait, &err, names);
    if groups.len() <= CHUNK {
        let arms: Vec<&TokenStream> = groups
            .iter()
            .flat_map(|field_arms| field_arms.iter())
            .collect();
        return quote! {
            fn #entry(&mut self, #key: &::core::primitive::str) -> #result<&mut dyn #de::Visitor> {
                match #key {
                    #(#arms)*
                    #unknown
                }
            }
        };
    }

    let readable: Vec<&FieldPlan> = body
        .fields
        .iter()
        .filter(|field| {
            field
                .de
                .as_ref()
                .and_then(|de| de.reader.as_ref())
                .is_some()
        })
        .collect();
    let mut ranked: Vec<(String, usize)> = readable
        .iter()
        .enumerate()
        .map(|(slot, field)| (field.wire.clone(), slot))
        .collect();
    ranked.sort_by(|left, right| left.0.cmp(&right.0));
    let table: Vec<TokenStream> = ranked
        .iter()
        .map(|(wire, slot)| {
            let lit = wire_lit(wire);
            quote! { (#lit, #slot) }
        })
        .collect();
    let slot_fn = names.fresh("midiserde_slot");
    let slot = names.fresh("midiserde_slot");
    let chunks: Vec<&[Vec<TokenStream>]> = groups.chunks(CHUNK).collect();
    let mut leaves = Vec::new();
    let mut fns = Vec::new();
    for chunk in &chunks {
        let leaf = names.fresh("midiserde_keys");
        let arms: Vec<&TokenStream> = chunk
            .iter()
            .flat_map(|field_arms| field_arms.iter())
            .collect();
        fns.push(quote! {
            fn #leaf(&mut self, #key: &::core::primitive::str) -> #result<&mut dyn #de::Visitor> {
                match #key {
                    #(#arms)*
                    #unknown
                }
            }
        });
        leaves.push(leaf);
    }
    let (dispatch, dispatch_fns) = index_tree(
        &leaves,
        &slot,
        names,
        "midiserde_keys",
        quote! { &mut self },
        quote! {
            #result<&mut dyn #de::Visitor>
        },
    );
    fns.push(dispatch_fns);
    let probe = names.fresh("midiserde_probe");
    let at = names.fresh("midiserde_at");
    quote! {
        fn #slot_fn(#key: &::core::primitive::str) -> ::core::option::Option<::core::primitive::usize> {
            const KEYS: &[( &::core::primitive::str, ::core::primitive::usize)] = &[#(#table),*];
            match KEYS.binary_search_by(|#probe| #probe.0.cmp(#key)) {
                ::core::result::Result::Ok(ref #at) => {
                    ::core::option::Option::Some(KEYS[*#at].1)
                }
                ::core::result::Result::Err(_) => ::core::option::Option::None,
            }
        }
        #(#fns)*
        fn #entry(&mut self, #key: &::core::primitive::str) -> #result<&mut dyn #de::Visitor> {
            match Self::#slot_fn(#key) {
                ::core::option::Option::Some(ref #slot) => self.#dispatch(*#slot, #key),
                ::core::option::Option::None => #unknown_value,
            }
        }
    }
}

fn key_arms(
    field: &FieldPlan,
    reader: &Reader,
    seen: Option<&SeenNames>,
    duplicates: Duplicates,
    de_trait: &TokenStream,
    err: &TokenStream,
) -> Vec<TokenStream> {
    let name = &field.ident;
    let lit = wire_lit(&field.wire);
    let begin = match reader {
        Reader::Deserialize => quote! { #de_trait::begin(&mut self.#name) },
        Reader::Adapter(path) => quote! { #path::begin(&mut self.#name) },
        Reader::AdapterSeen(path) => {
            quote! { #path::begin(self.#name.insert(::core::option::Option::None)) }
        }
        Reader::AdapterCollapse(_) => {
            let place = &seen.expect("collapse place").place;
            quote! { #place::new(&mut self.#name) }
        }
    };
    match duplicates {
        Duplicates::Reject => vec![
            quote! { #lit if self.#name.is_none() => ::core::result::Result::Ok(#begin), },
            quote! { #lit => ::core::result::Result::Err(#err), },
        ],
        Duplicates::LastWins => {
            vec![quote! { #lit => ::core::result::Result::Ok(#begin), }]
        }
    }
}

fn unknown_expr(
    body: &StructPlan,
    key: &Ident,
    pending: Option<&Ident>,
    de: &TokenStream,
    de_trait: &TokenStream,
    err: &TokenStream,
    names: &mut NameGen,
) -> TokenStream {
    match &body.unknown {
        UnknownFieldsPlan::Ignore => {
            quote! { ::core::result::Result::Ok(<dyn #de::Visitor>::ignore()) }
        }
        UnknownFieldsPlan::Reject => quote! { ::core::result::Result::Err(#err) },
        UnknownFieldsPlan::Capture(_) => {
            let pending = pending.expect("capture pending");
            let slot = names.fresh("midiserde_slot");
            quote! {
                {
                    let (_, #slot) = self.#pending.insert((
                        #key.to_owned(),
                        ::core::option::Option::None,
                    ));
                    ::core::result::Result::Ok(#de_trait::begin(#slot))
                }
            }
        }
    }
}

fn unknown_arm(
    body: &StructPlan,
    key: &Ident,
    pending: Option<&Ident>,
    de: &TokenStream,
    de_trait: &TokenStream,
    err: &TokenStream,
    names: &mut NameGen,
) -> TokenStream {
    match &body.unknown {
        UnknownFieldsPlan::Ignore => {
            quote! { _ => ::core::result::Result::Ok(<dyn #de::Visitor>::ignore()), }
        }
        UnknownFieldsPlan::Reject => quote! { _ => ::core::result::Result::Err(#err), },
        UnknownFieldsPlan::Capture(_) => {
            let pending = pending.expect("capture pending");
            let slot = names.fresh("midiserde_slot");
            quote! {
                _ => {
                    let (_, #slot) = self.#pending.insert((
                        #key.to_owned(),
                        ::core::option::Option::None,
                    ));
                    ::core::result::Result::Ok(#de_trait::begin(#slot))
                }
            }
        }
    }
}

fn emit_ser(plan: &Plan, body: &StructPlan, rt: &Rt, names: &mut NameGen) -> TokenStream {
    let ident = &plan.ident;
    let ser = rt.ser();
    let ser_trait = rt.ser_trait();
    let lt = names.fresh_lifetime("midiserde_b");
    let map = names.fresh("MidiserdeMap");
    let step = names.fresh("midiserde_step");
    let index = names.fresh("midiserde_index");

    let visible: Vec<&FieldPlan> = body
        .fields
        .iter()
        .filter(|field| field.ser.is_some())
        .collect();
    let needs_data = visible.iter().any(|field| {
        matches!(
            field.ser,
            Some(SerPlan::Always | SerPlan::Optional { .. } | SerPlan::SkipIf(_))
        )
    });
    let data = needs_data.then(|| names.fresh("midiserde_data"));

    let mut wrapper_defs = Vec::new();
    let mut wrapper_of = Vec::new();
    for field in &visible {
        let path = match field.ser.as_ref() {
            Some(SerPlan::AdapterRequired(path) | SerPlan::AdapterOptional { path, .. }) => path,
            _ => continue,
        };
        let wrap = names.fresh("MidiserdeWith");
        let slot = names.fresh("midiserde_with");
        let field_ident = &field.ident;
        let optional = matches!(field.ser, Some(SerPlan::AdapterOptional { .. }));
        let begin = if optional {
            let value = names.fresh("midiserde_value");
            quote! {
                match self.0.#field_ident.as_ref() {
                    ::core::option::Option::Some(#value) => #path::serialize(#value),
                    ::core::option::Option::None => #ser::Fragment::Null,
                }
            }
        } else {
            quote! { #path::serialize(&self.0.#field_ident) }
        };
        wrapper_defs.push(quote! {
            struct #wrap<#lt>(&#lt #ident);
            impl<#lt> #ser_trait for #wrap<#lt> {
                fn begin(&self) -> #ser::Fragment<'_> {
                    #begin
                }
            }
        });
        wrapper_of.push((field.ident.to_string(), wrap, slot));
    }

    let capture = match &body.unknown {
        UnknownFieldsPlan::Capture(name) => Some(name),
        _ => None,
    };
    let iter = capture.as_ref().map(|_| names.fresh("midiserde_extra"));
    let value = rt.value();

    let mut map_fields = Vec::new();
    let mut map_inits = Vec::new();
    if let Some(data) = &data {
        map_fields.push(quote! { #data: &#lt #ident, });
        map_inits.push(quote! { #data: self, });
    }
    if !visible.is_empty() {
        map_fields.push(quote! { #step: ::core::primitive::usize, });
        map_inits.push(quote! { #step: 0, });
    }
    for (_, wrap, slot) in &wrapper_of {
        map_fields.push(quote! { #slot: #wrap<#lt>, });
        map_inits.push(quote! { #slot: #wrap(self), });
    }
    if let (Some(cap), Some(iter)) = (capture, &iter) {
        map_fields.push(quote! {
            #iter: ::std::collections::btree_map::Iter<#lt, ::std::string::String, #value>,
        });
        map_inits.push(quote! { #iter: self.#cap.iter(), });
    }

    let steps_entry = names.fresh("midiserde_steps");
    let ready_entry = names.fresh("midiserde_ready");
    let step_fns = if visible.is_empty() {
        TokenStream::new()
    } else {
        step_methods(
            &visible,
            (&steps_entry, &ready_entry),
            &index,
            data.as_ref(),
            &wrapper_of,
            &ser_trait,
            names,
        )
    };
    let reserved = names.fresh("midiserde_reserved");
    let reserved_fn = if capture.is_some() {
        reserved_fn(&reserved, &visible, names)
    } else {
        TokenStream::new()
    };
    let count = visible.len();
    let known = if visible.is_empty() {
        TokenStream::new()
    } else {
        quote! {
            loop {
                let #index = self.#step;
                if #index >= #count {
                    break;
                }
                self.#step = #index + 1;
                if self.#ready_entry(#index) {
                    return self.#steps_entry(#index);
                }
            }
        }
    };
    let extras = match (capture, &iter) {
        (Some(_), Some(iter)) => {
            let extra_key = names.fresh("midiserde_k");
            let extra_value = names.fresh("midiserde_v");
            quote! {
                for (#extra_key, #extra_value) in self.#iter.by_ref() {
                    if !#reserved(#extra_key) {
                        return ::core::option::Option::Some((
                            ::std::borrow::Cow::Borrowed(#extra_key),
                            #extra_value,
                        ));
                    }
                }
            }
        }
        _ => TokenStream::new(),
    };

    let map_struct = if map_fields.is_empty() {
        quote! { struct #map; }
    } else {
        quote! {
            struct #map<#lt> {
                #(#map_fields)*
            }
        }
    };
    let constructed = if map_inits.is_empty() {
        quote! { #map }
    } else {
        quote! { #map { #(#map_inits)* } }
    };
    let map_impl_generics = if map_fields.is_empty() {
        TokenStream::new()
    } else {
        quote! { <#lt> }
    };
    let map_ty = if map_fields.is_empty() {
        quote! { #map }
    } else {
        quote! { #map<#lt> }
    };
    let inherent = if visible.is_empty() {
        TokenStream::new()
    } else if map_fields.is_empty() {
        quote! { impl #map { #step_fns } }
    } else {
        quote! { impl<#lt> #map<#lt> { #step_fns } }
    };

    quote! {
        #(#wrapper_defs)*
        #reserved_fn
        #map_struct
        #inherent
        impl #map_impl_generics #ser::Map for #map_ty {
            fn next(
                &mut self,
            ) -> ::core::option::Option<(
                ::std::borrow::Cow<'_, ::core::primitive::str>,
                &dyn #ser_trait,
            )> {
                #known
                #extras
                ::core::option::Option::None
            }
        }
        impl #ser_trait for #ident {
            fn begin(&self) -> #ser::Fragment<'_> {
                #ser::Fragment::Map(::std::boxed::Box::new(#constructed))
            }
        }
    }
}

fn step_methods(
    visible: &[&FieldPlan],
    names_in: (&Ident, &Ident),
    index: &Ident,
    data: Option<&Ident>,
    wrappers: &[(String, Ident, Ident)],
    ser_trait: &TokenStream,
    names: &mut NameGen,
) -> TokenStream {
    let (entry, ready) = names_in;
    let indexed: Vec<(usize, &FieldPlan)> = visible.iter().copied().enumerate().collect();
    let groups: Vec<Vec<(usize, &FieldPlan)>> =
        indexed.chunks(CHUNK).map(|chunk| chunk.to_vec()).collect();
    let mut pair_leaves = Vec::new();
    let mut ready_leaves = Vec::new();
    let mut fns = Vec::new();
    for group in &groups {
        let pair_name = if groups.len() == 1 {
            entry.clone()
        } else {
            names.fresh("midiserde_steps")
        };
        let ready_name = if groups.len() == 1 {
            ready.clone()
        } else {
            names.fresh("midiserde_ready")
        };
        let pair_arms: Vec<_> = group
            .iter()
            .map(|(step, field)| {
                let body = step_body(field, data, wrappers, names);
                quote! { #step => #body, }
            })
            .collect();
        let ready_arms: Vec<_> = group
            .iter()
            .map(|(step, field)| {
                let body = ready_body(field, data, wrappers);
                (*step, body)
            })
            .collect();
        let pair_tail = quote! { _ => ::core::option::Option::None, };
        let ready_tail = quote! { _ => false, };
        let ready_fn = ready_fn(&ready_name, index, &ready_arms, true, &ready_tail);
        fns.push(quote! {
            #ready_fn
            fn #pair_name(
                &self,
                #index: ::core::primitive::usize,
            ) -> ::core::option::Option<(
                ::std::borrow::Cow<'_, ::core::primitive::str>,
                &dyn #ser_trait,
            )> {
                match #index {
                    #(#pair_arms)*
                    #pair_tail
                }
            }
        });
        pair_leaves.push(pair_name);
        ready_leaves.push(ready_name);
    }
    if groups.len() > 1 {
        let (ready_root, ready_fns) = range_tree(
            ready,
            &ready_leaves,
            index,
            names,
            "midiserde_ready",
            quote! { ::core::primitive::bool },
        );
        let (pair_root, pair_fns) = range_tree(
            entry,
            &pair_leaves,
            index,
            names,
            "midiserde_steps",
            quote! {
                ::core::option::Option<(
                    ::std::borrow::Cow<'_, ::core::primitive::str>,
                    &dyn #ser_trait,
                )>
            },
        );
        let _ = (ready_root, pair_root);
        fns.push(ready_fns);
        fns.push(pair_fns);
    }
    quote! { #(#fns)* }
}

struct IndexTree<'a> {
    leaves: &'a [Ident],
    slot: &'a Ident,
    prefix: &'a str,
    receiver: &'a TokenStream,
    ret: &'a TokenStream,
}

fn index_tree(
    leaves: &[Ident],
    slot: &Ident,
    names: &mut NameGen,
    prefix: &str,
    receiver: TokenStream,
    ret: TokenStream,
) -> (Ident, TokenStream) {
    let tree = IndexTree {
        leaves,
        slot,
        prefix,
        receiver: &receiver,
        ret: &ret,
    };
    let (name, fns, _) = index_tree_range(&tree, 0, leaves.len(), names);
    (name, fns)
}

fn index_tree_range(
    tree: &IndexTree<'_>,
    start: usize,
    end: usize,
    names: &mut NameGen,
) -> (Ident, TokenStream, bool) {
    if end - start == 1 {
        return (tree.leaves[start].clone(), TokenStream::new(), true);
    }
    let mid = start + (end - start) / 2;
    let (left, left_fns, left_leaf) = index_tree_range(tree, start, mid, names);
    let (right, right_fns, right_leaf) = index_tree_range(tree, mid, end, names);
    let name = names.fresh(tree.prefix);
    let boundary = mid * CHUNK;
    let key = names.fresh("midiserde_key");
    let slot = tree.slot;
    let receiver = tree.receiver;
    let ret = tree.ret;
    let left_call = if left_leaf {
        quote! { self.#left(#key) }
    } else {
        quote! { self.#left(#slot, #key) }
    };
    let right_call = if right_leaf {
        quote! { self.#right(#key) }
    } else {
        quote! { self.#right(#slot, #key) }
    };
    let fun = quote! {
        fn #name(#receiver, #slot: ::core::primitive::usize, #key: &::core::primitive::str) -> #ret {
            if #slot < #boundary {
                #left_call
            } else {
                #right_call
            }
        }
    };
    (name, quote! { #left_fns #right_fns #fun }, false)
}

struct RangeTree<'a> {
    preferred: &'a Ident,
    leaves: &'a [Ident],
    index: &'a Ident,
    prefix: &'a str,
    ret: &'a TokenStream,
}

fn range_tree(
    root: &Ident,
    leaves: &[Ident],
    index: &Ident,
    names: &mut NameGen,
    prefix: &str,
    ret: TokenStream,
) -> (Ident, TokenStream) {
    let tree = RangeTree {
        preferred: root,
        leaves,
        index,
        prefix,
        ret: &ret,
    };
    range_tree_range(&tree, 0, leaves.len(), names, true)
}

fn range_tree_range(
    tree: &RangeTree<'_>,
    start: usize,
    end: usize,
    names: &mut NameGen,
    is_root: bool,
) -> (Ident, TokenStream) {
    if end - start == 1 {
        return (tree.leaves[start].clone(), TokenStream::new());
    }
    let mid = start + (end - start) / 2;
    let (left, left_fns) = range_tree_range(tree, start, mid, names, false);
    let (right, right_fns) = range_tree_range(tree, mid, end, names, false);
    let preferred = tree.preferred;
    let index = tree.index;
    let ret = tree.ret;
    let name = if is_root {
        preferred.clone()
    } else {
        names.fresh(tree.prefix)
    };
    let boundary = mid * CHUNK;
    let fun = quote! {
        fn #name(&self, #index: ::core::primitive::usize) -> #ret {
            if #index < #boundary {
                self.#left(#index)
            } else {
                self.#right(#index)
            }
        }
    };
    (name, quote! { #left_fns #right_fns #fun })
}

fn ready_fn(
    name: &Ident,
    index: &Ident,
    arms: &[(usize, TokenStream)],
    last: bool,
    tail: &TokenStream,
) -> TokenStream {
    let all_true = last && arms.iter().all(|(_, body)| body.to_string() == "true");
    if all_true {
        let start = arms[0].0;
        let end = arms[arms.len() - 1].0;
        let pat = if start == end {
            quote! { #start }
        } else {
            quote! { #start ..= #end }
        };
        return quote! {
            fn #name(&self, #index: ::core::primitive::usize) -> ::core::primitive::bool {
                ::core::matches!(#index, #pat)
            }
        };
    }
    let arms: Vec<_> = arms
        .iter()
        .map(|(step, body)| quote! { #step => #body, })
        .collect();
    quote! {
        fn #name(&self, #index: ::core::primitive::usize) -> ::core::primitive::bool {
            match #index {
                #(#arms)*
                #tail
            }
        }
    }
}

fn ready_body(
    field: &FieldPlan,
    data: Option<&Ident>,
    wrappers: &[(String, Ident, Ident)],
) -> TokenStream {
    let field_ident = &field.ident;
    match field.ser.as_ref().expect("serialize field") {
        SerPlan::Always
        | SerPlan::Optional { omit_none: false }
        | SerPlan::AdapterRequired(_)
        | SerPlan::AdapterOptional {
            omit_none: false, ..
        } => quote! { true },
        SerPlan::Optional { omit_none: true } => {
            let data = data.expect("plain field");
            quote! { self.#data.#field_ident.is_some() }
        }
        SerPlan::AdapterOptional {
            omit_none: true, ..
        } => {
            let slot = wrapper_slot(wrappers, field);
            quote! { self.#slot.0.#field_ident.is_some() }
        }
        SerPlan::SkipIf(path) => {
            let data = data.expect("plain field");
            quote! { !#path(&self.#data.#field_ident) }
        }
        SerPlan::Flatten { .. } | SerPlan::DeriveAdapter { .. } => {
            unreachable!("builder output has no flatten or derive adapters")
        }
    }
}

fn step_body(
    field: &FieldPlan,
    data: Option<&Ident>,
    wrappers: &[(String, Ident, Ident)],
    names: &mut NameGen,
) -> TokenStream {
    let lit = wire_lit(&field.wire);
    let field_ident = &field.ident;
    match field.ser.as_ref().expect("serialize field") {
        SerPlan::Always | SerPlan::Optional { omit_none: false } => {
            let data = data.expect("plain field");
            quote! {
                ::core::option::Option::Some((
                    ::std::borrow::Cow::Borrowed(#lit),
                    &self.#data.#field_ident,
                ))
            }
        }
        SerPlan::SkipIf(path) => {
            let data = data.expect("plain field");
            quote! {
                if #path(&self.#data.#field_ident) {
                    ::core::option::Option::None
                } else {
                    ::core::option::Option::Some((
                        ::std::borrow::Cow::Borrowed(#lit),
                        &self.#data.#field_ident,
                    ))
                }
            }
        }
        SerPlan::Optional { omit_none: true } => {
            let data = data.expect("plain field");
            let value = names.fresh("midiserde_value");
            quote! {
                if let ::core::option::Option::Some(ref #value) = self.#data.#field_ident {
                    ::core::option::Option::Some((
                        ::std::borrow::Cow::Borrowed(#lit),
                        #value,
                    ))
                } else {
                    ::core::option::Option::None
                }
            }
        }
        SerPlan::AdapterRequired(_) => {
            let slot = wrapper_slot(wrappers, field);
            quote! {
                ::core::option::Option::Some((
                    ::std::borrow::Cow::Borrowed(#lit),
                    &self.#slot,
                ))
            }
        }
        SerPlan::AdapterOptional { omit_none, .. } => {
            let slot = wrapper_slot(wrappers, field);
            if *omit_none {
                quote! {
                    if self.#slot.0.#field_ident.is_some() {
                        ::core::option::Option::Some((
                            ::std::borrow::Cow::Borrowed(#lit),
                            &self.#slot,
                        ))
                    } else {
                        ::core::option::Option::None
                    }
                }
            } else {
                quote! {
                    ::core::option::Option::Some((
                        ::std::borrow::Cow::Borrowed(#lit),
                        &self.#slot,
                    ))
                }
            }
        }
        SerPlan::Flatten { .. } | SerPlan::DeriveAdapter { .. } => {
            unreachable!("builder output has no flatten or derive adapters")
        }
    }
}

fn wrapper_slot<'a>(wrappers: &'a [(String, Ident, Ident)], field: &FieldPlan) -> &'a Ident {
    &wrappers
        .iter()
        .find(|(name, _, _)| name == &field.ident.to_string())
        .expect("adapter wrapper")
        .2
}

fn reserved_fn(name: &Ident, visible: &[&FieldPlan], names: &mut NameGen) -> TokenStream {
    if visible.is_empty() {
        let arg = names.fresh("midiserde_key");
        return quote! {
            fn #name(#arg: &::core::primitive::str) -> ::core::primitive::bool {
                let _ = #arg;
                false
            }
        };
    }
    let mut ranked: Vec<String> = visible.iter().map(|field| field.wire.clone()).collect();
    ranked.sort();
    let lits: Vec<_> = ranked.iter().map(|wire| wire_lit(wire)).collect();
    let arg = names.fresh("midiserde_key");
    quote! {
        fn #name(#arg: &::core::primitive::str) -> ::core::primitive::bool {
            const KEYS: &[&::core::primitive::str] = &[#(#lits),*];
            KEYS.binary_search(&#arg).is_ok()
        }
    }
}
