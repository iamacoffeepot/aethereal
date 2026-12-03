//! A mark's SVG, read strictly (ADR-0061): a pull reader's events walked with a stack of what each open element
//! passes to its children, the transform composed down and the fill inherited, each shape that fills drawn into one
//! outline. Every element and attribute is checked as it comes: what a silhouette draws is drawn, what changes nothing
//! a silhouette shows is passed over, and anything else is refused, named.
//!
//! What a silhouette draws: `svg` (the root alone, with its `viewBox`), `g`, `path`, `rect`, `circle`, `ellipse`, and
//! `polygon`; `transform` on all but the root; and a `fill` of any solid colour, `currentColor`, or `none`. What is
//! passed over, as no renderer draws it: `title`, `desc`, and `metadata` with all they hold, an element of another
//! namespace's prefix, an element shown with `display="none"` with all it holds, comments, and attributes of no effect
//! on a fill (an id, a namespace, ARIA's, `data-`, and a stroke's width, caps, and joins, as no stroke is drawn).

use super::Document;
use super::colour::{self, Paint};
use super::path::{self, Builder, Scanner};
use super::transform;
use crate::mark::MarkRefused;
use aethereal_math::Affine2;
use aethereal_math::Vec2;
use core::fmt::Display;
use core::str;
use quick_xml::events::{BytesStart, BytesText, Event};
use quick_xml::{Reader, XmlVersion};

/// The deepest elements may nest in a mark, the root counted: far past any icon's groups, and bounding the reader's
/// stack.
pub const MOST_DEPTH: u32 = 64;

/// How far a curve made of quadratic ones may stray from the curve it follows, in texels of the field.
const TOLERANCE_TEXELS: f64 = 0.05;

/// What an element is to the reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Element {
    /// The root, whose `viewBox` the mark is.
    Svg,
    /// A group, passing its transform and fill to what it holds.
    Group,
    /// A shape, drawn as its fill says.
    Shape(Shape),
    /// Never drawn, nor anything it holds: a title, a description, metadata, or another namespace's element.
    Passed,
}

/// The shapes a mark draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Path,
    Rect,
    Circle,
    Ellipse,
    Polygon,
}

/// What an open element passes to what it holds: the map from its children's units to the root's, whether they fill
/// unless they say otherwise, and whether it is a shape, which holds nothing drawn.
#[derive(Debug, Clone, Copy)]
struct Frame {
    map: Affine2,
    filled: bool,
    shape: bool,
}

/// An element's attributes, read: its transform, what its `fill` says, whether it is hidden, and the values of the
/// attributes its kind of element reads itself, a shape's geometry or the root's `viewBox` and size.
#[derive(Debug, Clone)]
struct Read {
    transform: Affine2,
    paint: Paint,
    hidden: bool,
    values: Vec<(String, String)>,
}

/// What the walk does with an element it met.
#[derive(Debug, Clone, Copy)]
enum Visit {
    /// Opens it, passing what this frame says to what it holds.
    Enter(Frame),
    /// Passes over it and all it holds.
    Pass,
}

