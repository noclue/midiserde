//! Public builders. `build` validates the whole model, then emits one block.

use crate::check::{
    identity, name_ok, parse_crate_path, parse_field_type, parse_ident, parse_module_path, spelling,
};
use crate::diag::{site, Diagnostic, Diagnostics, Origin, Ranked, CATCH, ENTRY, MODEL};
use crate::render::{generated, header, render_items};
use crate::Direction;
use midi_codegen_core::{
    Body, Contracts, DePlan, DeSlot, Duplicates, EnumPlan, EnumUnknown, FieldPlan, Missing, Plan,
    Reader, SerPlan, StructPlan, UnknownFieldsPlan, VariantPlan,
};
use proc_macro2::TokenStream;
use quote::quote;
use std::collections::HashMap;
use syn::punctuated::Punctuated;
use syn::{token, WhereClause};

fn empty_where() -> WhereClause {
    WhereClause {
        where_token: token::Where::default(),
        predicates: Punctuated::new(),
    }
}

/// What to do with object keys that no field claims.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnknownFields {
    Ignore,
    Reject,
    Capture(String),
}

/// What to do with an enum string that matches no known variant.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unknown {
    Reject,
    StringVariant(String),
}

/// One object field. Construct with [`Field::required`] or [`Field::optional`].
#[derive(Clone, Debug)]
pub struct Field {
    name: String,
    ty: String,
    optional: bool,
    origin: Option<Origin>,
    wire: Option<String>,
    with_path: Option<String>,
    null_as_none: bool,
    omit_none: bool,
}

impl Field {
    pub fn required(name: impl Into<String>, ty: impl Into<String>) -> Self {
        Self::new(name, ty, false)
    }

    pub fn optional(name: impl Into<String>, inner: impl Into<String>) -> Self {
        Self::new(name, inner, true)
    }

    fn new(name: impl Into<String>, ty: impl Into<String>, optional: bool) -> Self {
        Self {
            name: name.into(),
            ty: ty.into(),
            optional,
            origin: None,
            wire: None,
            with_path: None,
            null_as_none: false,
            omit_none: false,
        }
    }

    pub fn origin(mut self, origin: Origin) -> Self {
        self.origin = Some(origin);
        self
    }

    pub fn rename(mut self, wire: impl Into<String>) -> Self {
        self.wire = Some(wire.into());
        self
    }

    pub fn with(mut self, module: impl Into<String>) -> Self {
        self.with_path = Some(module.into());
        self
    }

    pub fn null_as_none(mut self) -> Self {
        self.null_as_none = true;
        self
    }

    pub fn omit_none(mut self) -> Self {
        self.omit_none = true;
        self
    }
}

/// A named struct and the JSON object that represents it.
#[derive(Clone, Debug)]
pub struct Object {
    name: String,
    origin: Option<Origin>,
    krate: String,
    direction: Direction,
    fields: Vec<Field>,
    unknown: UnknownFields,
    unknown_origin: Option<Origin>,
}

impl Object {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            origin: None,
            krate: "::midiserde".to_owned(),
            direction: Direction::Both,
            fields: Vec::new(),
            unknown: UnknownFields::Ignore,
            unknown_origin: None,
        }
    }

    pub fn origin(&mut self, origin: Origin) -> &mut Self {
        self.origin = Some(origin);
        self
    }

    pub fn crate_path(&mut self, path: impl Into<String>) -> &mut Self {
        self.krate = path.into();
        self
    }

    pub fn direction(&mut self, direction: Direction) -> &mut Self {
        self.direction = direction;
        self
    }

    pub fn field(&mut self, field: Field) -> &mut Self {
        self.fields.push(field);
        self
    }

    pub fn unknown_fields(&mut self, policy: UnknownFields) -> &mut Self {
        self.unknown = policy;
        self.unknown_origin = None;
        self
    }

    pub fn unknown_fields_at(&mut self, policy: UnknownFields, origin: Origin) -> &mut Self {
        self.unknown = policy;
        self.unknown_origin = Some(origin);
        self
    }

    pub fn build(&self) -> Result<crate::Generated, Diagnostics> {
        build_object(self)
    }
}

