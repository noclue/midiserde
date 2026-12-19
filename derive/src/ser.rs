//! Serialization derive implementation.
//!
//! Lowers a struct or enum into a [`midi_codegen_core::Plan`] and emits the
//! shared implementation. `Serialize::begin` and `SerializeMapBuilder` share
//! one constructor. Skipped fields advance a loop instead of recursing.

use crate::{attr, bound, fallback};
use midi_codegen_core::{
    Body, Contracts, Direction, Duplicates, EnumPlan, EnumUnknown, FieldPlan, Plan, SerPlan,
    StructPlan, UnknownFieldsPlan, VariantPlan,
};
use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::punctuated::Punctuated;
use syn::{
    parse_quote, token, Data, DataStruct, DeriveInput, Error, Fields, FieldsNamed, Result,
    WhereClause,
};

fn empty_where() -> WhereClause {
    WhereClause {
        where_token: token::Where::default(),
        predicates: Punctuated::new(),
    }
}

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

    let bound = parse_quote!(midiserde::Serialize);
    let mut bounded_where_clause = bound::where_clause_with_bound(&input.generics, bound);
    for f in &field_info {
        if f.flatten {
            let ty = f.ty;
            bounded_where_clause
                .predicates
                .push(parse_quote!(#ty: midiserde::SerializeMapBuilder));
        }
    }

    let mut reserved = vec![ident.to_string()];
    midi_codegen_core::reserve_generics(&input.generics, &mut reserved);
    let mut planned = Vec::new();
    for field in &field_info {
        reserved.push(field.ident.to_string());
        midi_codegen_core::reserve_type(field.ty, &mut reserved);
        if let Some(path) = &field.with {
            midi_codegen_core::reserve_path(path, &mut reserved);
        }
        if let Some(path) = &field.skip_serializing_if {
            midi_codegen_core::reserve_path(path, &mut reserved);
        }
        let ser = if field.skip_serializing {
            None
        } else if field.flatten {
            Some(SerPlan::Flatten {
                skip_if: field.skip_serializing_if.clone(),
            })
        } else if let Some(path) = &field.with {
            Some(SerPlan::DeriveAdapter {
                path: path.clone(),
                skip_if: field.skip_serializing_if.clone(),
            })
        } else if let Some(path) = &field.skip_serializing_if {
            Some(SerPlan::SkipIf(path.clone()))
        } else {
            Some(SerPlan::Always)
        };
        planned.push(FieldPlan {
            ident: field.ident.clone(),
            ty: field.ty.clone(),
            wire: field.json_name.clone(),
            flatten: field.flatten,
            flatten_is_map: false,
            de: None,
            ser,
        });
    }

    let plan = Plan {
        ident: ident.clone(),
        generics: input.generics.clone(),
        bounded_where: bounded_where_clause,
        static_where: empty_where(),
        krate: parse_quote!(midiserde),
        direction: Direction::Serialize,
        allow_deprecated: true,
        reserved,
        body: Body::Struct(StructPlan {
            fields: planned,
            unknown: UnknownFieldsPlan::Ignore,
            contracts: Contracts::SerializeFlatten,
            duplicates: Duplicates::LastWins,
        }),
    };

    let deprecation_check = attr::with_deprecation_check(
        &input.attrs,
        field_info
            .iter()
            .filter(|f| !f.flatten)
            .filter_map(|f| f.with.as_ref().map(|with| (with, f.attrs))),
    );
    let expanded = midi_codegen_core::emit(&plan);
    Ok(quote! {
        #deprecation_check
        #(#warnings)*
        #expanded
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

    let mut reserved = vec![ident.to_string()];
    for var in &var_idents {
        reserved.push(var.to_string());
    }
    let plan = Plan {
        ident: ident.clone(),
        generics: input.generics.clone(),
        bounded_where: empty_where(),
        static_where: empty_where(),
        krate: parse_quote!(midiserde),
        direction: Direction::Serialize,
        allow_deprecated: true,
        reserved,
        body: Body::Enum(EnumPlan {
            variants: var_idents
                .into_iter()
                .zip(names)
                .map(|(ident, wire)| VariantPlan {
                    ident: ident.clone(),
                    wire,
                })
                .collect(),
            unknown: EnumUnknown::Reject,
        }),
    };
    Ok(midi_codegen_core::emit(&plan))
}
