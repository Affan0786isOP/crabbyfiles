#!/bin/sh
# Third-party reader checks for the crabby-pdf fixtures.
# Not part of `cargo test`: CI images are not required to
# carry poppler/Ghostscript. Each check runs when its tool
# exists and prints SKIP when it does not, so a green run
# never silently means "nothing was checked" -- read the
# output. Provenance and the known Ed25519-CMS validation
# limit are documented in README.md next to this script.
set -u
cd "$(dirname "$0")"
fail=0

check() { # name, then command...; fails on nonzero exit or stderr noise
    name=$1; shift
    if ! command -v "$1" >/dev/null 2>&1; then
        echo "SKIP $name ($1 not installed)"
        return
    fi
    out=$("$@" 2>&1 >/dev/null)
    rc=$?
    if [ $rc -ne 0 ] || [ -n "$out" ]; then
        echo "FAIL $name (exit $rc): $out"
        fail=1
    else
        echo "OK   $name"
    fi
}

expect() { # name, needle, then command producing stdout
    name=$1; needle=$2; shift 2
    if ! command -v "$1" >/dev/null 2>&1; then
        echo "SKIP $name ($1 not installed)"
        return
    fi
    if "$@" 2>/dev/null | grep -qF "$needle"; then
        echo "OK   $name"
    else
        echo "FAIL $name (missing: $needle)"
        fail=1
    fi
}

expect_absent() { # name, needle, then command producing stdout
    name=$1; needle=$2; shift 2
    if ! command -v "$1" >/dev/null 2>&1; then
        echo "SKIP $name ($1 not installed)"
        return
    fi
    if "$@" 2>/dev/null | grep -qF "$needle"; then
        echo "FAIL $name (unexpected: $needle)"
        fail=1
    else
        echo "OK   $name"
    fi
}

for f in gs-r3-128-empty-user.pdf libreoffice-producer.pdf \
         crabby-baked.pdf crabby-signed.pdf; do
    check "pdfinfo $f" pdfinfo "$f"
    check "gs render $f" gs -q -dBATCH -dNOPAUSE -sDEVICE=nullpage "$f"
done

# Metadata must survive Crabby's incremental updates: the
# newest trailer carries /Info forward (regression check;
# poppler does not fall back through /Prev for it).
expect "baked title" "Title:           Crabby PDF Sample" pdfinfo crabby-baked.pdf
expect "signed title" "Title:           Crabby PDF Sample" pdfinfo crabby-signed.pdf
expect "baked annotation text" "Margin thought" pdftotext crabby-baked.pdf -

# Encrypted producer fixtures open with their passwords and
# report the expected handler.
expect "gs r2 encrypted" "algorithm:RC4" pdfinfo -upw userpw gs-r2-40-user.pdf
expect "lo encrypted r3" "print:no copy:no change:no addNotes:no algorithm:RC4" \
    pdfinfo -upw crabby-user libreoffice-encrypted-r3.pdf
expect "lo encrypted title" "CrabbyFiles Encrypted Producer Corpus" \
    pdfinfo -opw crabby-owner libreoffice-encrypted-r3.pdf

# Optional-content (layers) cross-check, poppler 24.02.
# Agreement: BaseState/ON/OFF groups extract exactly as
# Crabby extracts them (Base/Annotation/Locked visible,
# Draft hidden). Known divergence, pinned here so a poppler
# change is noticed, not silently absorbed: poppler ignores
# /Intent, so the /Design-intent Print marks group listed in
# /OFF is hidden by pdftotext, while Crabby (ISO 32000
# intent rules, Acrobat/PDFium behaviour) shows it on screen.
# The context fixture's Zoom/Language/User /AS applications
# are not evaluated by pdftotext at all: with BaseState /ON
# every group extracts, where Crabby at the default context
# (100% zoom, no locale, no identity) shows only Base. See
# README.md in this directory for the full table; Acrobat
# itself is not available on the QA VM and is not claimed.
check "pdfinfo crabby-layers.pdf" pdfinfo crabby-layers.pdf
check "pdfinfo crabby-layers-context.pdf" pdfinfo crabby-layers-context.pdf
expect "layers title" "Title:           Layered Crabby PDF" pdfinfo crabby-layers.pdf
expect "layers base visible" "Base layer" pdftotext crabby-layers.pdf -
expect "layers annotation visible" "Annotation layer" pdftotext crabby-layers.pdf -
expect "layers locked visible" "Locked frame" pdftotext crabby-layers.pdf -
expect_absent "layers draft hidden" "Draft layer secret" pdftotext crabby-layers.pdf -
expect_absent "layers print marks poppler intent divergence" "Print marks" pdftotext crabby-layers.pdf -
expect "context base visible" "Base layer" pdftotext crabby-layers-context.pdf -
expect "context zoom poppler AS divergence" "Zoom detail layer" pdftotext crabby-layers-context.pdf -
expect "context language poppler AS divergence" "French layer" pdftotext crabby-layers-context.pdf -
expect "context user poppler AS divergence" "Reviewer layer" pdftotext crabby-layers-context.pdf -
check "pdftoppm layers" pdftoppm -png -r 36 -singlefile crabby-layers.pdf "${TMPDIR:-/tmp}/crabby-layers-check"
check "pdftoppm context layers" pdftoppm -png -r 36 -singlefile crabby-layers-context.pdf "${TMPDIR:-/tmp}/crabby-layers-context-check"

# Filled-form write-back: values + regenerated appearances
# must read in poppler (appearance text extracts, AcroForm
# and metadata survive the incremental update).
check "pdfinfo crabby-filled.pdf" pdfinfo crabby-filled.pdf
expect "filled form type" "Form:            AcroForm" pdfinfo crabby-filled.pdf
expect "filled title" "Title:           Crabby PDF Sample" pdfinfo crabby-filled.pdf
expect "filled appearance text" "Ada Lovelace" pdftotext crabby-filled.pdf -
check "pdftoppm filled" pdftoppm -png -r 36 -singlefile crabby-filled.pdf "${TMPDIR:-/tmp}/crabby-filled-check"

# Signature structure parses in poppler. CMS validation is
# expected to fail on readers without RFC 8419 Ed25519 CMS
# support (NSS/OpenSSL 3.0); that is reported, not hidden,
# and does not fail this script -- see README.md.
expect "pdfsig field" "Signature Field Name: Signature1" pdfsig crabby-signed.pdf
expect "pdfsig coverage" "Total document signed" pdfsig crabby-signed.pdf
if command -v pdfsig >/dev/null 2>&1; then
    pdfsig crabby-signed.pdf 2>/dev/null | grep "Signature Validation" \
        | sed 's/^/NOTE pdfsig /'
fi

# Embedded files: poppler lists both attachments (the
# nested /Kids entry included), matching Crabby's model.
check "pdfinfo crabby-attachments.pdf" pdfinfo crabby-attachments.pdf
expect "attachments count" "2 embedded files" pdfdetach -list crabby-attachments.pdf
expect "attachments notes" "notes.txt" pdfdetach -list crabby-attachments.pdf
expect "attachments csv" "data.csv" pdfdetach -list crabby-attachments.pdf

exit $fail