/// A string enum: unit variants plus an optional open fallback.
#[derive(Clone, Debug)]
pub struct StringEnum {
    name: String,
    origin: Option<Origin>,
    krate: String,
    direction: Direction,
    variants: Vec<EnumVariant>,
    unknown: Unknown,
    unknown_origin: Option<Origin>,
}

#[derive(Clone, Debug)]
struct EnumVariant {
    name: String,
    wire: String,
    origin: Option<Origin>,
}

impl StringEnum {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            origin: None,
            krate: "::midiserde".to_owned(),
            direction: Direction::Both,
            variants: Vec::new(),
            unknown: Unknown::Reject,
            unknown_origin: None,
        }
    }

    pub fn origin(&mut self, origin: Origin) -> &mut Self {
        self.origin = Some(origin);
        self
    }

    pub fn crate_path(&mut self, path: impl Into<String>) -> &mut Self {
        self.krate = path.into();
        self
    }

    pub fn direction(&mut self, direction: Direction) -> &mut Self {
        self.direction = direction;
        self
    }

    pub fn variant(&mut self, name: impl Into<String>, wire: impl Into<String>) -> &mut Self {
        self.variants.push(EnumVariant {
            name: name.into(),
            wire: wire.into(),
            origin: None,
        });
        self
    }

    pub fn variant_at(
        &mut self,
        name: impl Into<String>,
        wire: impl Into<String>,
        origin: Origin,
    ) -> &mut Self {
        self.variants.push(EnumVariant {
            name: name.into(),
            wire: wire.into(),
            origin: Some(origin),
        });
        self
    }

    pub fn unknown(&mut self, policy: Unknown) -> &mut Self {
        self.unknown = policy;
        self.unknown_origin = None;
        self
    }

    pub fn unknown_at(&mut self, policy: Unknown, origin: Origin) -> &mut Self {
        self.unknown = policy;
        self.unknown_origin = Some(origin);
        self
    }

    pub fn build(&self) -> Result<crate::Generated, Diagnostics> {
        build_enum(self)
    }
}

struct ResolvedField {
    ident: syn::Ident,
    ty: syn::Type,
    wire: String,
    optional: bool,
    with_path: Option<syn::Path>,
    null_as_none: bool,
    omit_none: bool,
    origin: Option<Origin>,
    index: usize,
}

