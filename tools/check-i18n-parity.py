#!/usr/bin/env python3
"""i18n catalog parity checker for CrabbyFiles.

Catalogs are Rust tables, not data files:
  crates/app/src/i18n.rs          STRINGS  + PLURALS
  crates/app/src/i18n_dialogs.rs  *_STRINGS tables
  crates/app/src/i18n_extra.rs    EXTRA_STRINGS + EXTRA_PLURALS
Each full row is `("key", [en, es, fr, de, ru, ja, ar])` (order =
FULL_LANGUAGES in i18n.rs); each partial row is
`("key", [hi, pt, zh, ko, it])` (order = EXTRA_LANGUAGES) and must
name a key that exists in the full tables. This script goes beyond
the in-tree `catalog_completeness` test (non-empty cells, placeholder
*sets*, duplicate keys) by checking:

  errors (exit 1)
    - duplicate keys, rows with != 7 (full) / != 5 (partial) cells,
      empty cells, partial keys missing from the full catalog
    - placeholder *multiset* mismatch vs English (a dropped second
      {name} passes a set check but renders wrong), malformed braces
      (unmatched, `{}`, `{0}`, `{ name }`)
    - plural forms (full and partial): every category reachable via
      foundation::i18n::plural_category must be present per language,
      no unreachable/duplicate categories, {count} present except in
      Arabic zero/one/two (where the numeral is spelled by the form)
    - call sites: literal t()/tf()/tn() keys missing from the catalog,
      t() on a key that needs placeholders, tf() arg names not exactly
      matching the English placeholders, tn() on a non-plural key
  warnings (exit 0; --strict makes them errors)
    - cell identical to English (possible untranslated string;
      proper nouns / shortcuts legitimately match)
    - ru/ja/ar/hi/zh/ko cell with none of that language's script
    - catalog key never referenced anywhere else in crates/app/src
      (string-literal scan, so key tables for dynamic t(key) count)
    - leading/trailing whitespace or newline-count drift vs English

Usage: python3 tools/check-i18n-parity.py [--strict] [--verbose]
Run from anywhere; paths resolve relative to this file's repo root.
"""

import os
import stat
import re
import sys
from collections import Counter, defaultdict
from pathlib import Path


MAX_READ_BYTES = 8 * 1024 * 1024


def _read_bounded(path, limit, head=False):
    """Read at most limit bytes from a regular file, refusing
    non-regular files (a fifo in the checked tree must not hang the
    checker) and files over the limit (proven by reading limit+1
    bytes, not by trusting metadata)."""
    fd = os.open(path, os.O_RDONLY | getattr(os, "O_NONBLOCK", 0))
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise OSError(f"refusing to read non-regular file: {path}")
        chunks, total = [], 0
        while total < limit + (0 if head else 1):
            chunk = os.read(fd, min(65536, limit + (0 if head else 1) - total))
            if not chunk:
                break
            chunks.append(chunk)
            total += len(chunk)
        if not head and total > limit:
            raise OSError(f"file exceeds {limit} bytes: {path}")
        return b"".join(chunks)
    finally:
        os.close(fd)


def read_text_bounded(path, errors="strict"):
    return _read_bounded(path, MAX_READ_BYTES).decode("utf-8", errors)


def read_bytes_bounded(path):
    return _read_bounded(path, MAX_READ_BYTES)


def read_head_bounded(path, count):
    return _read_bounded(path, count, head=True)

ROOT = Path(__file__).resolve().parent.parent
CATALOG_FILES = [
    ROOT / "crates/app/src/i18n.rs",
    ROOT / "crates/app/src/i18n_dialogs.rs",
]
EXTRA_FILE = ROOT / "crates/app/src/i18n_extra.rs"
APP_SRC = ROOT / "crates/app/src"
LANGS = ["en", "es", "fr", "de", "ru", "ja", "ar"]
EXTRA_LANGS = ["hi", "pt", "zh", "ko", "it"]

# Categories foundation::i18n::plural_category can actually return per
# shipped language. (CLDR also gives fr a "many" for exact millions;
# the foundation rule does not implement it, so a fr many form would be
# dead data -- flagged here as unreachable if added before the rule.)
REACHABLE = {
    "en": {"one", "other"},
    "es": {"one", "many", "other"},
    "fr": {"one", "other"},
    "de": {"one", "other"},
    "ru": {"one", "few", "many", "other"},
    "ja": {"other"},
    "ar": {"zero", "one", "two", "few", "many", "other"},
    # Partial catalogs (foundation rules: hi/pt 0-and-1 are "one",
    # zh/ko no-plural, it one + exact-millions many).
    "hi": {"one", "other"},
    "pt": {"one", "other"},
    "zh": {"other"},
    "ko": {"other"},
    "it": {"one", "many", "other"},
}

