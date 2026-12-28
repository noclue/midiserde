//! String enums: known unit variants and an optional string fallback.

use proc_macro2::TokenStream;
use quote::quote;
use syn::Ident;

use super::{const_item, wire_lit, Rt};
use crate::names::NameGen;
use crate::plan::{EnumPlan, EnumUnknown, Plan};

const CHUNK: usize = 8;

pub fn emit(plan: &Plan, body: &EnumPlan) -> TokenStream {
    let mut names = NameGen::new(plan.reserved.iter().map(String::as_str));
    let rt = Rt { krate: &plan.krate };
    let ident = &plan.ident;
    let mut items = TokenStream::new();

    if plan.direction.deserialize() {
        let place = names.fresh("MidiserdePlace");
        let krate = &plan.krate;
        let de = rt.de();
        let de_trait = rt.de_trait();
        let result = rt.result();
        let classify = names.fresh("midiserde_classify");
        let value = names.fresh("midiserde_value");
        let text = names.fresh("midiserde_text");
        let classify_fns = classify_fns(&classify, &text, ident, body, &rt, &mut names);
        let assign = match &body.unknown {
            EnumUnknown::Reject => quote! { let #value = #classify(#text)?; },
            EnumUnknown::Other(_) => quote! { let #value = #classify(#text); },
        };
        items.extend(quote! {
            #krate::protocol::make_place!(#place);
            #classify_fns
            impl #de_trait for #ident {
                fn begin(#value: &mut ::core::option::Option<Self>) -> &mut dyn #de::Visitor {
                    #place::new(#value)
                }
            }
            impl #de::Visitor for #place<#ident> {
                fn string(&mut self, #text: &::core::primitive::str) -> #result<()> {
                    #assign
                    self.out = ::core::option::Option::Some(#value);
                    ::core::result::Result::Ok(())
                }
            }
        });
    }

    if plan.direction.serialize() {
        let ser = rt.ser();
        let ser_trait = rt.ser_trait();
        let wire = names.fresh("midiserde_wire");
        let this = names.fresh("midiserde_this");
        let payload = names.fresh("midiserde_payload");
        let wire_fns = wire_fns(&wire, &this, &payload, ident, body, &mut names);
        items.extend(quote! {
            #wire_fns
            impl #ser_trait for #ident {
                fn begin(&self) -> #ser::Fragment<'_> {
                    #ser::Fragment::Str(::std::borrow::Cow::Borrowed(#wire(self)))
                }
            }
        });
    }

    const_item(plan, items)
}

