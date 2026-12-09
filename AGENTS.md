# Agent instructions

The repository is https://github.com/NanJishen/jshot. Before planning feature or UX work, read [DESIGN.md](DESIGN.md) for the product design and the current interaction decisions, and update it when agreed interactions change.

Routine validation must leave the user's desktop usable: prefer unit and offscreen checks (`cargo test --locked`). Never launch cursor/focus-driving smoke, theme, stroke replay, preview, or showcase scripts on the user's desktop unless they have explicitly made it available for that run. An instruction to test or validate alone does not make the desktop available. These scripts can require exclusive pointer ownership throughout execution, not just startup; do not automatically retry if the user moves the mouse. Keep real input, focus, clipboard, and presentation qualification separate from offscreen results.