STRING_RE = re.compile(r'"((?:\\.|[^"\\])*)"', re.S)
KEY_RE = re.compile(r"^[a-z][a-z0-9_]*(\.[a-z0-9_]+)+$")
PLACEHOLDER_RE = re.compile(r"\{([^{}]*)\}")
# Keys whose braces are literal documentation of the batch-rename
# placeholder syntax, shown via t() on purpose -- parity across locales
# still applies, substitution/malformed checks do not.
LITERAL_PLACEHOLDER_KEYS = {"batch.pattern_ph", "batch.placeholders"}


def unescape(s):
    return (
        s.replace('\\"', '"')
        .replace("\\\\", "\\")
        .replace("\\n", "\n")
        .replace("\\t", "\t")
        .replace("\\r", "\r")
    )


def strings_in(text):
    return [unescape(m.group(1)) for m in STRING_RE.finditer(text)]


def parse_catalog_rows(text):
    """Yield (key, [cells]) for `("key", [ ... ])` rows.

    Bracket-depth scan from the `[` after the key so `]` inside a
    translated string cannot truncate the row early (strings are
    skipped as units). PLURALS rows (`("key", &[ &[ (Cat, "...") ] ])`)
    do not match because `&[` follows the key, not `[`.
    """
    for m in re.finditer(r'\(\s*"([a-z][a-z0-9_.]*)"\s*,\s*\[', text):
        key, i, depth = m.group(1), m.end() - 1, 0
        start = i
        while i < len(text):
            c = text[i]
            if c == '"':
                i = STRING_RE.match(text, i).end()
                continue
            if c == "[":
                depth += 1
            elif c == "]":
                depth -= 1
                if depth == 0:
                    break
            i += 1
        yield key, strings_in(text[start : i + 1])


def parse_plurals(text):
    """Yield (key, [[(category, template), ...] per language]) from PLURALS."""
    m = re.search(r"const PLURALS.*?\n\];", text, re.S)
    if not m:
        return
    body = m.group(0)
    # Split into per-key chunks at `("key",` at row indentation.
    chunks = re.split(r'\n        "([a-z][a-z0-9_.]*)",', body)
    # chunks: [prelude, key, rest, key, rest, ...]
    for key, rest in zip(chunks[1::2], chunks[2::2]):
        per_lang = []
        # Each language is a `&[ (PluralCategory::X, "..."), ... ]` group;
        # split on the `&[` that opens a group at 12-space indent.
        for group in re.split(r"\n            &\[", rest)[1:]:
            forms = [
                (cat.lower(), unescape(tpl))
                for cat, tpl in re.findall(
                    r'PluralCategory::(\w+),\s*"((?:\\.|[^"\\])*)"', group
                )
            ]
            if forms:
                per_lang.append(forms)
        yield key, per_lang


def parse_extra_plurals(text):
    """Yield (key, [[(category, template), ...] per language]) from
    EXTRA_PLURALS in i18n_extra.rs. Same shape as PLURALS except each
    language group is one `&[(foundation::i18n::PluralCategory::X,
    "..."), ...]` line and there are 5 languages, not 7."""
    m = re.search(r"const EXTRA_PLURALS.*?\n\];", text, re.S)
    if not m:
        return
    body = m.group(0)
    chunks = re.split(r'\n    \("([a-z][a-z0-9_.]*)",', body)
    for key, rest in zip(chunks[1::2], chunks[2::2]):
        per_lang = []
        for group in re.split(r"\n        &\[", rest)[1:]:
            forms = [
                (cat.lower(), unescape(tpl))
                for cat, tpl in re.findall(
                    r'PluralCategory::(\w+),\s*"((?:\\.|[^"\\])*)"', group
                )
            ]
            if forms:
                per_lang.append(forms)
        yield key, per_lang


def placeholders(template):
    """(Counter of names, list of malformed-brace problems)."""
    problems = []
    stripped = template.replace("{{", "").replace("}}", "")
    names = PLACEHOLDER_RE.findall(stripped)
    for name in names:
        if not re.fullmatch(r"[a-z][a-z0-9_]*", name):
            problems.append(f"malformed placeholder {{{name}}}")
    residue = PLACEHOLDER_RE.sub("", stripped)
    if "{" in residue or "}" in residue:
        problems.append("unmatched brace")
    return Counter(names), problems


