# Suite app icons

One generated SVG per Crabby suite app (`crabby-<slug>.svg`,
64x64, white vector glyph on the app's category-tinted tile),
for installers, `.desktop` `Icon=` entries and the website.
The runtime apps draw the same glyphs as vector shapes from
`crabby_suite_ui::icons`; these files are the static copies.

Do not edit by hand. Regenerate after changing the catalog in
`crates/crabby-suite-ui/src/icons.rs`:

    cargo run -p crabby-suite-ui --example gen-suite-icons
