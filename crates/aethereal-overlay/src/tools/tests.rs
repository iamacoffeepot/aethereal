use super::*;
use crate::console::{Command, Console};
use aethereal_lattice::palette::{Opacity, Palette, Theme};
use aethereal_tools::{CommandLine, FlagsFault, Sheets};

#[test]
fn every_sheet_s_flags_fit_its_input() {
    // Catches a `#[flag]` an `Offer` refuses (`Offered::BadFlags`): the overlay's tools, or the chat's words, would be
    // missing from a running engine, and nothing would answer when they are called.
    let sheets: Vec<ToolSheet> = OverlayTools::sheets().into_iter().chain(chat_sheets()).collect();
    let refused: Vec<(&str, FlagsFault)> = sheets
        .iter()
        .filter_map(|sheet| CommandLine::of(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}

/// Bytes are shown in the largest power of 1,024 they reach and against their most as a share, so a figure a
/// thousand times off, or a share of the wrong way round, is caught.
#[test]
fn memory_is_shown_in_powers_of_1024() {
    let blobs = Against { bytes: 3 << 20, most: 1 << 30 };

    assert_eq!(bytes_shown(512), "512 B");
    assert_eq!(bytes_shown(1536), "1.5 KiB");
    assert_eq!(against(blobs), "3.0 MiB of 1.0 GiB (0%)");
    assert_eq!(against(Against { bytes: 7, most: 0 }), "7 B");
}

/// `set_theme` reads the theme named as its one word, none when left out, and refuses a word that names none; and
/// what it names becomes the palette, while naming none keeps it and answers which is in use. So a theme read from
/// the wrong flag, a list that switches, or an answer that names the theme before the switch is caught.
#[test]
fn set_theme_reads_its_word_and_switches_the_palette() {
    let mut console = Console::default();
    console.hear(Sheets { revision: 1, tools: vec![theme_sheet()] });
    let mut read = |line: &str| match console.submitted(line) {
        Command::Call { input, .. } => from_bytes::<ChooseTheme>(&input, &mut Budget::new(INPUT_BYTES)).ok(),
        Command::Blank | Command::Shown(_) | Command::Clear | Command::Refused(_) => None,
    };

    let stone = read("set_theme stone");
    let listed = read("set_theme");
    let unknown = read("set_theme pink");

    assert_eq!(stone.map(ChooseTheme::choice), Some(Choice::Switch(Theme::Stone)));
    assert_eq!(listed.map(ChooseTheme::choice), Some(Choice::List));
    assert_eq!(unknown, None);

    let (switched, answered) = chosen(&Palette::default(), Choice::Switch(Theme::Stone));
    let (kept, listing) = chosen(&switched, Choice::List);

    assert_eq!(switched, Palette::new(Theme::Stone));
    assert_eq!(kept, switched);
    assert_eq!(answered.current, "stone");
    assert_eq!(listing.current, "stone");
    assert_eq!(listing.themes, ["lichen", "slate", "stone", "bloom"]);
}

#[test]
fn set_opacity_reads_its_word_and_preserves_theme_across_switches() {
    // Catches `set_opacity` failing to parse its positional preset, resetting the active theme, or `set_theme`
    // dropping a configured opacity preset.
    let mut console = Console::default();
    console.hear(Sheets { revision: 1, tools: vec![opacity_sheet()] });
    let mut read = |line: &str| match console.submitted(line) {
        Command::Call { input, .. } => from_bytes::<ChooseOpacity>(&input, &mut Budget::new(INPUT_BYTES)).ok(),
        Command::Blank | Command::Shown(_) | Command::Clear | Command::Refused(_) => None,
    };

    assert_eq!(read("set_opacity solid").map(ChooseOpacity::choice), Some(OpacityChoice::Switch(Opacity::Solid)));
    assert_eq!(read("set_opacity").map(ChooseOpacity::choice), Some(OpacityChoice::List));
    assert_eq!(read("set_opacity glass"), None);

    let (solid, answered) = chosen_opacity(&Palette::new(Theme::Slate), OpacityChoice::Switch(Opacity::Solid));
    assert_eq!(solid, Palette::of(Theme::Slate, Opacity::Solid));
    assert_eq!(answered.current, "solid");
    assert_eq!(answered.opacities, ["translucent", "clear", "solid"]);

    let (rethemed, _) = chosen(&solid, Choice::Switch(Theme::Stone));
    assert_eq!(rethemed, Palette::of(Theme::Stone, Opacity::Solid));

    let (kept, listed) = chosen_opacity(&rethemed, OpacityChoice::List);
    assert_eq!(kept, rethemed);
    assert_eq!(listed.current, "solid");
}

#[test]
fn every_list_sheet_is_bounded() {
    // Catches a tool whose output carries an unbounded sequence without a limit and omitted count (ADR-0037).
    let sheets = OverlayTools::sheets().into_iter().chain(chat_sheets()).collect::<Vec<_>>();
    let refused: Vec<(&str, aethereal_tools::ListBoundFault)> = sheets
        .iter()
        // `memory` already bounds its top-N meters with `most`; `set_theme` and `set_opacity` return fixed built-in lists.
        .filter(|sheet| !&["memory", "set_theme", "set_opacity"].contains(&sheet.name.as_str()))
        .filter_map(|sheet| aethereal_tools::list_bound(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}
