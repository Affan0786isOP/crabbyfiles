# Microsoft Store listing (draft)

`listing.json` is the source of truth for the Store listing
text/assets; `validate-store-listing.py` checks Partner Center
constraints offline (field limits, https privacy URL,
no-telemetry declarations matching `docs/PRIVACY.md`,
screenshot sizes 1366x768..3840x2160, 300x300 store logo).

Run: `python3 packaging/windows/store-listing/validate-store-listing.py`
Tests: `python3 -m unittest discover -s packaging/windows/store-listing -p 'test_*.py'`

Known gap: current repo screenshots are 1180-1280 px wide, below
the Store 1366 px floor, so the validator fails until explorer
shots are recaptured at a larger window. Privacy page draft and
Partner Center declaration sheet: `docs/PRIVACY_STORE.md`.
MSIX packaging prep lives in `packaging/windows/msix/`;
nothing here submits or signs anything. The validator's unit
tests run in packaging.yml, and test-packaging.py pins the
live failure set to exactly the 4 known undersized
screenshots, so new drift (or a recapture) is caught.