/// The `viewBox`: its top left and its size, in the document's units.
#[derive(Debug, Clone, Copy)]
struct ViewBox {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// Reads the mark `svg`, its curves made quadratic within a tolerance of a field `field_size` texels across its
/// `viewBox`'s longer side: its outline, from the `viewBox`'s top left with `y` up, its `viewBox`'s size, and the size
/// it asks to be drawn at.
///
/// # Errors
///
/// Why it was refused, naming what it asked for that a mark does not draw, or where it does not read.
pub fn read(svg: &str, field_size: u32) -> Result<Document, MarkRefused> {
    let mut reader = Reader::from_str(svg);
    let (root, open) = root(&mut reader)?;
    let name = name(&root)?;
    if name != "svg" {
        return Err(MarkRefused::UnsupportedElement(String::from(name)));
    }
    let read = attributes(&root, Element::Svg)?;
    let view_box = view_box(&read.values)?;
    let size = size(&read.values, view_box)?;
    let aspect = lookup(&read.values, "preserveAspectRatio").map(|value| value.split_whitespace().collect::<Vec<_>>());
    let centred = matches!(aspect.as_deref(), None | Some(["xMidYMid"] | ["xMidYMid", "meet"]));
    if !centred {
        let value = lookup(&read.values, "preserveAspectRatio").unwrap_or_default();
        return Err(MarkRefused::UnsupportedAttribute(format!("preserveAspectRatio={value}")));
    }
    for name in ["x", "y"] {
        length(&read.values, name, 0.0)?;
    }

    let flip = Affine2 { a: 1.0, b: 0.0, c: 0.0, d: -1.0, e: -view_box.x, f: view_box.y };
    let pixels_per_unit = f64::from(field_size) / view_box.width.max(view_box.height);
    let mut builder = Builder::new(TOLERANCE_TEXELS / pixels_per_unit);
    let filled = resolve(true, read.paint);
    match (open, read.hidden) {
        (true, false) => walk(&mut reader, &mut builder, flip, Frame { map: Affine2::IDENTITY, filled, shape: false })?,
        (true, true) => {
            reader.read_to_end(root.name()).map_err(|why| malformed(&reader, why))?;
        }
        (false, _) => {}
    }
    after(&mut reader)?;
    let outline = builder.finish()?;
    if outline.contours.is_empty() {
        return Err(MarkRefused::EmptyMark);
    }

    Ok(Document { outline, view_box: vector(view_box.width, view_box.height), size })
}

/// The root element, and whether it is opened rather than empty, after what may come before it: a declaration, a
/// document type, comments, and whitespace.
fn root<'a>(reader: &mut Reader<&'a [u8]>) -> Result<(BytesStart<'a>, bool), MarkRefused> {
    loop {
        match reader.read_event().map_err(|why| malformed(reader, why))? {
            Event::Start(start) => return Ok((start, true)),
            Event::Empty(start) => return Ok((start, false)),
            Event::Decl(_) | Event::DocType(_) | Event::Comment(_) => {}
            Event::Text(text) => whitespace(&text)?,
            Event::Eof => return Err(MarkRefused::MalformedXml(String::from("there is no root element"))),
            Event::End(_) => return Err(MarkRefused::MalformedXml(String::from("an end tag before the root"))),
            Event::PI(_) => return Err(unsupported_element("processing instruction")),
            Event::CData(_) | Event::GeneralRef(_) => return Err(unsupported_element("text content")),
        }
    }
}

/// Walks what the root holds, until it closes, drawing each shape that fills into `builder`, its points mapped from
/// its units to the outline's by `flip` after its frame's map. The stack holds each open element's frame.
fn walk(reader: &mut Reader<&[u8]>, builder: &mut Builder, flip: Affine2, root: Frame) -> Result<(), MarkRefused> {
    let mut stack = vec![root];
    loop {
        match reader.read_event().map_err(|why| malformed(reader, why))? {
            Event::Start(start) => {
                let Some(&parent) = stack.last() else {
                    return Err(MarkRefused::MalformedXml(String::from("an element after the root closed")));
                };
                match visit(&start, parent, builder, flip)? {
                    Visit::Enter(frame) => {
                        if stack.len() >= MOST_DEPTH as usize {
                            return Err(MarkRefused::TooDeep { most: MOST_DEPTH });
                        }
                        stack.push(frame);
                    }
                    Visit::Pass => {
                        reader.read_to_end(start.name()).map_err(|why| malformed(reader, why))?;
                    }
                }
            }
            Event::Empty(start) => {
                let Some(&parent) = stack.last() else {
                    return Err(MarkRefused::MalformedXml(String::from("an element after the root closed")));
                };
                visit(&start, parent, builder, flip)?;
            }
            Event::End(_) => {
                stack.pop();
                if stack.is_empty() {
                    return Ok(());
                }
            }
            Event::Text(text) => whitespace(&text)?,
            Event::Comment(_) => {}
            Event::CData(_) | Event::GeneralRef(_) => return Err(unsupported_element("text content")),
            Event::PI(_) => return Err(unsupported_element("processing instruction")),
            Event::Decl(_) | Event::DocType(_) => {
                return Err(MarkRefused::MalformedXml(String::from("a declaration inside the root element")));
            }
            Event::Eof => return Err(MarkRefused::MalformedXml(String::from("the document ends inside an element"))),
        }
    }
}

