//! Unknown generator flags must not rewrite the checked-in SDKs.
use std::process::Command;

#[test]
fn unknown_argument_exits_without_writing() {
    let output = Command::new(env!("CARGO_BIN_EXE_job-generator"))
        .arg("--chek")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unknown argument --chek"),
        "unexpected stderr: {stderr}"
    );
}
