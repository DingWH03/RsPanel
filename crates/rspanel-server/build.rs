//! Ensure an embedded web root exists before `rust-embed` expands.
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dist = manifest.join("../../web/dist");
    let index = dist.join("index.html");
    if !index.exists() {
        let _ = std::fs::create_dir_all(&dist);
        if !index.exists() {
            let _ = std::fs::write(
                &index,
                "<!doctype html><html><head><meta charset=\"utf-8\"><title>RsPanel</title></head>\
<body><h1>RsPanel frontend not built</h1><p>Run <code>cd web &amp;&amp; pnpm install &amp;&amp; pnpm build</code> and rebuild rspanel-server.</p></body></html>\n",
            );
        }
    }
}
