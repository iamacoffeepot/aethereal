//! `widget!`'s input read from tokens: `struct Name { param: Type [= default], … }`, then `raises name [(Type)], …;`
//! when it raises any, then the root of its markup.

use super::{Composite, Param, ParamKind, RaisedDecl};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Attribute, FieldsUnnamed, Ident, Token, braced, parenthesized, token};

impl Parse for Composite {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let attrs = input.call(Attribute::parse_outer)?;
        let vis = input.parse()?;
        input.parse::<Token![struct]>()?;
        let name: Ident = input.parse()?;
        let generics = input.parse()?;
        let params = if input.peek(token::Brace) {
            let content;
            braced!(content in input);
            let fields = Punctuated::<Param, Token![,]>::parse_terminated(&content)?;
            ParamKind::Named(fields.into_iter().collect())
        } else if input.peek(token::Paren) {
            let unnamed: FieldsUnnamed = input.parse()?;
            input.parse::<Token![;]>()?;
            ParamKind::Unnamed(unnamed)
        } else {
            input.parse::<Token![;]>()?;
            ParamKind::Unit
        };
        let fork = input.fork();
        let raising = fork.parse::<Ident>().is_ok_and(|word| word == "raises") && fork.peek(Ident);
        let raises = if raising {
            input.parse::<Ident>()?;
            let decls = Punctuated::<RaisedDecl, Token![,]>::parse_separated_nonempty(input)?;
            input.parse::<Token![;]>()?;
            decls.into_iter().collect()
        } else {
            Vec::new()
        };
        let root = input.parse()?;
        let more = !input.is_empty();
        if more {
            return Err(input.error("a composite has one root: its markup's other elements stand within it"));
        }

        Ok(Self { attrs, vis, name, generics, params, raises, root })
    }
}

impl Parse for Param {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let attrs = input.call(Attribute::parse_outer)?;
        let vis = input.parse()?;
        let ident = input.parse()?;
        input.parse::<Token![:]>()?;
        let ty = input.parse()?;
        let default = if input.peek(Token![=]) {
            input.parse::<Token![=]>()?;
            Some(input.parse()?)
        } else {
            None
        };

        Ok(Self { attrs, vis, ident, ty, default })
    }
}

impl Parse for RaisedDecl {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let name = input.parse()?;
        let payload = if input.peek(token::Paren) {
            let content;
            parenthesized!(content in input);
            let ty = content.parse()?;
            if !content.is_empty() {
                return Err(content.error("a typed raise declares one payload type: `raises choose(u32);`"));
            }
            Some(ty)
        } else {
            None
        };

        Ok(Self { name, payload })
    }
}
