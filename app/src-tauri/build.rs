/// The test drivers' injected scripts report to a local endpoint on `127.0.0.1`, which the
/// content security policy of `tauri.conf.json` does not allow. A build with one of their
/// features merges a wider `connect-src` into the configuration (read again by
/// `generate_context!`); every other build keeps the policy as written.
const E2E_CONNECT_SRC: &str = r#"{"app":{"security":{"csp":{"connect-src":"'self' ipc: http://ipc.localhost data: blob: http://127.0.0.1:*"}}}}"#;

fn main() {
    let e2e = ["E2E_PRINT", "E2E_PERF", "E2E_PROJECT"]
        .iter()
        .any(|feature| std::env::var_os(format!("CARGO_FEATURE_{feature}")).is_some());
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    if e2e && std::env::var_os("TAURI_CONFIG").is_none() {
        std::env::set_var("TAURI_CONFIG", E2E_CONNECT_SRC);
        println!("cargo:rustc-env=TAURI_CONFIG={E2E_CONNECT_SRC}");
    }
    tauri_build::build()
}