/// What may follow the root: comments and whitespace.
fn after(reader: &mut Reader<&[u8]>) -> Result<(), MarkRefused> {
    loop {
        match reader.read_event().map_err(|why| malformed(reader, why))? {
            Event::Eof => return Ok(()),
            Event::Comment(_) => {}
            Event::Text(text) => whitespace(&text)?,
            Event::PI(_) => return Err(unsupported_element("processing instruction")),
            _ => return Err(MarkRefused::MalformedXml(String::from("content after the root element"))),
        }
    }
}

/// Checks the element `start`, held by an element whose frame is `parent`, and draws it into `builder` when it is a
/// shape that fills: what the walk does with it.
fn visit(start: &BytesStart<'_>, parent: Frame, builder: &mut Builder, flip: Affine2) -> Result<Visit, MarkRefused> {
    let name = name(start)?;
    let element = element(name)?;
    if element == Element::Passed {
        return Ok(Visit::Pass);
    }
    // A nested `svg` would open a viewport of its own, and a shape holds nothing that is drawn.
    let nested = element == Element::Svg;
    if nested || parent.shape {
        return Err(unsupported_element(name));
    }
    let read = attributes(start, element)?;
    if read.hidden {
        return Ok(Visit::Pass);
    }
    let map = parent.map.after(read.transform);
    let filled = resolve(parent.filled, read.paint);
    if let Element::Shape(shape) = element {
        // A shape that fills nothing is still read, so what it says wrong is refused as a filled one's would be.
        let mut unfilled = Builder::new(1.0);
        let target = if filled {
            builder
        } else {
            &mut unfilled
        };
        draw(shape, &read.values, target, flip.after(map))?;
    }

    Ok(Visit::Enter(Frame { map, filled, shape: matches!(element, Element::Shape(_)) }))
}

/// What the element named `name` is to the reader.
fn element(name: &str) -> Result<Element, MarkRefused> {
    let element = match name {
        "svg" => Element::Svg,
        "g" => Element::Group,
        "path" => Element::Shape(Shape::Path),
        "rect" => Element::Shape(Shape::Rect),
        "circle" => Element::Shape(Shape::Circle),
        "ellipse" => Element::Shape(Shape::Ellipse),
        "polygon" => Element::Shape(Shape::Polygon),
        "title" | "desc" | "metadata" => Element::Passed,
        // An element of another namespace, as an editor's, is never drawn; one of SVG's own under a prefix is not
        // read as SVG, and is refused.
        _ => match name.split_once(':') {
            Some((prefix, _)) if prefix != "svg" => Element::Passed,
            _ => return Err(unsupported_element(name)),
        },
    };

    Ok(element)
}

/// The attributes of `start`, an `element`, each checked.
fn attributes(start: &BytesStart<'_>, element: Element) -> Result<Read, MarkRefused> {
    let mut read = Read { transform: Affine2::IDENTITY, paint: Paint::Inherit, hidden: false, values: Vec::new() };
    for attribute in start.attributes() {
        let attribute = attribute.map_err(|why| MarkRefused::MalformedXml(why.to_string()))?;
        let key = str::from_utf8(attribute.key.as_ref())
            .map_err(|why| MarkRefused::MalformedXml(format!("an attribute's name is not UTF-8: {why}")))?;
        let value = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|why| MarkRefused::MalformedXml(format!("{key}: {why}")))?;
        attribute_of(key, &value, element, &mut read)?;
    }

    Ok(read)
}

/// The attributes an element of each kind reads itself.
const fn own(element: Element) -> &'static [&'static str] {
    match element {
        Element::Svg => &["viewBox", "width", "height", "x", "y", "version", "baseProfile", "preserveAspectRatio"],
        Element::Shape(Shape::Path) => &["d"],
        Element::Shape(Shape::Rect) => &["x", "y", "width", "height", "rx", "ry"],
        Element::Shape(Shape::Circle) => &["cx", "cy", "r"],
        Element::Shape(Shape::Ellipse) => &["cx", "cy", "rx", "ry"],
        Element::Shape(Shape::Polygon) => &["points"],
        Element::Group | Element::Passed => &[],
    }
}

