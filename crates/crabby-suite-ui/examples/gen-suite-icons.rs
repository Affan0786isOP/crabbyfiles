//! Regenerate `assets/icons/suite/crabby-<slug>.svg` from the
//! shared icon catalog. Run from the repo root:
//!   cargo run -p crabby-suite-ui --example gen-suite-icons
//! Optional arg: output directory (default assets/icons/suite).

use crabby_suite_ui::icons::{svg_icon, SUITE_ICONS};

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "assets/icons/suite".to_string());
    std::fs::create_dir_all(&out).expect("create output dir");
    for icon in SUITE_ICONS {
        let path = format!("{out}/{}", icon.file_name());
        std::fs::write(&path, svg_icon(icon.glyph, icon.tint(), icon.name))
            .unwrap_or_else(|e| panic!("write {path}: {e}"));
        println!("wrote {path}");
    }
    println!("{} suite icons", SUITE_ICONS.len());
}