fn build_object(object: &Object) -> Result<crate::Generated, Diagnostics> {
    let mut ranked = Vec::new();
    let model_origin = object.origin.clone();
    let ident = match parse_ident(&object.name) {
        Some(ident) => Some(ident),
        None => {
            push_model(
                &mut ranked,
                object,
                "MCG004",
                &object.name,
                model_origin.clone(),
                format!("`{}` is not a Rust type name", object.name),
            );
            None
        }
    };
    let krate = match parse_crate_path(&object.krate) {
        Some(path) => Some(path),
        None => {
            push_model(
                &mut ranked,
                object,
                "MCG006",
                &object.krate,
                model_origin.clone(),
                format!("`{}` is not an absolute crate path", object.krate),
            );
            None
        }
    };

    let mut fields = Vec::new();
    for (index, field) in object.fields.iter().enumerate() {
        let origin = field.origin.clone().or_else(|| model_origin.clone());
        let ident = match parse_ident(&field.name) {
            Some(ident) => Some(ident),
            None => {
                push_entry(
                    &mut ranked,
                    object,
                    index,
                    "MCG004",
                    &field.name,
                    origin.clone(),
                    None,
                    format!("`{}` is not a Rust field name", field.name),
                );
                None
            }
        };
        let ty = match parse_field_type(&field.ty) {
            Some(ty) => Some(ty),
            None => {
                push_entry(
                    &mut ranked,
                    object,
                    index,
                    "MCG005",
                    &field.name,
                    origin.clone(),
                    None,
                    format!("`{}` is not a supported field type", field.ty),
                );
                None
            }
        };
        let with_path = match &field.with_path {
            Some(path) => match parse_module_path(path) {
                Some(parsed) => Some(parsed),
                None => {
                    push_entry(
                        &mut ranked,
                        object,
                        index,
                        "MCG006",
                        &field.name,
                        origin.clone(),
                        None,
                        format!("`{path}` is not a module path"),
                    );
                    None
                }
            },
            None => None,
        };
        if !field.optional && (field.null_as_none || field.omit_none) {
            let mut flags = Vec::new();
            if field.null_as_none {
                flags.push("null_as_none");
            }
            if field.omit_none {
                flags.push("omit_none");
            }
            push_entry(
                &mut ranked,
                object,
                index,
                "MCG007",
                &field.name,
                origin.clone(),
                None,
                format!(
                    "required field cannot use optional flags: {}",
                    flags.join(", ")
                ),
            );
        }
        if let (Some(ident), Some(ty)) = (ident, ty) {
            let wire = field.wire.clone().unwrap_or_else(|| spelling(&ident));
            fields.push(ResolvedField {
                ident,
                ty,
                wire,
                optional: field.optional,
                with_path,
                null_as_none: field.null_as_none,
                omit_none: field.omit_none,
                origin,
                index,
            });
        }
    }

    note_wire_collisions(&mut ranked, object, &fields);
    note_name_collisions(&mut ranked, object, &fields);
    let capture = resolve_capture(&mut ranked, object, &fields);

    if !ranked.is_empty() {
        return Err(Diagnostics::from_items(ranked));
    }

    let ident = ident.expect("model name");
    let krate = krate.expect("crate path");
    let capture_ident = capture.map(|(ident, _)| ident);
    let plan_fields = fields
        .iter()
        .map(|field| field_plan(field, object.direction))
        .collect();
    let mut reserved = vec![ident.to_string()];
    midi_codegen_core::reserve_path(&krate, &mut reserved);
    for field in &fields {
        reserved.push(field.ident.to_string());
        midi_codegen_core::reserve_type(&field.ty, &mut reserved);
        if let Some(path) = &field.with_path {
            midi_codegen_core::reserve_path(path, &mut reserved);
        }
    }
    if let Some(capture) = &capture_ident {
        reserved.push(capture.to_string());
    }
    let unknown = match &capture_ident {
        Some(name) => UnknownFieldsPlan::Capture(name.clone()),
        None => match object.unknown {
            UnknownFields::Reject => UnknownFieldsPlan::Reject,
            UnknownFields::Ignore | UnknownFields::Capture(_) => UnknownFieldsPlan::Ignore,
        },
    };
    let plan = Plan {
        ident: ident.clone(),
        generics: syn::Generics::default(),
        bounded_where: empty_where(),
        static_where: empty_where(),
        krate,
        direction: object.direction,
        allow_deprecated: false,
        reserved,
        body: Body::Struct(StructPlan {
            fields: plan_fields,
            unknown,
            contracts: Contracts::None,
            duplicates: Duplicates::Reject,
        }),
    };
    let tokens = midi_codegen_core::emit(&plan);
    let body = render_items(
        &object.name,
        object.direction,
        object.origin.as_ref(),
        tokens,
    )?;
    let policy = match &object.unknown {
        UnknownFields::Ignore => "unknown_fields: ignore",
        UnknownFields::Reject => "unknown_fields: reject",
        UnknownFields::Capture(_) => "unknown_fields: capture",
    };
    Ok(generated(header(object.direction, policy), body))
}

fn field_plan(field: &ResolvedField, direction: Direction) -> FieldPlan {
    let init = quote! { ::core::option::Option::None };
    let de = if direction.deserialize() {
        Some(de_plan(field, init))
    } else {
        None
    };
    let ser = if direction.serialize() {
        Some(ser_plan(field))
    } else {
        None
    };
    FieldPlan {
        ident: field.ident.clone(),
        ty: field.ty.clone(),
        wire: field.wire.clone(),
        flatten: false,
        flatten_is_map: false,
        de,
        ser,
    }
}

