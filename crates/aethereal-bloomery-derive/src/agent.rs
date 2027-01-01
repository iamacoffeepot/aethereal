//! Implementation of the stacked `#[agent(...)]` attribute macro (Bloomery ADR-0005).

use proc_macro2::TokenStream;
use quote::{ToTokens, quote};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{
    Attribute, FnArg, ImplItem, ImplItemFn, ItemImpl, LitBool, LitStr, Meta, Path, Token, Type, bracketed,
    parenthesized,
};

const VALID_AGENT_METHODS: &[&str] = &[
    "on_mail",
    "on_event",
    "on_turn_done",
    "on_timer",
    "on_control",
    "on_identity",
    "on_patch_verified",
    "on_restore_state",
];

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
    let agent_actor_ty: Type = syn::parse_quote!(#agent_crate::AgentActor);

    let mut found_actor = false;
    for attr in &mut item.attrs {
        if attr.path().segments.last().is_some_and(|seg| seg.ident == "actor") {
            inject_actor_options(attr, &agent_module_path, &agent_actor_ty)?;
            found_actor = true;
        }
    }
    if !found_actor {
        return Err(syn::Error::new(
            item.impl_token.span(),
            "`#[agent(...)]` must be stacked above `#[actor(...)]` on the same inherent `impl` block",
        ));
    }

    let tools_prefix = extract_tools_prefix(&item.attrs)?;

    let mut kept_items: Vec<ImplItem> = Vec::with_capacity(item.items.len());
    let mut agent_methods: Vec<ImplItemFn> = Vec::new();
    let mut shared_tool_names: Vec<TokenStream> = Vec::new();
    for impl_item in item.items {
        match impl_item {
            ImplItem::Fn(mut method) => {
                let mut is_agent_method = false;
                let mut is_shared_tool = false;
                let mut shared_attr_span = None;
                let mut remaining_attrs = Vec::with_capacity(method.attrs.len());
                for attr in method.attrs {
                    if attr.path().segments.last().is_some_and(|seg| seg.ident == "agent") {
                        match &attr.meta {
                            Meta::Path(_) => {
                                if is_agent_method {
                                    return Err(syn::Error::new(
                                        attr.span(),
                                        "duplicate `#[agent]` attribute on method",
                                    ));
                                }
                                is_agent_method = true;
                            }
                            Meta::List(list) => {
                                let ident: syn::Ident = list.parse_args().map_err(|_| {
                                    syn::Error::new(
                                        attr.span(),
                                        "method-level `#[agent(...)]` only supports `#[agent(shared)]`",
                                    )
                                })?;
                                if ident != "shared" {
                                    return Err(syn::Error::new(
                                        ident.span(),
                                        format!("unknown `#[agent({ident})]` option; expected `#[agent(shared)]`"),
                                    ));
                                }
                                if is_shared_tool {
                                    return Err(syn::Error::new(
                                        attr.span(),
                                        "duplicate `#[agent(shared)]` attribute on method",
                                    ));
                                }
                                is_shared_tool = true;
                                shared_attr_span = Some(attr.span());
                            }
                            Meta::NameValue(_) => {
                                return Err(syn::Error::new(
                                    attr.span(),
                                    "method-level `#[agent]` does not accept `name = value` syntax",
                                ));
                            }
                        }
                    } else {
                        remaining_attrs.push(attr);
                    }
                }
                method.attrs = remaining_attrs;

                if is_agent_method && is_shared_tool {
                    return Err(syn::Error::new(
                        method.sig.ident.span(),
                        "cannot combine `#[agent]` lifecycle hook with `#[agent(shared)]` on the same method",
                    ));
                }

                if is_shared_tool {
                    let span = shared_attr_span.unwrap_or_else(|| method.sig.ident.span());
                    let tool_name_expr = resolve_shared_tool_name(&method, tools_prefix.as_deref(), span)?;
                    shared_tool_names.push(tool_name_expr);
                }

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
            const SHARED_TOOLS: &'static [&'static str] = &[
                #( #shared_tool_names ),*
            ];
            const CRATE_NAME: &'static str = ::core::env!("CARGO_PKG_NAME");
            const SOURCE_FILE: &'static str = ::core::file!();

            #(#agent_methods)*
        }

        #bundle_tokens
    })
}

