# ADR 0001: No dependencies above the OS
Status: Superseded by ADR 0002 (2026-12-14). Kept for history;
the current policy is pure Rust, own UI engine, audited
pure-Rust crypto — no C, no frameworks.
We build the entire stack in Rust with std only: platform, rendering, text,
widgets, parsers. OS APIs (Win32/COM, Wayland/X11/D-Bus) are the platform,
not dependencies. Rationale: reliability, identical cross-platform behavior,
low resource use, no framework/driver/webview risk, no licensing constraints.
Consequence: we own parser security; fuzz all untrusted-input parsers.
