use midiserde_codegen::{Field, Object};

#[test]
fn one_thousand_models_build() {
    for index in 0..1000 {
        let name = format!("Model{index}");
        let mut object = Object::new(&name);
        object
            .field(Field::required("id", "u64"))
            .field(Field::optional("note", "String").omit_none());
        object.build().unwrap_or_else(|err| panic!("{name}: {err}"));
    }
}
