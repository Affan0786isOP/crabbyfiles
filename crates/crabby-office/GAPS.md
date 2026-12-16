# Crabby Office — honest gaps

What exists (all in `crates/crabby-office`, pure Rust, no new
external dependencies, no telemetry):

- **Writer**: paragraph/run rich-text model (bold/italic/
  underline/strike, size, colour), paragraph styles
  (Title/Heading 1–3/Quote/Caption/Normal), alignment,
  bullet/numbered lists with restart numbering, tables
  (header row, column weights), find/replace, undo/redo,
  plain-text and Markdown-subset import/export, and the own
  line format `CRABDOC 1` (`.crabdoc`).
- **Sheets**: sparse cells, formula lexer/parser/evaluator
  (refs, `$` refs, ranges, `+ - * / ^ % &`, comparisons,
  parentheses), functions SUM, AVERAGE/AVG, MIN, MAX, COUNT,
  COUNTA, PRODUCT, ABS, SQRT, ROUND, POWER, MOD, IF, IFERROR,
  AND, OR, NOT, LEN, UPPER, LOWER, TRIM, CONCAT, LEFT, RIGHT,
  MID, INDEX, PI; cycle detection (`#CYCLE!`), spreadsheet
  error codes, number formats (General/0.00/Percent/Currency/
  thousands), insert-row with formula-ref shifting, row sort,
  undo/redo, CSV import/export, own format `CRABSHEET 1`
  (`.crabsheet`).
- **Slides**: decks of slides (Title / Title+Content /
  Two Column / Section / Blank layouts), ordered shapes
  (text box, rect, rounded rect, ellipse, triangle, line,
  arrow, bar chart with data), z-order reorder, duplicate/
  move/delete slides, speaker notes, outline export, undo/
  redo, own format `CRABDECK 1` (`.crabdeck`).
- **UI**: one window, app switcher + ribbon (File/Home/
  Insert/… tabs with grouped tools), Writer ruler + navigation
  + style gallery, Sheets formula bar + grid + chart/stats
  inspector, Slides thumbnail rail + canvas + notes + layout/
  shape inspector, in Light/Dark/Glass on `crabby-suite-ui`.

What does **not** exist — no compatibility is claimed:

- **No OOXML**: `.docx`, `.xlsx`, `.pptx` cannot be opened or
  saved. **No ODF** (`.odt`/`.ods`/`.odp`) either. The own
  formats above plus plain text / Markdown subset / CSV /
  outline are the only file IO. Ctrl+S writes the own format
  into the working directory; there is no file dialog yet.
- Writer editing is append-oriented in the window: typing goes
  to the current paragraph (click a heading/style to target
  it); there is no mouse text selection, no drag, no spell
  check, no images, no headers/footers beyond the drawn hints,
  no pagination engine (page 2 thumbnail is illustrative), no
  print/PDF export, no track changes or comments.
- Sheets is a single sheet (the `+` tab button is drawn but
  multi-sheet workbooks are not implemented), no charts as
  cell objects (the inspector chart is derived from D2:D7),
  no pivot tables, conditional formatting, data validation,
  named ranges, array formulas, dates/times, or
  VLOOKUP/XLOOKUP. Formula range expansion is capped.
- Slides has no transitions/animations, no presenter view,
  no image shapes, no rotation (shapes are axis-aligned), no
  freeform paths, and text editing appends to the selected
  shape rather than offering an in-place caret.
- No collaboration, cloud sync, macros, or plug-ins.
- Verification is VM/CI only: unit tests plus headless
  screenshot renders. Nothing here has been run on real
  Windows or macOS hardware.
