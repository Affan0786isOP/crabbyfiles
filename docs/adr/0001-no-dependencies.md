# ADR 0001: No dependencies above the OS
Status: Accepted (2026-12-13)
We build the entire stack in Rust with std only: platform, rendering, text,
widgets, parsers. OS APIs (Win32/COM, Wayland/X11/D-Bus) are the platform,
not dependencies. Rationale: reliability, identical cross-platform behavior,
low resource use, no framework/driver/webview risk, no licensing constraints.
Consequence: we own parser security; fuzz all untrusted-input parsers.
