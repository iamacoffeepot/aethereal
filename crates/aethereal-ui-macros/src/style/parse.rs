//! `style!`'s input read from tokens: each style its attributes, its visibility, its name, the style it starts from
//! after a `:`, and its properties in braces, `name: value`, separated by commas. A style that takes parameters lists
//! them after its name, `btn(p: &Palette)`, and a style that starts from one that takes them calls it, `: btn(p)`.

use super::{Base, Definition, Property};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::{Pair, Punctuated};
use syn::{Attribute, Expr, FnArg, PatType, Path, Stmt, Token, braced, parenthesized, token};

/// Every style of a `style!`.
pub fn definitions(input: ParseStream<'_>) -> syn::Result<Vec<Definition>> {
    let mut definitions = Vec::new();
    while !input.is_empty() {
        definitions.push(input.parse()?);
    }

    Ok(definitions)
}

impl Parse for Definition {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let attributes = input.call(Attribute::parse_outer)?;
        let visibility = input.parse()?;
        let name = input.parse()?;
        let parameters = if input.peek(token::Paren) {
            parameters(input)?
        } else {
            Punctuated::new()
        };
        let based = input.peek(Token![:]);
        let base = if based {
            input.parse::<Token![:]>()?;
            let path = input.call(Path::parse_mod_style)?;
            let arguments = if input.peek(token::Paren) {
                arguments(input)?
            } else {
                Punctuated::new()
            };
            Base::Style(path, arguments)
        } else {
            Base::Default
        };
        let content;
        braced!(content in input);
        let mut lets = Vec::new();
        while content.peek(Token![let]) {
            let statement: Stmt = content.parse()?;
            match statement {
                Stmt::Local(local) => lets.push(local),
                other => return Err(syn::Error::new_spanned(other, "expected a `let` binding")),
            }
        }
        let properties = Punctuated::<Property, Token![,]>::parse_terminated(&content)?;

        Ok(Self { attributes, visibility, name, parameters, base, lets, properties: properties.into_iter().collect() })
    }
}

/// A style's parameters in parentheses, each a typed pattern: a style is a free function, never a method.
fn parameters(input: ParseStream<'_>) -> syn::Result<Punctuated<PatType, Token![,]>> {
    let content;
    parenthesized!(content in input);

    Punctuated::<FnArg, Token![,]>::parse_terminated(&content)?
        .into_pairs()
        .map(|pair| {
            let (parameter, comma) = pair.into_tuple();
            match parameter {
                FnArg::Typed(typed) => Ok(Pair::new(typed, comma)),
                FnArg::Receiver(receiver) => {
                    let message = "a style is a free function and takes no `self`: name what it reads, `p: &Palette`";
                    Err(syn::Error::new_spanned(receiver, message))
                }
            }
        })
        .collect()
}

/// The arguments in parentheses a style calls the one it starts from with.
fn arguments(input: ParseStream<'_>) -> syn::Result<Punctuated<Expr, Token![,]>> {
    let content;
    parenthesized!(content in input);

    Punctuated::parse_terminated(&content)
}

impl Parse for Property {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let name = input.parse()?;
        input.parse::<Token![:]>()?;

        Ok(Self { name, value: input.parse()? })
    }
}
