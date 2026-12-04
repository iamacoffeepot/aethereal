//! A mark's paint (ADR-0061): whether an SVG's `fill` fills. A mark is a silhouette drawn in the colour it is tinted at
//! draw time, so a solid colour of any kind fills and which colour it is matters not; what cannot be a silhouette, a
//! gradient or a pattern by `url(…)`, is refused, and what is not a colour at all is refused as invalid.

use super::path::Scanner;
use crate::mark::MarkRefused;
use aethereal_data::text;

/// What an element's `fill` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    /// Its parent's fill, as when it has none.
    Inherit,
    /// It fills, in a solid colour.
    Filled,
    /// It fills nothing: `none`, or `transparent`.
    Unfilled,
}

/// What the `fill` `value` says.
///
/// # Errors
///
/// [`MarkRefused::UnsupportedAttribute`] for a paint server, `url(…)`, and [`MarkRefused::InvalidAttribute`] for a value
/// that is no colour.
pub fn paint(value: &str) -> Result<Paint, MarkRefused> {
    let trimmed = value.trim();
    let named = |name: &str| trimmed.eq_ignore_ascii_case(name);
    if named("none") || named("transparent") {
        return Ok(Paint::Unfilled);
    }
    if named("inherit") {
        return Ok(Paint::Inherit);
    }
    let server = trimmed.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("url("));
    if server {
        return Err(MarkRefused::UnsupportedAttribute(text!("fill={value}")));
    }
    let lower = trimmed.to_ascii_lowercase();
    let colour = lower == "currentcolor" || is_hex(&lower) || is_functional(&lower) || is_named(&lower);
    if !colour {
        return Err(MarkRefused::InvalidAttribute(text!("fill={value}")));
    }

    Ok(Paint::Filled)
}

/// Whether `value` is a hex colour: `#` and three, four, six, or eight hex digits.
fn is_hex(value: &str) -> bool {
    let Some(digits) = value.strip_prefix('#') else {
        return false;
    };

    matches!(digits.len(), 3 | 4 | 6 | 8) && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Whether `value`, lower case, is a colour function, `rgb`, `rgba`, `hsl`, or `hsla`, of three or four numbers, each
/// a percentage or an angle in degrees as its place allows, split by commas, spaces, or the slash before an alpha.
fn is_functional(value: &str) -> bool {
    let Some((name, rest)) = value.split_once('(') else {
        return false;
    };
    let known = matches!(name.trim_end(), "rgb" | "rgba" | "hsl" | "hsla");
    let Some(inside) = rest.strip_suffix(')') else {
        return false;
    };
    if !known {
        return false;
    }
    let mut scanner = Scanner::new(inside);
    let mut count = 0;
    loop {
        scanner.skip_whitespace();
        let slash = scanner.eat(b'/');
        if !slash {
            scanner.skip_comma_whitespace();
        }
        scanner.skip_whitespace();
        if scanner.at_end() {
            break;
        }
        if scanner.number().is_none() {
            return false;
        }
        let unit = scanner.word();
        let percent = scanner.eat(b'%');
        let plain = unit.is_empty() || unit == "deg";
        if !plain || (percent && !unit.is_empty()) {
            return false;
        }
        count += 1;
    }

    matches!(count, 3 | 4)
}

/// Whether `value`, lower case, is one of CSS's named colours.
fn is_named(value: &str) -> bool {
    NAMED.binary_search(&value).is_ok()
}

/// CSS's named colours, lower case and in order, as a search through them needs.
pub const NAMED: &[&str] = &[
    "aliceblue",
    "antiquewhite",
    "aqua",
    "aquamarine",
    "azure",
    "beige",
    "bisque",
    "black",
    "blanchedalmond",
    "blue",
    "blueviolet",
    "brown",
    "burlywood",
    "cadetblue",
    "chartreuse",
    "chocolate",
    "coral",
    "cornflowerblue",
    "cornsilk",
    "crimson",
    "cyan",
    "darkblue",
    "darkcyan",
    "darkgoldenrod",
    "darkgray",
    "darkgreen",
    "darkgrey",
    "darkkhaki",
    "darkmagenta",
    "darkolivegreen",
    "darkorange",
    "darkorchid",
    "darkred",
    "darksalmon",
    "darkseagreen",
    "darkslateblue",
    "darkslategray",
    "darkslategrey",
    "darkturquoise",
    "darkviolet",
    "deeppink",
    "deepskyblue",
    "dimgray",
    "dimgrey",
    "dodgerblue",
    "firebrick",
    "floralwhite",
    "forestgreen",
    "fuchsia",
    "gainsboro",
    "ghostwhite",
    "gold",
    "goldenrod",
    "gray",
    "green",
    "greenyellow",
    "grey",
    "honeydew",
    "hotpink",
    "indianred",
    "indigo",
    "ivory",
    "khaki",
    "lavender",
    "lavenderblush",
    "lawngreen",
    "lemonchiffon",
    "lightblue",
    "lightcoral",
    "lightcyan",
    "lightgoldenrodyellow",
    "lightgray",
    "lightgreen",
    "lightgrey",
    "lightpink",
    "lightsalmon",
    "lightseagreen",
    "lightskyblue",
    "lightslategray",
    "lightslategrey",
    "lightsteelblue",
    "lightyellow",
    "lime",
    "limegreen",
    "linen",
    "magenta",
    "maroon",
    "mediumaquamarine",
    "mediumblue",
    "mediumorchid",
    "mediumpurple",
    "mediumseagreen",
    "mediumslateblue",
    "mediumspringgreen",
    "mediumturquoise",
    "mediumvioletred",
    "midnightblue",
    "mintcream",
    "mistyrose",
    "moccasin",
    "navajowhite",
    "navy",
    "oldlace",
    "olive",
    "olivedrab",
    "orange",
    "orangered",
    "orchid",
    "palegoldenrod",
    "palegreen",
    "paleturquoise",
    "palevioletred",
    "papayawhip",
    "peachpuff",
    "peru",
    "pink",
    "plum",
    "powderblue",
    "purple",
    "rebeccapurple",
    "red",
    "rosybrown",
    "royalblue",
    "saddlebrown",
    "salmon",
    "sandybrown",
    "seagreen",
    "seashell",
    "sienna",
    "silver",
    "skyblue",
    "slateblue",
    "slategray",
    "slategrey",
    "snow",
    "springgreen",
    "steelblue",
    "tan",
    "teal",
    "thistle",
    "tomato",
    "turquoise",
    "violet",
    "wheat",
    "white",
    "whitesmoke",
    "yellow",
    "yellowgreen",
];