fn de_plan(field: &ResolvedField, init: TokenStream) -> DePlan {
    match (&field.with_path, field.optional, field.null_as_none) {
        (Some(path), false, _) => DePlan {
            slot: DeSlot::Double,
            init,
            missing: Missing::AdapterRequired,
            reader: Some(Reader::AdapterSeen(path.clone())),
        },
        (Some(path), true, false) => DePlan {
            slot: DeSlot::Double,
            init,
            missing: Missing::AdapterOptional,
            reader: Some(Reader::AdapterSeen(path.clone())),
        },
        (Some(path), true, true) => DePlan {
            slot: DeSlot::Seen,
            init,
            missing: Missing::SeenAdapter,
            reader: Some(Reader::AdapterCollapse(path.clone())),
        },
        (None, true, true) => DePlan {
            slot: DeSlot::Double,
            init,
            missing: Missing::Flatten,
            reader: Some(Reader::Deserialize),
        },
        (None, true, false) => DePlan {
            slot: DeSlot::Plain,
            init,
            missing: Missing::Keep,
            reader: Some(Reader::Deserialize),
        },
        (None, false, _) => DePlan {
            slot: DeSlot::Plain,
            init,
            missing: Missing::Error,
            reader: Some(Reader::Deserialize),
        },
    }
}

fn ser_plan(field: &ResolvedField) -> SerPlan {
    match (&field.with_path, field.optional) {
        (Some(path), false) => SerPlan::AdapterRequired(path.clone()),
        (Some(path), true) => SerPlan::AdapterOptional {
            path: path.clone(),
            omit_none: field.omit_none,
        },
        (None, true) => SerPlan::Optional {
            omit_none: field.omit_none,
        },
        (None, false) => SerPlan::Always,
    }
}

fn note_wire_collisions(ranked: &mut Vec<Ranked>, object: &Object, fields: &[ResolvedField]) {
    let mut first: HashMap<String, usize> = HashMap::new();
    for (pos, field) in fields.iter().enumerate() {
        if let Some(earlier) = first.get(&field.wire).copied() {
            let verb = match object.direction {
                Direction::Deserialize => "deserialize",
                Direction::Serialize => "serialize",
                Direction::Both => "use",
            };
            push_entry(
                ranked,
                object,
                field.index,
                "MCG001",
                &field.ident.to_string(),
                field.origin.clone(),
                Some((
                    fields[earlier].ident.to_string(),
                    fields[earlier].origin.clone(),
                )),
                format!(
                    "{} cannot {verb} key {:?} for two fields",
                    object.name, field.wire
                ),
            );
        } else {
            first.insert(field.wire.clone(), pos);
        }
    }
}

fn note_name_collisions(ranked: &mut Vec<Ranked>, object: &Object, fields: &[ResolvedField]) {
    let mut first: HashMap<String, usize> = HashMap::new();
    for (pos, field) in fields.iter().enumerate() {
        let id = identity(&field.ident);
        if let Some(earlier) = first.get(&id).copied() {
            push_entry(
                ranked,
                object,
                field.index,
                "MCG003",
                &field.ident.to_string(),
                field.origin.clone(),
                Some((
                    fields[earlier].ident.to_string(),
                    fields[earlier].origin.clone(),
                )),
                format!("{} already has a field named {id}", object.name),
            );
        } else {
            first.insert(id, pos);
        }
    }
}

fn resolve_capture(
    ranked: &mut Vec<Ranked>,
    object: &Object,
    fields: &[ResolvedField],
) -> Option<(syn::Ident, Option<Origin>)> {
    let UnknownFields::Capture(name) = &object.unknown else {
        return None;
    };
    let origin = object
        .unknown_origin
        .clone()
        .or_else(|| object.origin.clone());
    let Some(ident) = parse_ident(name) else {
        ranked.push(Ranked {
            phase: CATCH,
            index: 0,
            diag: diag(
                object,
                "MCG004",
                name,
                origin,
                None,
                format!("`{name}` is not a Rust field name"),
            ),
        });
        return None;
    };
    if !name_ok(&ident) {
        return None;
    }
    let id = identity(&ident);
    if let Some(field) = fields.iter().find(|field| identity(&field.ident) == id) {
        ranked.push(Ranked {
            phase: CATCH,
            index: 0,
            diag: diag(
                object,
                "MCG003",
                ident.to_string(),
                origin.clone(),
                Some((field.ident.to_string(), field.origin.clone())),
                format!("{id} is already a field on {}", object.name),
            ),
        });
    }
    Some((ident, origin))
}

