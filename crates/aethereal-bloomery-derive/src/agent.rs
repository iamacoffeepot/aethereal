//! Implementation of the stacked `#[agent(...)]` attribute macro (Bloomery ADR-0005).

use proc_macro2::TokenStream;
use quote::{ToTokens, quote};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{
    Attribute, ImplItem, ImplItemFn, ItemImpl, LitBool, LitStr, Meta, Path, Token, Type, bracketed, parenthesized,
};

const VALID_AGENT_METHODS: &[&str] = &["on_mail", "on_turn_done", "on_timer", "on_control"];

pub struct AgentArgs {
    label: LitStr,
    prompt: Option<LitStr>,
    on: Vec<Type>,
    bundle: bool,
    helpers: Vec<Type>,
    crate_path: Path,
}

impl Parse for AgentArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut label: Option<LitStr> = None;
        let mut prompt: Option<LitStr> = None;
        let mut on: Vec<Type> = Vec::new();
        let mut seen_on = false;
        let mut bundle = true;
        let mut seen_bundle = false;
        let mut helpers: Vec<Type> = Vec::new();
        let mut crate_path: Option<Path> = None;

        while !input.is_empty() {
            if input.peek(Token![crate]) {
                let kw: Token![crate] = input.parse()?;
                let _eq: Token![=] = input.parse()?;
                if crate_path.is_some() {
                    return Err(syn::Error::new(kw.span(), "duplicate `crate` option in `#[agent]`"));
                }
                crate_path = Some(input.parse()?);
            } else {
                let ident: syn::Ident = input.parse()?;
                match ident.to_string().as_str() {
                    "label" => {
                        let _eq: Token![=] = input.parse()?;
                        if label.is_some() {
                            return Err(syn::Error::new(ident.span(), "duplicate `label` option in `#[agent]`"));
                        }
                        label = Some(input.parse()?);
                    }
                    "prompt" => {
                        let _eq: Token![=] = input.parse()?;
                        if prompt.is_some() {
                            return Err(syn::Error::new(ident.span(), "duplicate `prompt` option in `#[agent]`"));
                        }
                        prompt = Some(input.parse()?);
                    }
                    "on" => {
                        let _eq: Token![=] = input.parse()?;
                        if seen_on {
                            return Err(syn::Error::new(ident.span(), "duplicate `on` option in `#[agent]`"));
                        }
                        seen_on = true;
                        let content;
                        bracketed!(content in input);
                        let parsed = Punctuated::<Type, Token![,]>::parse_terminated(&content)?;
                        on.extend(parsed);
                    }
                    "bundle" => {
                        let _eq: Token![=] = input.parse()?;
                        if seen_bundle {
                            return Err(syn::Error::new(ident.span(), "duplicate `bundle` option in `#[agent]`"));
                        }
                        seen_bundle = true;
                        let val: LitBool = input.parse()?;
                        bundle = val.value;
                    }
                    "helpers" => {
                        if !helpers.is_empty() {
                            return Err(syn::Error::new(ident.span(), "duplicate `helpers` option in `#[agent]`"));
                        }
                        let content;
                        parenthesized!(content in input);
                        let parsed = Punctuated::<Type, Token![,]>::parse_terminated(&content)?;
                        if parsed.is_empty() {
                            return Err(syn::Error::new(
                                ident.span(),
                                "`helpers(...)` must list at least one helper actor type",
                            ));
                        }
                        helpers.extend(parsed);
                    }
                    other => {
                        return Err(syn::Error::new(
                            ident.span(),
                            format!(
                                "unknown `#[agent]` option `{other}`; expected `label = \"...\"`, `prompt = \"...\"`, \
                                 `on = [KindA, ...]`, `helpers(...)`, `bundle = true|false`, or `crate = path`"
                            ),
                        ));
                    }
                }
            }

            if !input.is_empty() {
                let _comma: Token![,] = input.parse()?;
            }
        }

        let Some(label) = label else {
            return Err(syn::Error::new(input.span(), "`#[agent(...)]` requires `label = \"...\"`"));
        };
        if !bundle && !helpers.is_empty() {
            return Err(syn::Error::new(
                label.span(),
                "`helpers(...)` cannot be combined with `bundle = false`; pass helpers to crate-root \
                 `agents!(...; helpers: ...)` instead",
            ));
        }

        let crate_path = crate_path.unwrap_or_else(|| syn::parse_quote!(::aethereal_bloomery_agent));
        Ok(Self { label, prompt, on, bundle, helpers, crate_path })
    }
}

