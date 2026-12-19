//! Runtime and build graphs must stay separate for the quick start.
use std::process::Command;

#[test]
fn runtime_tree_excludes_the_generator() {
    let runtime = tree(&["tree", "-e", "normal", "--offline"]);
    for banned in ["midiserde_codegen", "midi-codegen-core", "prettyplease"] {
        assert!(
            !runtime.contains(banned),
            "runtime tree contains {banned}:\n{runtime}"
        );
    }
    assert!(runtime.contains("midiserde"), "{runtime}");

    let build = tree(&["tree", "-e", "normal,build", "--offline"]);
    for required in ["midiserde_codegen", "midi-codegen-core", "prettyplease"] {
        assert!(
            build.contains(required),
            "build tree is missing {required}:\n{build}"
        );
    }
}

fn tree(args: &[&str]) -> String {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let output = Command::new(cargo)
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "cargo {} failed\n{}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}
