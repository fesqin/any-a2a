use std::process::Command;

use any_a2a::greet::greet;

#[test]
fn greets_named_input() {
    assert_eq!(greet("dummy"), "Hello, dummy!");
}

#[test]
fn greets_empty_input_as_world() {
    assert_eq!(greet(""), "Hello, world!");
}

#[test]
fn binary_prints_greeting() {
    let output = Command::new(env!("CARGO_BIN_EXE_any-a2a"))
        .output()
        .expect("binary should run");

    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "Hello, dummy!\n");
    assert!(output.stderr.is_empty());
}