fn build_enum(enumeration: &StringEnum) -> Result<crate::Generated, Diagnostics> {
    let mut ranked = Vec::new();
    let model_origin = enumeration.origin.clone();
    let ident = match parse_ident(&enumeration.name) {
        Some(ident) => Some(ident),
        None => {
            push_enum_model(
                &mut ranked,
                enumeration,
                "MCG004",
                &enumeration.name,
                model_origin.clone(),
                format!("`{}` is not a Rust type name", enumeration.name),
            );
            None
        }
    };
    let krate = match parse_crate_path(&enumeration.krate) {
        Some(path) => Some(path),
        None => {
            push_enum_model(
                &mut ranked,
                enumeration,
                "MCG006",
                &enumeration.krate,
                model_origin.clone(),
                format!("`{}` is not an absolute crate path", enumeration.krate),
            );
            None
        }
    };
    if enumeration.variants.is_empty() {
        push_enum_model(
            &mut ranked,
            enumeration,
            "MCG008",
            &enumeration.name,
            model_origin.clone(),
            format!("{} needs at least one known variant", enumeration.name),
        );
    }

    let mut variants = Vec::new();
    let mut first_wire: HashMap<String, usize> = HashMap::new();
    let mut first_name: HashMap<String, usize> = HashMap::new();
    for (index, variant) in enumeration.variants.iter().enumerate() {
        let origin = variant.origin.clone().or_else(|| model_origin.clone());
        let ident = match parse_ident(&variant.name) {
            Some(ident) => Some(ident),
            None => {
                push_enum_entry(
                    &mut ranked,
                    enumeration,
                    index,
                    "MCG004",
                    &variant.name,
                    origin.clone(),
                    None,
                    format!("`{}` is not a Rust variant name", variant.name),
                );
                None
            }
        };
        if let Some(ident) = ident {
            let id = identity(&ident);
            if let Some(earlier) = first_name.get(&id).copied() {
                let previous = &enumeration.variants[earlier];
                push_enum_entry(
                    &mut ranked,
                    enumeration,
                    index,
                    "MCG003",
                    ident.to_string(),
                    origin.clone(),
                    Some((
                        previous.name.clone(),
                        previous.origin.clone().or_else(|| model_origin.clone()),
                    )),
                    format!("{} already has a variant named {id}", enumeration.name),
                );
            } else {
                first_name.insert(id, index);
            }
            if let Some(earlier) = first_wire.get(&variant.wire).copied() {
                let previous = &enumeration.variants[earlier];
                push_enum_entry(
                    &mut ranked,
                    enumeration,
                    index,
                    "MCG002",
                    ident.to_string(),
                    origin.clone(),
                    Some((
                        previous.name.clone(),
                        previous.origin.clone().or_else(|| model_origin.clone()),
                    )),
                    format!(
                        "{} cannot use wire string {:?} for two variants",
                        enumeration.name, variant.wire
                    ),
                );
            } else {
                first_wire.insert(variant.wire.clone(), index);
            }
            variants.push(VariantPlan {
                ident,
                wire: variant.wire.clone(),
            });
        }
    }

    let unknown = match &enumeration.unknown {
        Unknown::Reject => Some(EnumUnknown::Reject),
        Unknown::StringVariant(name) => {
            let origin = enumeration
                .unknown_origin
                .clone()
                .or_else(|| model_origin.clone());
            match parse_ident(name) {
                Some(ident) => {
                    let id = identity(&ident);
                    if let Some(earlier) = first_name.get(&id).copied() {
                        let previous = &enumeration.variants[earlier];
                        ranked.push(Ranked {
                            phase: CATCH,
                            index: 0,
                            diag: enum_diag(
                                enumeration,
                                "MCG003",
                                ident.to_string(),
                                origin.clone(),
                                Some((
                                    previous.name.clone(),
                                    previous.origin.clone().or_else(|| model_origin.clone()),
                                )),
                                format!("{id} is already a variant of {}", enumeration.name),
                            ),
                        });
                    }
                    Some(EnumUnknown::Other(ident))
                }
                None => {
                    ranked.push(Ranked {
                        phase: CATCH,
                        index: 0,
                        diag: enum_diag(
                            enumeration,
                            "MCG004",
                            name,
                            origin,
                            None,
                            format!("`{name}` is not a Rust variant name"),
                        ),
                    });
                    None
                }
            }
        }
    };

    if !ranked.is_empty() {
        return Err(Diagnostics::from_items(ranked));
    }
    let ident = ident.expect("enum name");
    let krate = krate.expect("crate path");
    let unknown = unknown.expect("unknown policy");
    let mut reserved = vec![ident.to_string()];
    midi_codegen_core::reserve_path(&krate, &mut reserved);
    for variant in &variants {
        reserved.push(variant.ident.to_string());
    }
    if let EnumUnknown::Other(name) = &unknown {
        reserved.push(name.to_string());
    }
    let plan = Plan {
        ident,
        generics: syn::Generics::default(),
        bounded_where: empty_where(),
        static_where: empty_where(),
        krate,
        direction: enumeration.direction,
        allow_deprecated: false,
        reserved,
        body: Body::Enum(EnumPlan { variants, unknown }),
    };
    let tokens = midi_codegen_core::emit(&plan);
    let body = render_items(
        &enumeration.name,
        enumeration.direction,
        enumeration.origin.as_ref(),
        tokens,
    )?;
    let policy = match &enumeration.unknown {
        Unknown::Reject => "unknown: reject",
        Unknown::StringVariant(_) => "unknown: string_variant",
    };
    Ok(generated(header(enumeration.direction, policy), body))
}