def script_of(lang, cell):
    """True if cell contains the script expected for ru/ja/ar."""
    ranges = {
        "ru": [(0x0400, 0x04FF)],
        "ja": [(0x3040, 0x30FF), (0x4E00, 0x9FFF), (0xFF66, 0xFF9D)],
        "ar": [(0x0600, 0x06FF), (0x0750, 0x077F), (0xFB50, 0xFDFF), (0xFE70, 0xFEFF)],
        "hi": [(0x0900, 0x097F)],
        "zh": [(0x4E00, 0x9FFF)],
        "ko": [(0xAC00, 0xD7A3), (0x1100, 0x11FF)],
    }.get(lang)
    if ranges is None:
        return True
    return any(lo <= ord(c) <= hi for c in cell for lo, hi in ranges)


def run():
    args = sys.argv[1:]
    if (any(a not in ("--strict", "--verbose") for a in args)
            or len(set(args)) != len(args)):
        print("usage: check-i18n-parity.py [--strict] [--verbose]",
              file=sys.stderr)
        return 2
    strict = "--strict" in args
    verbose = "--verbose" in args
    errors, warnings = [], []

    rows = {}  # key -> cells
    for path in CATALOG_FILES:
        text = read_text_bounded(path)
        for key, cells in parse_catalog_rows(text):
            if key in rows:
                errors.append(f"duplicate key {key} ({path.name})")
            rows[key] = cells

    identical = defaultdict(list)
    for key, cells in sorted(rows.items()):
        if len(cells) != len(LANGS):
            errors.append(f"{key}: {len(cells)} cells, expected {len(LANGS)}")
            continue
        en_ph, en_problems = placeholders(cells[0])
        for p in [] if key in LITERAL_PLACEHOLDER_KEYS else en_problems:
            errors.append(f"{key} [en]: {p}")
        for lang, cell in zip(LANGS, cells):
            if not cell.strip():
                errors.append(f"{key} [{lang}]: empty cell")
                continue
            ph, problems = placeholders(cell)
            if key in LITERAL_PLACEHOLDER_KEYS:
                problems = []
            for p in problems:
                errors.append(f"{key} [{lang}]: {p}")
            if ph != en_ph:
                errors.append(
                    f"{key} [{lang}]: placeholders {dict(ph)} != en {dict(en_ph)}"
                )
            if lang != "en" and cell == cells[0]:
                identical[lang].append(key)
            if lang in ("ru", "ja", "ar") and not script_of(lang, cell):
                warnings.append(f"{key} [{lang}]: no {lang} script: {cell!r}")
            # ja suffix fragments attach with a fullwidth paren and no
            # leading space; fr puts a space before ; : ! ? -- both are
            # correct typography, not drift.
            ja_attach = lang == "ja" and (cell[:1] in "（【「" or cell.endswith("。"))
            fr_punct = lang == "fr" and cell[:1].isspace() and cell[1:2] in ";:!?"
            if not (ja_attach or fr_punct) and (
                cell[:1].isspace(),
                cell[-1:].isspace(),
            ) != (cells[0][:1].isspace(), cells[0][-1:].isspace()):
                warnings.append(f"{key} [{lang}]: edge-whitespace drift vs en")
            if cell.count("\n") != cells[0].count("\n"):
                warnings.append(f"{key} [{lang}]: newline count drift vs en")

    # ---- partial catalogs (i18n_extra.rs) ----
    extra_rows = {}
    extra_text = read_text_bounded(EXTRA_FILE)
    for key, cells in parse_catalog_rows(extra_text):
        if key in extra_rows:
            errors.append(f"duplicate extra key {key} ({EXTRA_FILE.name})")
        extra_rows[key] = cells
    for key, cells in sorted(extra_rows.items()):
        if len(cells) != len(EXTRA_LANGS):
            errors.append(
                f"extra {key}: {len(cells)} cells, expected {len(EXTRA_LANGS)}"
            )
            continue
        if key not in rows:
            errors.append(f"extra {key}: not in full catalog (orphan translation)")
            continue
        en = rows[key][0]
        en_ph, _ = placeholders(en)
        for lang, cell in zip(EXTRA_LANGS, cells):
            if not cell.strip():
                errors.append(f"extra {key} [{lang}]: empty cell")
                continue
            ph, problems = placeholders(cell)
            if key in LITERAL_PLACEHOLDER_KEYS:
                problems = []
            for p in problems:
                errors.append(f"extra {key} [{lang}]: {p}")
            if ph != en_ph:
                errors.append(
                    f"extra {key} [{lang}]: placeholders {dict(ph)} != en {dict(en_ph)}"
                )
            if cell == en:
                identical[lang].append(key)
            if lang in ("hi", "zh", "ko") and not script_of(lang, cell):
                warnings.append(f"extra {key} [{lang}]: no {lang} script: {cell!r}")
            if (cell[:1].isspace(), cell[-1:].isspace()) != (
                en[:1].isspace(),
                en[-1:].isspace(),
            ):
                warnings.append(f"extra {key} [{lang}]: edge-whitespace drift vs en")
            if cell.count("\n") != en.count("\n"):
                warnings.append(f"extra {key} [{lang}]: newline count drift vs en")

    # ---- plurals ----
    plural_keys = {}
    text = read_text_bounded(CATALOG_FILES[0])
    for key, per_lang in parse_plurals(text):
        plural_keys[key] = per_lang
        if len(per_lang) != len(LANGS):
            errors.append(f"plural {key}: {len(per_lang)} languages, expected 7")
            continue
        for lang, forms in zip(LANGS, per_lang):
            cats = [c for c, _ in forms]
            if len(cats) != len(set(cats)):
                errors.append(f"plural {key} [{lang}]: duplicate categories {cats}")
            missing = REACHABLE[lang] - set(cats)
            extra = set(cats) - REACHABLE[lang]
            if missing:
                errors.append(
                    f"plural {key} [{lang}]: missing reachable {sorted(missing)}"
                )
            if extra:
                errors.append(
                    f"plural {key} [{lang}]: unreachable categories {sorted(extra)}"
                )
            for cat, tpl in forms:
                ph, problems = placeholders(tpl)
                for p in problems:
                    errors.append(f"plural {key}.{cat} [{lang}]: {p}")
                if set(ph) - {"count"}:
                    errors.append(
                        f"plural {key}.{cat} [{lang}]: non-count placeholders {dict(ph)}"
                    )
                if "count" not in ph and not (lang == "ar" and cat in ("zero", "one", "two")):
                    errors.append(f"plural {key}.{cat} [{lang}]: missing {{count}}")
                if not tpl.strip():
                    errors.append(f"plural {key}.{cat} [{lang}]: empty")

    # ---- partial plurals (EXTRA_PLURALS) ----
    extra_plural_keys = {}
    for key, per_lang in parse_extra_plurals(extra_text):
        if key in extra_plural_keys:
            errors.append(f"duplicate extra plural key {key}")
        extra_plural_keys[key] = per_lang
        if key not in plural_keys:
            errors.append(f"extra plural {key}: not a plural key in full catalog")
        if len(per_lang) != len(EXTRA_LANGS):
            errors.append(
                f"extra plural {key}: {len(per_lang)} languages, "
                f"expected {len(EXTRA_LANGS)}"
            )
            continue
        for lang, forms in zip(EXTRA_LANGS, per_lang):
            cats = [c for c, _ in forms]
            if len(cats) != len(set(cats)):
                errors.append(
                    f"extra plural {key} [{lang}]: duplicate categories {cats}"
                )
            missing = REACHABLE[lang] - set(cats)
            extra_cats = set(cats) - REACHABLE[lang]
            if missing:
                errors.append(
                    f"extra plural {key} [{lang}]: missing reachable {sorted(missing)}"
                )
            if extra_cats:
                errors.append(
                    f"extra plural {key} [{lang}]: unreachable categories "
                    f"{sorted(extra_cats)}"
                )
            for cat, tpl in forms:
                ph, problems = placeholders(tpl)
                for p in problems:
                    errors.append(f"extra plural {key}.{cat} [{lang}]: {p}")
                if set(ph) - {"count"}:
                    errors.append(
                        f"extra plural {key}.{cat} [{lang}]: "
                        f"non-count placeholders {dict(ph)}"
                    )
                if "count" not in ph:
                    errors.append(f"extra plural {key}.{cat} [{lang}]: missing {{count}}")
                if not tpl.strip():
                    errors.append(f"extra plural {key}.{cat} [{lang}]: empty")

    # ---- call sites + references ----
    referenced = set()
    haystack = ""
    for path in sorted(APP_SRC.glob("*.rs")):
        src = read_text_bounded(path)
        if path == CATALOG_FILES[0]:
            src = src[src.index("fn catalog()") :]  # code + tests, not rows
        elif path in CATALOG_FILES:
            continue
        haystack += src
    for key in rows:
        if f'"{key}"' in haystack:
            referenced.add(key)
    call_re = re.compile(
        r'\b(?:i18n::)?(t|tf|tn)\(\s*"([a-z][a-z0-9_.]*)"', re.S
    )
    for path in sorted(APP_SRC.glob("*.rs")):
        src = read_text_bounded(path)
        # Call-site checks everywhere except catalog definitions in
        # i18n_dialogs.rs (no calls there) -- i18n.rs kind/place_label
        # use bare t("...") and are real call sites.
        for m in call_re.finditer(src):
            fn, key = m.group(1), m.group(2)
            where = f"{path.name}:{src[: m.start()].count(chr(10)) + 1}"
            referenced.add(key)
            if fn == "tn":
                if key not in plural_keys:
                    errors.append(f"{where}: tn({key!r}) is not a plural key")
                continue
            if key not in rows:
                errors.append(f"{where}: {fn}({key!r}) missing from catalog")
                continue
            en_ph, _ = placeholders(rows[key][0])
            if fn == "t" and en_ph and key not in LITERAL_PLACEHOLDER_KEYS:
                errors.append(
                    f"{where}: t({key!r}) needs placeholders {dict(en_ph)} (use tf)"
                )
            if fn == "tf":
                # Arg names are the ("name", ...) tuples in the &[ ... ]
                # immediately after the key; scan a bounded window and
                # take tuple-first strings until the closing `])`.
                # Balanced scan of the &[ ... ] arg list (strings and
                # char literals skipped as units).
                i = src.find("&[", m.end(), m.end() + 80)
                args = Counter()
                if i != -1:
                    depth, j = 0, i + 1
                    while j < len(src):
                        c = src[j]
                        if c == '"':
                            j = STRING_RE.match(src, j).end()
                            continue
                        if src.startswith("'\\''", j) or src.startswith('\'"\'', j):
                            j += 3
                            continue
                        if c == "[":
                            depth += 1
                        elif c == "]":
                            depth -= 1
                            if depth == 0:
                                break
                        j += 1
                    # Only tuples at depth 1 are this call's args; a
                    # nested tf() in an arg value has its own list.
                    args = Counter()
                    depth, j = 0, i + 1
                    while j < len(src):
                        c = src[j]
                        if c == '"':
                            j = STRING_RE.match(src, j).end()
                            continue
                        if c == "[":
                            depth += 1
                        elif c == "]":
                            depth -= 1
                            if depth == 0:
                                break
                        elif c == "(" and depth == 1:
                            m2 = re.match(
                                r'\(\s*"([a-z][a-z0-9_]*)"\s*,', src[j:]
                            )
                            if m2:
                                args[m2.group(1)] += 1
                        j += 1
                if args != en_ph:
                    errors.append(
                        f"{where}: tf({key!r}) args {dict(args)} != placeholders {dict(en_ph)}"
                    )

    unused = sorted(set(rows) - referenced)
    for key in unused:
        warnings.append(f"unused catalog key {key}")

    # ---- report ----
    print(f"catalog keys: {len(rows)}  plural keys: {len(plural_keys)}")
    for i, lang in enumerate(LANGS):
        filled = sum(1 for c in rows.values() if len(c) == 7 and c[i].strip())
        same = len(identical[lang]) if lang != "en" else 0
        print(
            f"  {lang}: {filled}/{len(rows)} cells filled"
            + (f", {same} identical to en" if lang != "en" else "")
        )
    print(
        f"partial catalog keys: {len(extra_rows)}  "
        f"partial plural keys: {len(extra_plural_keys)}"
    )
    for i, lang in enumerate(EXTRA_LANGS):
        filled = sum(1 for c in extra_rows.values() if len(c) == 5 and c[i].strip())
        print(
            f"  {lang} (partial): {filled}/{len(extra_rows)} cells filled, "
            f"{len(identical[lang])} identical to en"
        )
    if verbose:
        for lang in LANGS[1:] + EXTRA_LANGS:
            if identical[lang]:
                print(f"identical-to-en [{lang}]: {', '.join(identical[lang])}")
        if unused:
            print(f"unused keys ({len(unused)}): {', '.join(unused)}")
    for w in warnings:
        print(f"warning: {w}")
    for e in errors:
        print(f"ERROR: {e}")
    print(
        f"result: {len(errors)} error(s), {len(warnings)} warning(s)"
        + (" [strict]" if strict else "")
    )
    return 1 if errors or (strict and warnings) else 0


def main():
    try:
        return run()
    except (OSError, ValueError) as exc:
        print(f"ERROR: cannot read catalog/source: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, UnicodeDecodeError) as exc:
        print(f"cannot read checked tree: {exc}", file=sys.stderr)
        sys.exit(1)
