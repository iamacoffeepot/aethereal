//! `part!`'s input read from tokens: `Name`, then, each after a comma, its props, `(name: Type, …)`, if any, and the
//! root of its markup; what it hands up, `-> Type`, if anything, follows its props or, with none, its name:
//! `Paint, (palette: Palette) -> Out, Row { … }`, `Confirm -> bool, Row { … }`. A visibility before the name is given to what it declares.

use super::{Declared, Prop};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Token, Type, parenthesized, token};

impl Parse for Declared {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let visibility = input.parse()?;
        let part = input.parse()?;
        let mut output = handed(input)?;
        separated(input)?;
        let props = if input.peek(token::Paren) {
            let content;
            parenthesized!(content in input);
            let props = Punctuated::<Prop, Token![,]>::parse_terminated(&content)?.into_iter().collect();
            if output.is_none() {
                output = handed(input)?;
            }
            separated(input)?;
            props
        } else {
            Vec::new()
        };
        let root = input.parse()?;
        input.parse::<Option<Token![,]>>()?;
        let more = !input.is_empty();
        if more {
            return Err(input.error("a part has one root: its markup's other elements stand within it"));
        }

        Ok(Self { visibility, part, props, output, root })
    }
}

/// What a part hands up, `-> Type`, if it is written here: none for `-> ()`, which hands up nothing.
fn handed(input: ParseStream<'_>) -> syn::Result<Option<Type>> {
    if !input.peek(Token![->]) {
        return Ok(None);
    }
    input.parse::<Token![->]>()?;
    let output: Type = input.parse()?;
    let unit = matches!(&output, Type::Tuple(tuple) if tuple.elems.is_empty());

    Ok((!unit).then_some(output))
}

/// The comma after a part's name, its props, or what it hands up.
fn separated(input: ParseStream<'_>) -> syn::Result<()> {
    const SHAPE: &str = "a part is `Name`, then its props, `(name: Type, …)`, and what it hands up, `-> Type`, if any, \
                         then the root of its markup, each after a comma: `part! { Paint, (palette: Palette) -> Out, \
                         Row { … } }`";
    input.parse::<Token![,]>().map(|_| ()).map_err(|error| syn::Error::new(error.span(), SHAPE))
}

impl Parse for Prop {
    /// `name: Type`.
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let name = input.parse()?;
        input.parse::<Token![:]>()?;

        Ok(Self { name, kind: input.parse()? })
    }
}
