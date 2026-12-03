# The renderer's own fonts

The renderer compiles in two fonts, `Font::Sans` and `Font::Mono`, so every program draws text with nothing to load (ADR-0052). The owner chose them from sheets the engine drew of five candidates each. Each is four faces, one for each weight and slant a run asks for (`Weight::{Regular, Bold}`, `Slant::{Upright, Italic}`), and every face falls back to a colour emoji font, compiled in too.

- `IBMPlexSans-Regular.ttf`, `IBMPlexSans-Bold.ttf`, `IBMPlexSans-Italic.ttf`, and `IBMPlexSans-BoldItalic.ttf` are IBM Plex Sans Regular, Bold, Italic, and Bold Italic, from IBM's release `@ibm/plex-sans@1.1.0` (https://github.com/IBM/plex, `fonts/complete/ttf/`). They are `Font::Sans`.
- `IBMPlexMono-Regular.ttf`, `IBMPlexMono-Bold.ttf`, `IBMPlexMono-Italic.ttf`, and `IBMPlexMono-BoldItalic.ttf` are IBM Plex Mono Regular, Bold, Italic, and Bold Italic, from the google/fonts repository (`ofl/ibmplexmono`), the same faces IBM releases. They are `Font::Mono`.

- `NotoColorEmoji.ttf` is Noto Color Emoji, from the googlefonts/noto-emoji release `v2026-09-24-unicode18_0` (https://github.com/googlefonts/noto-emoji, `2D/fonts/NotoColorEmoji.ttf`, SHA-256 `15671215ab769fdc7162a045d56fd7d7e477c51b04e6b3c761d914d8fdd6cc44`). Its glyphs are PNG images, in `CBDT`, at one size, 109 pixels to the em. It is the fallback of every face of both.

All ten are static TrueType files, copied unchanged, and licensed under the SIL Open Font License 1.1: IBM Plex's text is in `OFL.txt`, and Noto Color Emoji's, as its release ships it, in `NotoColorEmoji-OFL.txt`. "Plex" is a Reserved Font Name: a changed copy may not be called Plex.
