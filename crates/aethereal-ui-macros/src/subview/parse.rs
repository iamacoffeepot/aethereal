//! `subview!`'s input read from tokens: `[pub] Name for Screen, field, Root { … }`.

use super::Declared;
use syn::Token;
use syn::parse::{Parse, ParseStream};

impl Parse for Declared {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        const SHAPE: &str = "a subview is `[pub] Name for Screen, field, Root { … }`";
        let visibility = input.parse()?;
        let name = input.parse().map_err(|error| syn::Error::new(error.span(), SHAPE))?;
        input.parse::<Token![for]>().map_err(|error| syn::Error::new(error.span(), SHAPE))?;
        let screen = input.parse().map_err(|error| syn::Error::new(error.span(), SHAPE))?;
        input.parse::<Token![,]>().map_err(|error| syn::Error::new(error.span(), SHAPE))?;
        let field = input.parse().map_err(|error| syn::Error::new(error.span(), SHAPE))?;
        input.parse::<Token![,]>().map_err(|error| syn::Error::new(error.span(), SHAPE))?;
        let root = input.parse()?;
        input.parse::<Option<Token![,]>>()?;
        if !input.is_empty() {
            return Err(input.error("a subview has one root: its markup's other elements stand within it"));
        }

        Ok(Self { visibility, name, screen, field, root })
    }
}
