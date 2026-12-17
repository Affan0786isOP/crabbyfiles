# Translation catalog audit (issue #5)

Audit date: 2026-12-16. Issue #5 asks for a translation review —
one language catalog, native-speaker pass. This audit is **not** a
native-speaker substitute: it covers the verifiable part (catalog
parity, placeholders, plurals, untranslated fallbacks, and obvious
mistranslations in Spanish, with Portuguese/Italian spot-checked),
and records what a native speaker still owes per language.

## Catalog shape at audit time

- Full catalogs (`crates/app/src/i18n.rs` +
  `crates/app/src/i18n_dialogs.rs`): 1025 keys × 7 languages
  (en/es/fr/de/ru/ja/ar), every cell filled, 2 plural keys.
- Partial catalogs (`crates/app/src/i18n_extra.rs`): 156 keys × 5
  languages (hi/pt/zh/ko/it), every cell filled, 2 plural keys,
  deeper dialogs falling back to English (labeled "(partial)" in
  the picker).
- Identical-to-English cells: es 17, fr 48, de 45, ru 4, ja 6,
  ar 4, hi 0, pt 4, zh 0, ko 0, it 5. Reviewed: these are proper
  nouns, cognates, or loanwords that are correct as-is in that
  language (e.g. fr "Documents", de "Desktop", it "Password",
  pt "Downloads", "Setuid"/"Setgid" everywhere). None was an
  untranslated sentence.
- Terminology is consistent in Spanish (papelera/carpeta/archivo/
  elemento throughout; no basura/fichero/directorio drift) and in
  the Portuguese/Italian partial catalogs (lixeira/pasta/arquivo,
  cestino/cartella/file).

## Defects found and fixed

1. **Archive header advertised a dead shortcut in every
   translation.** `archive.header` in es/fr/de/ru/ja/ar included
   "F2 rename", copied from `net.header` where F2 does rename.
   Archive browsing (`archive_key` in `archive_ui.rs`) has no F2
   handler, so the hint promised a key that does nothing there.
   Removed the F2 clause from all six translations to match the
   English source and the actual key handling.
2. **`index.capped` dropped its guidance clause in all six
   translations** ("narrow roots in Settings → Index" was missing;
   only "capped for memory" remained). Restored in es/fr/de/ru/ja/ar.
3. **`mig.shortcuts_same` said "both systems" in all six
   translations** where English says "every system" (the product
   ships on Windows, Linux, and Mac). Fixed to "all/every systems"
   in es/fr/de/ru/ja/ar.
4. **Dropped qualifiers**: `dialog.trash_restore` lost "later" in
   es/fr/ru; `settings.shell_win_2` lost "exactly" in es/fr/de/ja.
   Restored.
5. **The partial catalogs were outside the parity checker.**
   `tools/check-i18n-parity.py` only read the full tables, and
   nothing at all checked `EXTRA_PLURALS` (the Rust
   `extra_catalog_completeness` test covered `EXTRA_STRINGS`
   placeholder *sets* only). The checker now also verifies the
   partial rows (5 cells, key exists in the full catalog,
   placeholder multisets vs English, empty/identical/script/
   whitespace/newline drift) and both plural tables' partial
   counterpart (reachable categories per
   `foundation::i18n::plural_category` — hi/pt one/other, zh/ko
   other, it one/many/other — no unreachable/duplicate categories,
   `{count}` present). Seeded-error check: a dropped placeholder,
   an orphan key, an unreachable plural category, and a missing
   `{count}` in the partial catalogs are each reported as errors
   (exit 1). The Rust test now asserts the same plural-category
   contract for `EXTRA_PLURALS`, and CI runs the parity checker
   (non-strict; the 24 pre-existing warnings are proper-noun/
   shortcut cells and 7 unused keys, unchanged by this audit).

No placeholder mismatches, missing/extra keys, empty cells, or
untranslated sentences were found in any catalog. No UI surface
changed layout; the edited strings are text corrections in
existing surfaces, so no new screenshots were taken.

## Still owed (native-speaker pass, issue #5 stays open)

- A native speaker per language for idiom and regional variants
  (es-ES vs es-419, pt-BR vs pt-PT — the partial Portuguese reads
  pt-BR). The Spanish catalog is at least internally consistent:
  tú imperatives in prompts, infinitives in menu labels, no usted
  forms found.
- Full-catalog promotion of hi/pt/zh/ko/it means translating the
  remaining 869 keys each; until then they remain honestly
  labeled partial with English fallback.
- Screenshot QA in each language for truncation/overflow at
  shipped window sizes beyond the existing settings shots in
  `screenshots/accessibility-i18n/`.
