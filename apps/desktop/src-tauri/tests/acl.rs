//! Every command registered in `generate_handler!` must be declared in
//! `build.rs` and allowed in the default capability, otherwise the app
//! answers « Command … not allowed by ACL » at run time.

use std::collections::BTreeSet;
use std::path::Path;

fn read(rel: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap()
}

fn handler_commands() -> BTreeSet<String> {
    let lib = read("src/lib.rs");
    let start = lib
        .find("generate_handler![")
        .expect("generate_handler! in lib.rs");
    let body = &lib[start + "generate_handler![".len()..];
    let body = &body[..body.find(']').unwrap()];
    body.split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !s.starts_with("//"))
        .map(|s| s.rsplit("::").next().unwrap().trim().to_string())
        .collect()
}

#[test]
fn every_command_is_declared_and_allowed() {
    let build = read("build.rs");
    let capability = read("capabilities/default.json");
    let commands = handler_commands();
    assert!(commands.len() > 10, "{commands:?}");
    for c in &commands {
        assert!(
            build.contains(&format!("\"{c}\"")),
            "`{c}` missing in build.rs"
        );
        let allow = format!("\"allow-{}\"", c.replace('_', "-"));
        assert!(
            capability.contains(&allow),
            "{allow} missing in capabilities/default.json"
        );
    }
}