fn inject_actor_options(attr: &mut Attribute, agent_module_path: &Path, agent_actor_ty: &Type) -> syn::Result<()> {
    let target_with = normalize_tokens(agent_module_path);
    let target_spawn = normalize_tokens(agent_actor_ty);
    let attr_path = attr.path().clone();

    match &attr.meta {
        Meta::Path(_) => {
            *attr = syn::parse_quote!(
                #[#attr_path(
                    parent = ::aethereal_actor::Anywhere,
                    replaceable,
                    spawns(#agent_actor_ty),
                    with(#agent_module_path)
                )]
            );
            Ok(())
        }
        Meta::List(list) => {
            let mut entries = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?;
            let mut found_with = false;
            let mut found_replaceable = false;
            let mut found_spawns = false;
            let mut found_parent = false;

            for entry in &mut entries {
                match entry {
                    Meta::Path(path) if path.is_ident("replaceable") => {
                        found_replaceable = true;
                    }
                    Meta::NameValue(nv) if nv.path.is_ident("parent") => {
                        found_parent = true;
                    }
                    Meta::List(with_list) if with_list.path.is_ident("with") => {
                        found_with = true;
                        let mut paths = with_list.parse_args_with(Punctuated::<Path, Token![,]>::parse_terminated)?;
                        let already_present = paths.iter().any(|existing| {
                            normalize_tokens(existing) == target_with
                                || existing.segments.last().is_some_and(|seg| seg.ident == "agent")
                        });
                        if !already_present {
                            paths.push(agent_module_path.clone());
                            with_list.tokens = quote!(#paths);
                        }
                    }
                    Meta::List(spawns_list) if spawns_list.path.is_ident("spawns") => {
                        found_spawns = true;
                        let mut tys = spawns_list.parse_args_with(Punctuated::<Type, Token![,]>::parse_terminated)?;
                        let already_present = tys.iter().any(|existing| {
                            normalize_tokens(existing) == target_spawn || type_last_ident_is(existing, "AgentActor")
                        });
                        if !already_present {
                            tys.push(agent_actor_ty.clone());
                            spawns_list.tokens = quote!(#tys);
                        }
                    }
                    _ => {}
                }
            }

            if !found_parent {
                entries.push(syn::parse_quote!(parent = ::aethereal_actor::Anywhere));
            }
            if !found_replaceable {
                entries.push(syn::parse_quote!(replaceable));
            }
            if !found_spawns {
                entries.push(syn::parse_quote!(spawns(#agent_actor_ty)));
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

fn normalize_tokens(tokens: &impl ToTokens) -> String {
    tokens.to_token_stream().to_string().replace(' ', "")
}

fn type_last_ident_is(ty: &Type, ident: &str) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };
    path.qself.is_none() && path.path.segments.last().is_some_and(|seg| seg.ident == ident)
}

fn extract_tools_prefix(attrs: &[Attribute]) -> syn::Result<Option<String>> {
    for attr in attrs {
        if !attr.path().segments.last().is_some_and(|seg| seg.ident == "tools") {
            continue;
        }
        let Meta::List(list) = &attr.meta else {
            continue;
        };
        let mut prefix = None;
        let _ = list.parse_args_with(|stream: ParseStream<'_>| {
            while !stream.is_empty() {
                if stream.peek(Token![async]) {
                    let _: Token![async] = stream.parse()?;
                } else {
                    let key: syn::Ident = stream.parse()?;
                    if key == "prefix" {
                        let _: Token![=] = stream.parse()?;
                        let lit: LitStr = stream.parse()?;
                        prefix = Some(lit.value());
                    } else if stream.peek(Token![=]) {
                        let _: Token![=] = stream.parse()?;
                        let _: syn::Expr = stream.parse()?;
                    }
                }
                if stream.peek(Token![,]) {
                    let _: Token![,] = stream.parse()?;
                }
            }
            Ok(())
        });
        if prefix.is_some() {
            return Ok(prefix);
        }
    }
    Ok(None)
}

fn resolve_shared_tool_name(
    method: &ImplItemFn,
    block_prefix: Option<&str>,
    shared_span: proc_macro2::Span,
) -> syn::Result<TokenStream> {
    let tool_attr = method
        .attrs
        .iter()
        .find(|attr| attr.path().segments.last().is_some_and(|seg| seg.ident == "tool"))
        .ok_or_else(|| syn::Error::new(shared_span, "`#[agent(shared)]` may only be placed on a `#[tool]` method"))?;

    let mut is_spec = false;
    let mut explicit_name: Option<LitStr> = None;
    if let Meta::List(list) = &tool_attr.meta {
        list.parse_args_with(|stream: ParseStream<'_>| {
            while !stream.is_empty() {
                let key: syn::Ident = stream.parse()?;
                match key.to_string().as_str() {
                    "spec" => is_spec = true,
                    "name" => {
                        let _: Token![=] = stream.parse()?;
                        explicit_name = Some(stream.parse()?);
                    }
                    "doc" | "input_bytes" => {
                        let _: Token![=] = stream.parse()?;
                        let _: syn::Expr = stream.parse()?;
                    }
                    _ => {}
                }
                if stream.peek(Token![,]) {
                    let _: Token![,] = stream.parse()?;
                }
            }
            Ok(())
        })?;
    }

    if is_spec {
        let mut spec_ty = None;
        for arg in &method.sig.inputs {
            let FnArg::Typed(pat_ty) = arg else {
                continue;
            };
            if is_turn_or_caller_ty(&pat_ty.ty) {
                continue;
            }
            spec_ty = Some((*pat_ty.ty).clone());
            break;
        }
        let spec_ty = spec_ty.ok_or_else(|| {
            syn::Error::new(
                method.sig.span(),
                "`#[agent(shared)]` on `#[tool(spec)]` requires a `ToolSpec` input parameter",
            )
        })?;
        return Ok(quote!(<#spec_ty as ::aethereal_tools::ToolSpec>::NAME));
    }

    if let Some(name) = explicit_name {
        return Ok(quote!(#name));
    }

    let full = format!("{}{}", block_prefix.unwrap_or(""), method.sig.ident);
    let lit = LitStr::new(&full, method.sig.ident.span());
    Ok(quote!(#lit))
}

fn is_turn_or_caller_ty(ty: &Type) -> bool {
    match ty {
        Type::Reference(reference) => {
            let Type::Path(path) = &*reference.elem else {
                return false;
            };
            path.path.segments.last().is_some_and(|seg| seg.ident == "Turn" || seg.ident == "Caller")
        }
        Type::Path(path) => path.path.segments.last().is_some_and(|seg| seg.ident == "Caller"),
        _ => false,
    }
}