/// Attributes that change nothing a silhouette shows: what names an element or describes it, and a stroke's look, as
/// no stroke is drawn.
const INERT: &[&str] = &[
    "id",
    "lang",
    "role",
    "focusable",
    "tabindex",
    "color",
    "shape-rendering",
    "vector-effect",
    "pathLength",
    "clip-rule",
    "stroke-width",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-opacity",
];

/// Reads the attribute `key` of `value` of an `element` into `read`, or refuses it.
fn attribute_of(key: &str, value: &str, element: Element, read: &mut Read) -> Result<(), MarkRefused> {
    let unsupported = || MarkRefused::UnsupportedAttribute(format!("{key}={value}"));
    if own(element).contains(&key) {
        read.values.push((String::from(key), String::from(value)));
        return Ok(());
    }
    let trimmed = value.trim();
    match key {
        "transform" if element != Element::Svg => read.transform = transform::parse(value)?,
        "fill" => read.paint = colour::paint(value)?,
        "fill-rule" | "stroke" | "visibility" => {
            let plain = match key {
                "fill-rule" => "nonzero",
                "stroke" => "none",
                _ => "visible",
            };
            if trimmed != plain && trimmed != "inherit" {
                return Err(unsupported());
            }
        }
        "opacity" | "fill-opacity" => {
            if !whole(key, value)? {
                return Err(unsupported());
            }
        }
        "display" => read.hidden = trimmed == "none",
        // A link draws what it names, which a mark does not follow.
        "href" | "xlink:href" => return Err(unsupported()),
        _ if is_inert(key) => {}
        _ => return Err(unsupported()),
    }

    Ok(())
}

/// Whether `key` names an attribute of no effect on a fill: one of [`INERT`], a namespace's declaration, an attribute
/// of another namespace, ARIA's, or `data-`.
fn is_inert(key: &str) -> bool {
    INERT.contains(&key)
        || key.starts_with("xmlns")
        || key.contains(':')
        || key.starts_with("aria-")
        || key.starts_with("data-")
}

/// Whether the opacity `value` of `key` is whole: 1, or 100%.
fn whole(key: &str, value: &str) -> Result<bool, MarkRefused> {
    let trimmed = value.trim();
    let (number, full) = trimmed.strip_suffix('%').map_or((trimmed, 1.0), |number| (number, 100.0));
    let numbers = Scanner::new(number).numbers();
    let Some(&[number]) = numbers.as_deref() else {
        return Err(MarkRefused::InvalidAttribute(format!("{key}={value}")));
    };

    Ok(number == full)
}

/// Whether an element fills, its parent filling as `parent` says and its own `fill` saying `paint`.
const fn resolve(parent: bool, paint: Paint) -> bool {
    match paint {
        Paint::Inherit => parent,
        Paint::Filled => true,
        Paint::Unfilled => false,
    }
}

