use std::process::Command;

#[test]
fn binary_prints_help() {
    let out = Command::new(env!("CARGO_BIN_EXE_terminy"))
        .arg("--help")
        .output()
        .expect("run terminy");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("serve"), "{stdout}");
    assert!(stdout.contains("admin"), "{stdout}");
}
