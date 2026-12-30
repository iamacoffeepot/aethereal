//! `#[answer(A, B, …)]`: one method that handles the answers of each kind listed, generic over the kind (ADR-0059).

use proc_macro2::{Group, TokenStream, TokenTree};
use quote::{ToTokens, format_ident};
use syn::{FnArg, GenericParam, Ident, ImplItemFn, Type, parse_quote};

/// A method generic over the kind of answer it handles, read from its signature.
pub struct Each {
    method: ImplItemFn,
    /// Its one type parameter, which stands for the kind.
    answer: Ident,
}

impl Each {
    /// The method `method`, refusing one that is not generic over one type and nothing else.
    pub fn read(method: ImplItemFn) -> syn::Result<Self> {
        let mut parameters = method.sig.generics.params.iter();
        let (Some(GenericParam::Type(answer)), None) = (parameters.next(), parameters.next()) else {
            let message = "an `#[answer(…)]` that lists kinds is generic over the one it is handed, and over nothing \
                           else: `fn name<A: Kind>(&mut self, (answered, context): (Answered<A>, C), …)`";
            return Err(syn::Error::new_spanned(&method.sig.ident, message));
        };
        let answer = answer.ident.clone();

        Ok(Self { method, answer })
    }

    /// The handler of the answers of `kind`: a method that hands what it is handed to the generic one.
    pub fn of(&self, kind: &Type) -> ImplItemFn {
        let mut method = self.method.clone();
        let name = &self.method.sig.ident;
        method.sig.generics = syn::Generics::default();
        let mut passed: Vec<Ident> = Vec::new();
        let names = [format_ident!("handed"), format_ident!("turn")];
        for (input, name) in method.sig.inputs.iter_mut().skip(1).zip(names) {
            if let FnArg::Typed(input) = input {
                let ty = standing_for(input.ty.to_token_stream(), &self.answer, kind);
                *input.pat = parse_quote!(#name);
                *input.ty = parse_quote!(#ty);
                passed.push(name);
            }
        }
        method.block = parse_quote!({ Self::#name(self, #(#passed),*) });

        method
    }

    /// The method as written, which each kind's handler calls. Its signature is its handlers', so whether it reads
    /// `self` or can fail is not its own to choose.
    pub fn into_method(self) -> ImplItemFn {
        let mut method = self.method;
        method.attrs.push(parse_quote!(#[allow(clippy::unnecessary_wraps, clippy::unused_self)]));

        method
    }
}

/// `written`, the tokens of a type, with `kind` wherever it names the type parameter `parameter`. A segment of a longer
/// path, after its `::`, names something else and is left.
fn standing_for(written: TokenStream, parameter: &Ident, kind: &Type) -> TokenStream {
    let mut is_in_path = false;
    let mut out = TokenStream::new();
    for token in written {
        let is_colon = matches!(&token, TokenTree::Punct(punct) if punct.as_char() == ':');
        match token {
            TokenTree::Ident(ident) if ident == *parameter && !is_in_path => kind.to_tokens(&mut out),
            TokenTree::Group(group) => {
                let mut inner = Group::new(group.delimiter(), standing_for(group.stream(), parameter, kind));
                inner.set_span(group.span());
                inner.to_tokens(&mut out);
            }
            other => other.to_tokens(&mut out),
        }
        is_in_path = is_colon;
    }

    out
}