/// Draws `shape`, of the attributes `values`, with `builder`, its points mapped by `map`. A shape of no size draws
/// nothing, as SVG draws it.
fn draw(shape: Shape, values: &[(String, String)], builder: &mut Builder, map: Affine2) -> Result<(), MarkRefused> {
    match shape {
        Shape::Path => {
            let d = lookup(values, "d").map(str::trim).unwrap_or_default();
            if d.is_empty() || d == "none" {
                return Ok(());
            }
            builder.shape(map)?;
            path::parse(d, builder)
        }
        Shape::Rect => rect(values, builder, map),
        Shape::Circle => {
            let centre = [length(values, "cx", 0.0)?, length(values, "cy", 0.0)?];
            let radius = positive(values, "r")?.unwrap_or(0.0);
            ellipse(centre, [radius; 2], builder, map)
        }
        Shape::Ellipse => {
            let centre = [length(values, "cx", 0.0)?, length(values, "cy", 0.0)?];
            let (rx, ry) = (positive(values, "rx")?, positive(values, "ry")?);
            let radii = match (rx, ry) {
                (Some(rx), Some(ry)) => [rx, ry],
                (Some(radius), None) | (None, Some(radius)) => [radius; 2],
                (None, None) => [0.0; 2],
            };
            ellipse(centre, radii, builder, map)
        }
        Shape::Polygon => {
            let value = lookup(values, "points").unwrap_or_default();
            let numbers = Scanner::new(value).numbers();
            let Some(numbers) = numbers.filter(|numbers| numbers.len() % 2 == 0) else {
                return Err(MarkRefused::InvalidAttribute(format!("points={value}")));
            };
            let mut points = numbers.chunks_exact(2).map(|pair| [pair[0], pair[1]]);
            let Some(first) = points.next() else {
                return Ok(());
            };
            builder.shape(map)?;
            builder.move_to(first)?;
            for point in points {
                builder.line_to(point)?;
            }
            builder.close()
        }
    }
}

/// Draws a `rect` of the attributes `values`: square, or its corners rounded by `rx` and `ry`, one standing for both
/// when the other is not given, each at most half its side.
fn rect(values: &[(String, String)], builder: &mut Builder, map: Affine2) -> Result<(), MarkRefused> {
    let (x, y) = (length(values, "x", 0.0)?, length(values, "y", 0.0)?);
    let (width, height) = (positive(values, "width")?.unwrap_or(0.0), positive(values, "height")?.unwrap_or(0.0));
    let (rx, ry) = (positive(values, "rx")?, positive(values, "ry")?);
    if width == 0.0 || height == 0.0 {
        return Ok(());
    }
    let (rx, ry) = match (rx, ry) {
        (Some(rx), Some(ry)) => (rx, ry),
        (Some(radius), None) | (None, Some(radius)) => (radius, radius),
        (None, None) => (0.0, 0.0),
    };
    let (rx, ry) = (rx.min(width / 2.0), ry.min(height / 2.0));
    let (right, bottom) = (x + width, y + height);
    builder.shape(map)?;
    if rx == 0.0 || ry == 0.0 {
        builder.move_to([x, y])?;
        builder.line_to([right, y])?;
        builder.line_to([right, bottom])?;
        builder.line_to([x, bottom])?;
        return builder.close();
    }
    let corner = |builder: &mut Builder, to| builder.arc_to([rx, ry], 0.0, (false, true), to);
    builder.move_to([x + rx, y])?;
    builder.line_to([right - rx, y])?;
    corner(builder, [right, y + ry])?;
    builder.line_to([right, bottom - ry])?;
    corner(builder, [right - rx, bottom])?;
    builder.line_to([x + rx, bottom])?;
    corner(builder, [x, bottom - ry])?;
    builder.line_to([x, y + ry])?;
    corner(builder, [x + rx, y])?;
    builder.close()
}

/// Draws an ellipse about `centre` of `radii`, as four quarter arcs: nothing when either radius is zero.
fn ellipse(centre: [f64; 2], [rx, ry]: [f64; 2], builder: &mut Builder, map: Affine2) -> Result<(), MarkRefused> {
    if rx == 0.0 || ry == 0.0 {
        return Ok(());
    }
    let [x, y] = centre;
    builder.shape(map)?;
    builder.move_to([x + rx, y])?;
    for to in [[x, y + ry], [x - rx, y], [x, y - ry], [x + rx, y]] {
        builder.arc_to([rx, ry], 0.0, (false, true), to)?;
    }
    builder.close()
}

/// The value of the attribute `name` among `values`, if it was given.
fn lookup<'v>(values: &'v [(String, String)], name: &str) -> Option<&'v str> {
    values.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
}