pub fn expand(args: AgentArgs, mut item: ItemImpl) -> syn::Result<TokenStream> {
    if item.trait_.is_some() {
        return Err(syn::Error::new(
            item.impl_token.span(),
            "`#[agent(...)]` goes directly above `#[actor(...)]` on the inherent `impl MyAgent { ... }` block, \
             not on a trait impl",
        ));
    }

    let agent_crate = &args.crate_path;
    let agent_module_path: Path = syn::parse_quote!(#agent_crate::agent);

    let mut found_actor = false;
    for attr in &mut item.attrs {
        if attr.path().segments.last().is_some_and(|seg| seg.ident == "actor") {
            inject_with_agent(attr, &agent_module_path)?;
            found_actor = true;
        }
    }
    if !found_actor {
        return Err(syn::Error::new(
            item.impl_token.span(),
            "`#[agent(...)]` must be stacked above `#[actor(...)]` on the same inherent `impl` block",
        ));
    }

    let mut kept_items: Vec<ImplItem> = Vec::with_capacity(item.items.len());
    let mut agent_methods: Vec<ImplItemFn> = Vec::new();
    for impl_item in item.items {
        match impl_item {
            ImplItem::Fn(mut method) => {
                let mut is_agent_method = false;
                let mut remaining_attrs = Vec::with_capacity(method.attrs.len());
                for attr in method.attrs {
                    if attr.path().segments.last().is_some_and(|seg| seg.ident == "agent") {
                        if !matches!(attr.meta, Meta::Path(_)) {
                            return Err(syn::Error::new(attr.span(), "method-level `#[agent]` takes no arguments"));
                        }
                        if is_agent_method {
                            return Err(syn::Error::new(attr.span(), "duplicate `#[agent]` attribute on method"));
                        }
                        is_agent_method = true;
                    } else {
                        remaining_attrs.push(attr);
                    }
                }
                method.attrs = remaining_attrs;

                if is_agent_method {
                    let name = method.sig.ident.to_string();
                    if !VALID_AGENT_METHODS.contains(&name.as_str()) {
                        return Err(syn::Error::new(
                            method.sig.ident.span(),
                            format!(
                                "unknown `#[agent]` method `{name}`; valid `Agent` hooks are: {}",
                                VALID_AGENT_METHODS.join(", ")
                            ),
                        ));
                    }
                    agent_methods.push(method);
                } else {
                    kept_items.push(ImplItem::Fn(method));
                }
            }
            other => kept_items.push(other),
        }
    }
    item.items = kept_items;

    let self_ty = &item.self_ty;
    let (impl_generics, _, where_clause) = item.generics.split_for_impl();
    let label = &args.label;
    let prompt = args.prompt.unwrap_or_else(|| LitStr::new("", label.span()));
    let on_tys = &args.on;

    let bundle_tokens = if args.bundle {
        if args.helpers.is_empty() {
            quote! { #agent_crate::agents!(#self_ty); }
        } else {
            let helpers = &args.helpers;
            quote! { #agent_crate::agents!(#self_ty; helpers: #(#helpers),*); }
        }
    } else {
        quote! {}
    };

    Ok(quote! {
        #item

        impl #impl_generics #agent_crate::Agent for #self_ty #where_clause {
            const LABEL: &'static str = #label;
            const DEFAULT_PROMPT: &'static str = #prompt;
            const SUBSCRIPTIONS: &'static [#agent_crate::__private::KindKey] = &[
                #( <#on_tys as #agent_crate::__private::Kind>::KEY ),*
            ];

            #(#agent_methods)*
        }

        #bundle_tokens
    })
}

fn inject_with_agent(attr: &mut Attribute, agent_module_path: &Path) -> syn::Result<()> {
    let target_str = normalize_path(agent_module_path);
    let attr_path = attr.path().clone();

    match &attr.meta {
        Meta::Path(_) => {
            *attr = syn::parse_quote!(#[#attr_path(with(#agent_module_path))]);
            Ok(())
        }
        Meta::List(list) => {
            let mut entries = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?;
            let mut found_with = false;
            for entry in &mut entries {
                let Meta::List(with_list) = entry else {
                    continue;
                };
                if !with_list.path.is_ident("with") {
                    continue;
                }

                found_with = true;
                let mut paths = with_list.parse_args_with(Punctuated::<Path, Token![,]>::parse_terminated)?;
                let already_present = paths.iter().any(|existing| {
                    let norm = normalize_path(existing);
                    norm == target_str || existing.segments.last().is_some_and(|seg| seg.ident == "agent")
                });
                if !already_present {
                    paths.push(agent_module_path.clone());
                    with_list.tokens = quote!(#paths);
                }
                break;
            }
            if !found_with {
                entries.push(syn::parse_quote!(with(#agent_module_path)));
            }
            *attr = syn::parse_quote!(#[#attr_path(#entries)]);
            Ok(())
        }
        Meta::NameValue(_) => Err(syn::Error::new(attr.span(), "unexpected `#[actor = ...]` attribute syntax")),
    }
}

fn normalize_path(path: &Path) -> String {
    path.to_token_stream().to_string().replace(' ', "")
}
