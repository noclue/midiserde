//! The facade re-export is the same builder as `midiserde_codegen`.
#![cfg(feature = "codegen")]

use midiserde::codegen::{Field, Object, StringEnum, Unknown, UnknownFields};

fn accept_direct(object: midiserde_codegen::Object) -> String {
    object.build().unwrap().to_string()
}

#[test]
fn facade_object_is_the_direct_builder() {
    let mut facade = Object::new("Row");
    facade
        .field(Field::required("id", "u64").rename("rowId"))
        .field(Field::optional("note", "String").omit_none());
    let mut direct = midiserde_codegen::Object::new("Row");
    direct
        .field(midiserde_codegen::Field::required("id", "u64").rename("rowId"))
        .field(midiserde_codegen::Field::optional("note", "String").omit_none());
    assert_eq!(accept_direct(facade), direct.build().unwrap().to_string());
}

#[test]
fn facade_job_matches_direct_bytes() {
    let facade = job_facade();
    let direct = job_direct();
    assert_eq!(facade, direct);
}

fn job_facade() -> String {
    let state = StringEnum::new("State")
        .variant("Queued", "queued")
        .variant("Done", "done")
        .unknown(Unknown::StringVariant("Other".into()))
        .build()
        .unwrap();
    let job = Object::new("Job")
        .field(Field::required("id", "u64").rename("jobId"))
        .field(Field::required("state", "State"))
        .field(Field::optional("note", "String").null_as_none().omit_none())
        .unknown_fields(UnknownFields::Capture("extra".into()))
        .build()
        .unwrap();
    format!("{state}\n{job}")
}

fn job_direct() -> String {
    let state = midiserde_codegen::StringEnum::new("State")
        .variant("Queued", "queued")
        .variant("Done", "done")
        .unknown(midiserde_codegen::Unknown::StringVariant("Other".into()))
        .build()
        .unwrap();
    let job = midiserde_codegen::Object::new("Job")
        .field(midiserde_codegen::Field::required("id", "u64").rename("jobId"))
        .field(midiserde_codegen::Field::required("state", "State"))
        .field(
            midiserde_codegen::Field::optional("note", "String")
                .null_as_none()
                .omit_none(),
        )
        .unknown_fields(midiserde_codegen::UnknownFields::Capture("extra".into()))
        .build()
        .unwrap();
    format!("{state}\n{job}")
}