fn classify_fns(
    name: &Ident,
    text: &Ident,
    ident: &Ident,
    body: &EnumPlan,
    rt: &Rt,
    names: &mut NameGen,
) -> TokenStream {
    let chunks: Vec<_> = body.variants.chunks(CHUNK).collect();
    if chunks.is_empty() {
        let err = rt.err();
        return match &body.unknown {
            EnumUnknown::Reject => quote! {
                fn #name(#text: &::core::primitive::str) -> ::core::result::Result<#ident, #err> {
                    let _ = #text;
                    ::core::result::Result::Err(#err)
                }
            },
            EnumUnknown::Other(other) => quote! {
                fn #name(#text: &::core::primitive::str) -> #ident {
                    #ident::#other(::std::borrow::ToOwned::to_owned(#text))
                }
            },
        };
    }

    if chunks.len() == 1 {
        let arms: Vec<_> = chunks[0]
            .iter()
            .map(|variant| {
                let lit = wire_lit(&variant.wire);
                let var = &variant.ident;
                quote! { #lit => #ident::#var, }
            })
            .collect();
        return classify_fn(name, text, ident, body, rt, &arms, None);
    }

    let mut ranked: Vec<_> = body.variants.iter().collect();
    // Stable so duplicate wire names keep declaration order. `partition_point`
    // then selects the first matching variant, matching the short-enum `match`.
    ranked.sort_by(|left, right| left.wire.cmp(&right.wire));
    let table: Vec<_> = ranked
        .iter()
        .enumerate()
        .map(|(slot, variant)| {
            let lit = wire_lit(&variant.wire);
            quote! { (#lit, #slot) }
        })
        .collect();
    let arms: Vec<_> = ranked
        .iter()
        .enumerate()
        .map(|(slot, variant)| {
            let var = &variant.ident;
            quote! { #slot => #ident::#var, }
        })
        .collect();
    let probe = names.fresh("midiserde_probe");
    let at = names.fresh("midiserde_at");
    match &body.unknown {
        EnumUnknown::Reject => {
            let err = rt.err();
            quote! {
                fn #name(#text: &::core::primitive::str) -> ::core::result::Result<#ident, #err> {
                    const KEYS: &[(&::core::primitive::str, ::core::primitive::usize)] = &[#(#table),*];
                    let #at = KEYS.partition_point(|#probe| #probe.0 < #text);
                    if #at < KEYS.len() && KEYS[#at].0 == #text {
                        ::core::result::Result::Ok(match KEYS[#at].1 {
                            #(#arms)*
                            _ => return ::core::result::Result::Err(#err),
                        })
                    } else {
                        ::core::result::Result::Err(#err)
                    }
                }
            }
        }
        EnumUnknown::Other(other) => quote! {
            fn #name(#text: &::core::primitive::str) -> #ident {
                const KEYS: &[(&::core::primitive::str, ::core::primitive::usize)] = &[#(#table),*];
                let #at = KEYS.partition_point(|#probe| #probe.0 < #text);
                if #at < KEYS.len() && KEYS[#at].0 == #text {
                    match KEYS[#at].1 {
                        #(#arms)*
                        _ => #ident::#other(::std::borrow::ToOwned::to_owned(#text)),
                    }
                } else {
                    #ident::#other(::std::borrow::ToOwned::to_owned(#text))
                }
            }
        },
    }
}

fn classify_fn(
    fn_name: &Ident,
    text: &Ident,
    ident: &Ident,
    body: &EnumPlan,
    rt: &Rt,
    arms: &[TokenStream],
    next: Option<&Ident>,
) -> TokenStream {
    let last = next.is_none();
    match &body.unknown {
        EnumUnknown::Reject => {
            let err = rt.err();
            if last {
                quote! {
                    fn #fn_name(#text: &::core::primitive::str) -> ::core::result::Result<#ident, #err> {
                        ::core::result::Result::Ok(match #text {
                            #(#arms)*
                            _ => return ::core::result::Result::Err(#err),
                        })
                    }
                }
            } else {
                let next = next.expect("classify chunk");
                quote! {
                    fn #fn_name(#text: &::core::primitive::str) -> ::core::result::Result<#ident, #err> {
                        ::core::result::Result::Ok(match #text {
                            #(#arms)*
                            _ => return #next(#text),
                        })
                    }
                }
            }
        }
        EnumUnknown::Other(other) => {
            if last {
                quote! {
                    fn #fn_name(#text: &::core::primitive::str) -> #ident {
                        match #text {
                            #(#arms)*
                            _ => #ident::#other(::std::borrow::ToOwned::to_owned(#text)),
                        }
                    }
                }
            } else {
                let next = next.expect("classify chunk");
                quote! {
                    fn #fn_name(#text: &::core::primitive::str) -> #ident {
                        match #text {
                            #(#arms)*
                            _ => #next(#text),
                        }
                    }
                }
            }
        }
    }
}

fn wire_fns(
    name: &Ident,
    this: &Ident,
    payload: &Ident,
    ident: &Ident,
    body: &EnumPlan,
    _names: &mut NameGen,
) -> TokenStream {
    let arms: Vec<_> = body
        .variants
        .iter()
        .map(|variant| {
            let lit = wire_lit(&variant.wire);
            let var = &variant.ident;
            quote! { #ident::#var => #lit, }
        })
        .collect();
    let tail = match &body.unknown {
        EnumUnknown::Other(other) => quote! { #ident::#other(#payload) => #payload, },
        EnumUnknown::Reject => TokenStream::new(),
    };
    quote! {
        fn #name(#this: &#ident) -> &::core::primitive::str {
            match #this {
                #(#arms)*
                #tail
            }
        }
    }
}