/// The length the attribute `name` gives, in the document's units, or `default` when it is not given: a number, or a
/// number of `px`.
///
/// # Errors
///
/// [`MarkRefused::UnsupportedAttribute`] for a length in another unit or a percentage, which needs a viewport or a
/// font to resolve, and [`MarkRefused::InvalidAttribute`] for a value that is no length.
fn length(values: &[(String, String)], name: &str, default: f64) -> Result<f64, MarkRefused> {
    let Some(value) = lookup(values, name) else {
        return Ok(default);
    };
    let trimmed = value.trim();
    let mut scanner = Scanner::new(trimmed.strip_suffix("px").unwrap_or(trimmed));
    let Some(number) = scanner.number() else {
        return Err(MarkRefused::InvalidAttribute(format!("{name}={value}")));
    };
    scanner.skip_whitespace();
    if !scanner.at_end() {
        return Err(MarkRefused::UnsupportedAttribute(format!("{name}={value}")));
    }

    Ok(number)
}

/// The length the attribute `name` gives, if it is given and not `auto`: never below zero.
///
/// # Errors
///
/// As [`length`]'s, and [`MarkRefused::InvalidAttribute`] for a negative length.
fn positive(values: &[(String, String)], name: &str) -> Result<Option<f64>, MarkRefused> {
    let given = lookup(values, name).filter(|value| value.trim() != "auto");
    if given.is_none() {
        return Ok(None);
    }
    let length = length(values, name, 0.0)?;
    if length < 0.0 {
        return Err(MarkRefused::InvalidAttribute(format!("{name}={}", given.unwrap_or_default())));
    }

    Ok(Some(length))
}

/// The root's `viewBox`: four numbers, its width and height positive.
fn view_box(values: &[(String, String)]) -> Result<ViewBox, MarkRefused> {
    let value = lookup(values, "viewBox").ok_or(MarkRefused::MissingViewBox)?;
    let numbers = Scanner::new(value).numbers();
    let Some(&[x, y, width, height]) = numbers.as_deref() else {
        return Err(MarkRefused::InvalidViewBox(String::from(value)));
    };
    if width <= 0.0 || height <= 0.0 {
        return Err(MarkRefused::InvalidViewBox(String::from(value)));
    }

    Ok(ViewBox { x, y, width, height })
}

/// The size the root asks to be drawn at: its `width` and `height`, one alone standing for both in the `viewBox`'s
/// proportions, or the `viewBox`'s own.
fn size(values: &[(String, String)], view_box: ViewBox) -> Result<Vec2, MarkRefused> {
    let given = |name: &str| -> Result<Option<f64>, MarkRefused> {
        let Some(length) = positive(values, name)? else {
            return Ok(None);
        };
        if length == 0.0 {
            return Err(MarkRefused::InvalidAttribute(format!("{name}={length}")));
        }
        Ok(Some(length))
    };
    let (width, height) = match (given("width")?, given("height")?) {
        (Some(width), Some(height)) => (width, height),
        (Some(width), None) => (width, width * view_box.height / view_box.width),
        (None, Some(height)) => (height * view_box.width / view_box.height, height),
        (None, None) => (view_box.width, view_box.height),
    };

    Ok(vector(width, height))
}

/// `x` and `y` as a vector.
#[allow(clippy::cast_possible_truncation, reason = "a document's sizes are far inside an f32")]
fn vector(x: f64, y: f64) -> Vec2 {
    Vec2::new(x as f32, y as f32)
}

/// The name of `start`.
fn name<'s>(start: &'s BytesStart<'_>) -> Result<&'s str, MarkRefused> {
    str::from_utf8(start.name().into_inner())
        .map_err(|why| MarkRefused::MalformedXml(format!("an element's name is not UTF-8: {why}")))
}

/// Checks that `text` between elements is whitespace alone: text is not drawn by a mark.
fn whitespace(text: &BytesText<'_>) -> Result<(), MarkRefused> {
    let blank = text.iter().all(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r'));
    if !blank {
        return Err(unsupported_element("text content"));
    }

    Ok(())
}

/// The refusal of the element `name`.
fn unsupported_element(name: &str) -> MarkRefused {
    MarkRefused::UnsupportedElement(String::from(name))
}

/// The refusal of XML `reader` could not read, as it said why.
fn malformed(reader: &Reader<&[u8]>, why: impl Display) -> MarkRefused {
    MarkRefused::MalformedXml(format!("at byte {}: {why}", reader.error_position()))
}