fn push_model(
    ranked: &mut Vec<Ranked>,
    object: &Object,
    code: &'static str,
    name: &str,
    origin: Option<Origin>,
    message: String,
) {
    ranked.push(Ranked {
        phase: MODEL,
        index: 0,
        diag: diag(object, code, name, origin, None, message),
    });
}

#[allow(clippy::too_many_arguments)]
fn push_entry(
    ranked: &mut Vec<Ranked>,
    object: &Object,
    index: usize,
    code: &'static str,
    name: &str,
    origin: Option<Origin>,
    related: Option<(String, Option<Origin>)>,
    message: String,
) {
    ranked.push(Ranked {
        phase: ENTRY,
        index,
        diag: diag(object, code, name, origin, related, message),
    });
}

fn diag(
    object: &Object,
    code: &'static str,
    name: impl Into<String>,
    origin: Option<Origin>,
    related: Option<(String, Option<Origin>)>,
    message: String,
) -> Diagnostic {
    Diagnostic {
        code,
        model: object.name.clone(),
        direction: object.direction,
        primary: site(name, origin),
        related: related.map(|(name, origin)| site(name, origin)),
        message,
    }
}

fn push_enum_model(
    ranked: &mut Vec<Ranked>,
    enumeration: &StringEnum,
    code: &'static str,
    name: &str,
    origin: Option<Origin>,
    message: String,
) {
    ranked.push(Ranked {
        phase: MODEL,
        index: 0,
        diag: enum_diag(enumeration, code, name, origin, None, message),
    });
}

#[allow(clippy::too_many_arguments)]
fn push_enum_entry(
    ranked: &mut Vec<Ranked>,
    enumeration: &StringEnum,
    index: usize,
    code: &'static str,
    name: impl Into<String>,
    origin: Option<Origin>,
    related: Option<(String, Option<Origin>)>,
    message: String,
) {
    ranked.push(Ranked {
        phase: ENTRY,
        index,
        diag: enum_diag(enumeration, code, name, origin, related, message),
    });
}

fn enum_diag(
    enumeration: &StringEnum,
    code: &'static str,
    name: impl Into<String>,
    origin: Option<Origin>,
    related: Option<(String, Option<Origin>)>,
    message: String,
) -> Diagnostic {
    Diagnostic {
        code,
        model: enumeration.name.clone(),
        direction: enumeration.direction,
        primary: site(name, origin),
        related: related.map(|(name, origin)| site(name, origin)),
        message,
    }
}
