//! Host-side validation of text creation and run updates (ADR-0052).

use crate::text::{CreateText, MOST_RUN_BYTES, Outline, Run, SIZES, TextRefused, Wrap, widest_outline};

/// Checks a text before it is made: its size, its runs, its wrap width, its outline against its size, and that its
/// font and every font its runs name are kept, as `has_font` says.
///
/// # Errors
///
/// Why it would not be made as asked.
pub fn check(create: &CreateText, has_font: bool) -> Result<(), TextRefused> {
    check_size(create.size)?;
    check_runs(&create.runs)?;
    check_wrap(create.wrap)?;
    check_outline(create.outline, create.size)?;
    if !has_font {
        return Err(TextRefused::Font);
    }

    Ok(())
}

/// Checks that `size` falls within [`SIZES`].
///
/// # Errors
///
/// [`TextRefused::Size`] when `size` is out of range or NaN.
pub fn check_size(size: f32) -> Result<(), TextRefused> {
    let (smallest, largest) = SIZES;
    if !(smallest..=largest).contains(&size) {
        return Err(TextRefused::Size);
    }

    Ok(())
}

/// Checks that `outline`'s width is within `0.0..=widest_outline(size)`.
///
/// # Errors
///
/// [`TextRefused::Outline`] when the outline width is negative, NaN, or wider than `size` allows.
pub fn check_outline(outline: Outline, size: f32) -> Result<(), TextRefused> {
    if let Outline::Of { width, .. } = outline
        && !(0.0..=widest_outline(size)).contains(&width)
    {
        return Err(TextRefused::Outline);
    }

    Ok(())
}

/// Checks that `runs` hold at most [`MOST_RUN_BYTES`] of text together.
///
/// # Errors
///
/// [`TextRefused::Runs`] when they hold more.
pub fn check_runs(runs: &[Run]) -> Result<(), TextRefused> {
    let bytes: u64 = runs.iter().map(|run| run.text.len() as u64).sum();
    if bytes > MOST_RUN_BYTES {
        return Err(TextRefused::Runs { bytes });
    }

    Ok(())
}

/// Checks that `wrap` carries a finite, positive width when wrapping is enabled.
///
/// # Errors
///
/// [`TextRefused::Wrap`] when the wrap width is non-finite or non-positive.
pub fn check_wrap(wrap: Wrap) -> Result<(), TextRefused> {
    if let Some(width) = wrap.width() {
        let wraps = width.is_finite() && width > 0.0;
        if !wraps {
            return Err(TextRefused::Wrap);
        }
    }

    Ok(())
}
