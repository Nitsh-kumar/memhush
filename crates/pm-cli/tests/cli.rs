use std::process::Command;

#[test]
fn unknown_command_fails_without_printing_user_input() {
    let result = Command::new(env!("CARGO_BIN_EXE_memhush"))
        .arg("synthetic-private-marker")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert_eq!(result.stdout, [] as [u8; 0]);
    assert!(!String::from_utf8_lossy(&result.stderr).contains("synthetic-private-marker"));
}
