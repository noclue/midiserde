//! Deserialization derive implementation.
//!
//! Lowers a struct or enum into a [`midi_codegen_core::Plan`] and emits the
//! shared implementation. Attribute parsing, spans, warnings and fallback
//! impls stay here.

use crate::{attr, attr::DefaultKind, bound, fallback};
use midi_codegen_core::{
    Body, Contracts, DePlan, DeSlot, Direction, Duplicates, EnumPlan, EnumUnknown, FieldPlan,
    Missing, Plan, Reader, StructPlan, UnknownFieldsPlan, VariantPlan,
};
use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::punctuated::Punctuated;
use syn::{
    parse_quote, spanned::Spanned, token, Data, DataEnum, DataStruct, DeriveInput, Error, Fields,
    FieldsNamed, Result, WhereClause,
};

fn empty_where() -> WhereClause {
    WhereClause {
        where_token: token::Where::default(),
        predicates: Punctuated::new(),
    }
}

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
    /// The field's own attributes, for copying lint levels onto generated code.
    attrs: &'a [syn::Attribute],
    ty: &'a syn::Type,
    json_name: String,
    default: Option<DefaultKind>,
    with: Option<syn::Path>,
    flatten: bool,
    is_map_type: bool,
    skip_deserializing: bool,
}

/// At most one flattened map. Per-field flatten rules are checked in
/// `attr::validate_flatten_field` while the fields are parsed.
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
    Ok(())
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

    let field_info: Vec<FieldInfo> = fields
        .named
        .iter()
        .map(|f| {
            let attrs = attr::name_of_field(f)?;
            attr::validate_flatten_field(&attrs, f.ty.span())?;
            let with_path = attrs
                .with
                .as_ref()
                .map(|w| w.parse::<syn::Path>())
                .transpose()?;
            let is_map = attr::is_flatten_map_type(&f.ty);
            Ok(FieldInfo {
                ident: f.ident.as_ref().unwrap(),
                attrs: &f.attrs,
                ty: &f.ty,
                json_name: attrs.rename.unwrap(),
                default: attrs.default,
                with: with_path,
                flatten: attrs.flatten,
                is_map_type: is_map,
                skip_deserializing: attrs.skip_deserializing,
            })
        })
        .collect::<Result<_>>()?;

    validate_flattened(&field_info)?;

    // Released versions accepted this, so it warns instead of failing.
    let warnings = attr::duplicate_key_warnings(
        &input.attrs,
        field_info
            .iter()
            .filter(|f| !f.flatten && !f.skip_deserializing)
            .map(|f| (f.json_name.as_str(), f.ident.span(), f.attrs)),
    );

    let struct_flatten_fields: Vec<_> = field_info
        .iter()
        .filter(|f| f.flatten && !f.is_map_type)
        .collect();
    let map_flatten_field: Option<&FieldInfo> =
        field_info.iter().find(|f| f.flatten && f.is_map_type);

    let bound = parse_quote!(midiserde::Deserialize);
    let mut bounded_where_clause = bound::where_clause_with_bound(&input.generics, bound);

    for f in &field_info {
        if f.skip_deserializing || matches!(f.default, Some(DefaultKind::Standard)) {
            let ty = f.ty;
            bounded_where_clause
                .predicates
                .push(parse_quote!(#ty: ::core::default::Default));
        }
    }
    for f in struct_flatten_fields.iter().chain(map_flatten_field.iter()) {
        let ty = f.ty;
        bounded_where_clause
            .predicates
            .push(parse_quote!(#ty: midiserde::FlattenDeserialize));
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
        if let Some(DefaultKind::Custom(path)) = &field.default {
            midi_codegen_core::reserve_path(path, &mut reserved);
        }
        let de = if field.flatten {
            None
        } else {
            let ty = field.ty;
            let init = if field.skip_deserializing {
                quote! { ::core::option::Option::Some(::core::default::Default::default()) }
            } else if field.with.is_some() {
                quote! { ::core::option::Option::None }
            } else {
                quote! { midiserde::__private::derive_default::<#ty>() }
            };
            let missing = match default_fill_expr(&field.default, field.skip_deserializing) {
                Some(expr) => Missing::OrElse(expr),
                None => Missing::Error,
            };
            let reader = if field.skip_deserializing {
                None
            } else if let Some(path) = &field.with {
                Some(Reader::Adapter(path.clone()))
            } else {
                Some(Reader::Deserialize)
            };
            Some(DePlan {
                slot: DeSlot::Plain,
                init,
                missing,
                reader,
            })
        };
        planned.push(FieldPlan {
            ident: field.ident.clone(),
            ty: field.ty.clone(),
            wire: field.json_name.clone(),
            flatten: field.flatten,
            flatten_is_map: field.is_map_type,
            de,
            ser: None,
        });
    }

    let static_where = bound::with_static_bounds(&input.generics, &bounded_where_clause);
    let plan = Plan {
        ident: ident.clone(),
        generics: input.generics.clone(),
        bounded_where: bounded_where_clause,
        static_where,
        krate: parse_quote!(midiserde),
        direction: Direction::Deserialize,
        allow_deprecated: true,
        reserved,
        body: Body::Struct(StructPlan {
            fields: planned,
            unknown: UnknownFieldsPlan::Ignore,
            contracts: Contracts::DeserializeFlatten,
            duplicates: Duplicates::LastWins,
        }),
    };

    let deprecation_check = attr::with_deprecation_check(
        &input.attrs,
        field_info
            .iter()
            .filter_map(|f| f.with.as_ref().map(|with| (with, f.attrs))),
    );
    let expanded = midi_codegen_core::emit(&plan);
    Ok(quote! {
        #deprecation_check
        #(#warnings)*
        #expanded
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
        direction: Direction::Deserialize,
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
