//! The letter styles TeX sets math in, each a run of Unicode's mathematical alphanumeric symbols (U+1D400 to U+1D7FF),
//! so one face of `Font::Math` draws them all: a math italic `x` is the character U+1D465, a double-struck `R` is
//! `ℝ`. Unicode left out the letters it had already encoded among its letterlike symbols (U+2100 to U+214F), such as
//! the italic `h`, `ℎ`, and the script `ℳ`; their places in the runs are reserved and empty, so each is mapped to its
//! older character.

/// The style a letter or digit is set in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alphabet {
    /// TeX's own for math: Latin letters and lowercase Greek italic, uppercase Greek and digits upright.
    Math,
    /// Upright, as written (`\mathrm`, `\text`).
    Roman,
    /// Every letter italic, uppercase Greek too (`\mathit`).
    Italic,
    /// Upright bold (`\mathbf`).
    Bold,
    /// Bold, letters italic as in [`Alphabet::Math`] (`\boldsymbol`, `\bm`).
    BoldItalic,
    /// Script capitals (`\mathcal`, `\mathscr`).
    Script,
    /// Fraktur (`\mathfrak`).
    Fraktur,
    /// Double-struck, blackboard bold (`\mathbb`).
    DoubleStruck,
    /// Sans-serif (`\mathsf`).
    SansSerif,
    /// Monospace (`\mathtt`).
    Monospace,
}

/// Where a style's runs begin: capital `A`, small `a`, and digit `0`, when it has each.
struct Runs {
    capital: Option<u32>,
    small: Option<u32>,
    digit: Option<u32>,
    capital_greek: Option<u32>,
    small_greek: Option<u32>,
}

/// The letters Unicode left out of each style's run, at their reserved places, with the letterlike symbol each is.
const HOLES: [(char, char); 24] = [
    ('\u{1d455}', '\u{210e}'), // italic h
    ('\u{1d49d}', '\u{212c}'), // script B
    ('\u{1d4a0}', '\u{2130}'), // script E
    ('\u{1d4a1}', '\u{2131}'), // script F
    ('\u{1d4a3}', '\u{210b}'), // script H
    ('\u{1d4a4}', '\u{2110}'), // script I
    ('\u{1d4a7}', '\u{2112}'), // script L
    ('\u{1d4a8}', '\u{2133}'), // script M
    ('\u{1d4ad}', '\u{211b}'), // script R
    ('\u{1d4ba}', '\u{212f}'), // script e
    ('\u{1d4bc}', '\u{210a}'), // script g
    ('\u{1d4c4}', '\u{2134}'), // script o
    ('\u{1d506}', '\u{212d}'), // Fraktur C
    ('\u{1d50b}', '\u{210c}'), // Fraktur H
    ('\u{1d50c}', '\u{2111}'), // Fraktur I
    ('\u{1d515}', '\u{211c}'), // Fraktur R
    ('\u{1d51d}', '\u{2128}'), // Fraktur Z
    ('\u{1d53a}', '\u{2102}'), // double-struck C
    ('\u{1d53f}', '\u{210d}'), // double-struck H
    ('\u{1d545}', '\u{2115}'), // double-struck N
    ('\u{1d547}', '\u{2119}'), // double-struck P
    ('\u{1d548}', '\u{211a}'), // double-struck Q
    ('\u{1d549}', '\u{211d}'), // double-struck R
    ('\u{1d551}', '\u{2124}'), // double-struck Z
];

/// The Greek letter variants TeX names (`\varepsilon` and its kin are among the plain letters), in the order each
/// styled Greek run sets them after its small omega and partial differential.
const GREEK_VARIANTS: [char; 6] = ['\u{03f5}', '\u{03d1}', '\u{03f0}', '\u{03d5}', '\u{03f1}', '\u{03d6}'];

impl Alphabet {
    /// Where its runs begin.
    const fn runs(self) -> Runs {
        let none = Runs { capital: None, small: None, digit: None, capital_greek: None, small_greek: None };
        match self {
            Self::Math => Runs { capital: Some(0x1d434), small: Some(0x1d44e), small_greek: Some(0x1d6fc), ..none },
            Self::Roman => none,
            Self::Italic => Runs {
                capital: Some(0x1d434),
                small: Some(0x1d44e),
                capital_greek: Some(0x1d6e2),
                small_greek: Some(0x1d6fc),
                digit: None,
            },
            Self::Bold => Runs {
                capital: Some(0x1d400),
                small: Some(0x1d41a),
                digit: Some(0x1d7ce),
                capital_greek: Some(0x1d6a8),
                small_greek: Some(0x1d6c2),
            },
            Self::BoldItalic => Runs {
                capital: Some(0x1d468),
                small: Some(0x1d482),
                digit: Some(0x1d7ce),
                capital_greek: Some(0x1d6a8),
                small_greek: Some(0x1d736),
            },
            Self::Script => Runs { capital: Some(0x1d49c), small: Some(0x1d4b6), ..none },
            Self::Fraktur => Runs { capital: Some(0x1d504), small: Some(0x1d51e), ..none },
            Self::DoubleStruck => Runs { capital: Some(0x1d538), small: Some(0x1d552), digit: Some(0x1d7d8), ..none },
            Self::SansSerif => Runs { capital: Some(0x1d5a0), small: Some(0x1d5ba), digit: Some(0x1d7e2), ..none },
            Self::Monospace => Runs { capital: Some(0x1d670), small: Some(0x1d68a), digit: Some(0x1d7f6), ..none },
        }
    }

    /// `character` in this style: itself when the style has no form of it (a symbol, a script digit).
    #[must_use]
    pub fn styled(self, character: char) -> char {
        let runs = self.runs();
        let code = u32::from(character);
        let mapped = match character {
            'A'..='Z' => runs.capital.map(|start| start + code - u32::from('A')),
            'a'..='z' => runs.small.map(|start| start + code - u32::from('a')),
            '0'..='9' => runs.digit.map(|start| start + code - u32::from('0')),
            '\u{0391}'..='\u{03a9}' => runs.capital_greek.map(|start| start + code - 0x0391),
            '\u{03b1}'..='\u{03c9}' => runs.small_greek.map(|start| start + code - 0x03b1),
            // Each styled capital Greek run ends with its nabla, and each small one with its partial differential.
            '\u{2207}' => runs.capital_greek.map(|start| start + 25),
            '\u{2202}' => runs.small_greek.map(|start| start + 25),
            _ => GREEK_VARIANTS
                .iter()
                .zip(26..)
                .find(|(variant, _)| **variant == character)
                .and_then(|(_, offset)| runs.small_greek.map(|start| start + offset)),
        };
        let Some(styled) = mapped.and_then(char::from_u32) else {
            return character;
        };

        HOLES.iter().find(|(hole, _)| *hole == styled).map_or(styled, |(_, letterlike)| *letterlike)
    }

    /// `text`, each character [styled](Self::styled).
    #[must_use]
    pub fn style(self, text: &str) -> String {
        text.chars().map(|character| self.styled(character)).collect()
    }
}
