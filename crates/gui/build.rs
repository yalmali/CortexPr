// Tauri build gate (P1-7): AppManifest command allowlist is synced with
// commands.txt, src/lib.rs generate_handler!, capabilities/default.json and docs.
fn main() {
    println!("cargo:rerun-if-changed=commands.txt");
    // Re-embed the frontend whenever the desktop bundle changes; otherwise a
    // cached release GUI silently falls back to tauri.conf.json's devUrl.
    println!("cargo:rerun-if-changed=../../apps/desktop/dist");
    let commands: &'static [&'static str] = Box::leak(
        include_str!("commands.txt")
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|line| Box::leak(line.to_string().into_boxed_str()) as &'static str)
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    );
    let attributes = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(commands));
    tauri_build::try_build(attributes).expect("tauri-build failed (P1-7 AppManifest gate)");
}
