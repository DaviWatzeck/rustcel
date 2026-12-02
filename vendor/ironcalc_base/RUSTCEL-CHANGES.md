# IronCalc Base used by RUSTCEL

This directory contains the source of IronCalc Base 0.9.1 from crates.io, built locally through the RUSTCEL Cargo manifest. The upstream revision is eb9ca75bd99160c17902359d2d87225c4571c468. See LICENSE-MIT, LICENSE-Apache-2.0 and THIRD-PARTY-NOTICES.md for its licenses and notices.

RUSTCEL changes the formula lexer and parser to preserve structured table references in the formula tree, including current-row and unqualified column selectors. The evaluator resolves each reference against the current table dimensions and the calling cell. Formula formatting, relocation, and static analysis preserve these selectors. The tests exercise the preserved formula text and lookup behavior.

SUBTOTAL now builds a hidden-row lookup once per argument range for numeric operations, COUNT, and COUNTA. The variance operations 110 and 111 skip manually hidden rows, like the other operations in the 100 series.

Worksheet navigation accepts a grid-specific step function so keyboard jumps can skip hidden rows and columns while retaining the engine's data and merge rules.

The date formatter reproduces Excel's 1900 calendar display and carries rounded seconds across minute and day boundaries. It also supports fractional seconds through milliseconds and adds Brazilian Portuguese date and number conventions. Date format locale tags can select the tested Brazilian and US English calendar names. These changes preserve stored numeric values.

Rows containing text or other non-numeric cells are detected before allocating packed numeric storage. Fully numeric rows still use the same packing rules for consecutive columns and cell styles.

Structural edits can refresh the formula lookup for existing defined names without reparsing every shared cell formula. A defined name used in a formula preserves the shape of its cell or range reference. A deleted reference evaluates to #REF!.

Conditional cell comparisons resolve relative formulas at each destination cell. Differential styles retain inherited properties unless the rule supplies a replacement, and the grid can query cached conditional styles without constructing an overlay for every visible cell.

Named Excel icons retain their set and zero-based index in the conditional-format cache. The spreadsheet filter queries the cache and can distinguish identical symbols from different sets.

Row storage can detach, move, and restore a column band while leaving other columns in the same rows. A fully contained row moves in its existing representation.
