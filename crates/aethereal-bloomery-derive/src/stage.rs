//! Implementation of the stacked `#[stage(...)]` attribute macro (Bloomery ADR-0003).

use proc_macro2::TokenStream;
use quote::{ToTokens, quote};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Attribute, ImplItem, ImplItemFn, ItemImpl, LitBool, LitStr, Meta, Path, Token, Type, parenthesized};

const VALID_STAGE_METHODS: &[&str] = &[
    "title",
    "summary",
    "actions",
    "paused",
    "active",
    "tick",
    "is_blank",
    "stage_state",
    "on_active",
    "on_theme",
    "on_paused",
    "on_step",
    "on_action",
    "on_open",
    "on_viewer_active",
    "on_rect",
    "on_probe_pin",
    "on_unpin",
];

pub struct StageArgs {
    label: LitStr,
    input: Option<Type>,
    probe_pin: bool,
    bundle: bool,
    helpers: Vec<Type>,
    crate_path: Path,
}

impl Parse for StageArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut label: Option<LitStr> = None;
        let mut input_ty: Option<Type> = None;
        let mut probe_pin = false;
        let mut bundle = true;
        let mut helpers: Vec<Type> = Vec::new();
        let mut crate_path: Option<Path> = None;

        while !input.is_empty() {
            if input.peek(Token![crate]) {
                let kw: Token![crate] = input.parse()?;
                let _eq: Token![=] = input.parse()?;
                if crate_path.is_some() {
                    return Err(syn::Error::new(kw.span(), "duplicate `crate` option in `#[stage]`"));
                }
                crate_path = Some(input.parse()?);
            } else {
                let ident: syn::Ident = input.parse()?;
                match ident.to_string().as_str() {
                    "label" => {
                        let _eq: Token![=] = input.parse()?;
                        if label.is_some() {
                            return Err(syn::Error::new(ident.span(), "duplicate `label` option in `#[stage]`"));
                        }
                        label = Some(input.parse()?);
                    }
                    "input" => {
                        let _eq: Token![=] = input.parse()?;
                        if input_ty.is_some() {
                            return Err(syn::Error::new(ident.span(), "duplicate `input` option in `#[stage]`"));
                        }
                        input_ty = Some(input.parse()?);
                    }
                    "probe_pin" => {
                        if input.peek(Token![=]) {
                            let _eq: Token![=] = input.parse()?;
                            let val: LitBool = input.parse()?;
                            probe_pin = val.value;
                        } else {
                            probe_pin = true;
                        }
                    }
                    "bundle" => {
                        let _eq: Token![=] = input.parse()?;
                        let val: LitBool = input.parse()?;
                        bundle = val.value;
                    }
                    "helpers" => {
                        if !helpers.is_empty() {
                            return Err(syn::Error::new(ident.span(), "duplicate `helpers` option in `#[stage]`"));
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
                                "unknown `#[stage]` option `{other}`; expected `label = \"...\"`, `input = Type`, \
                                 `probe_pin`, `helpers(...)`, `bundle = false`, or `crate = path`"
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
            return Err(syn::Error::new(input.span(), "`#[stage(...)]` requires `label = \"...\"`"));
        };
        if !bundle && !helpers.is_empty() {
            return Err(syn::Error::new(
                label.span(),
                "`helpers(...)` cannot be combined with `bundle = false`; pass helpers to crate-root `stages!(...; helpers: ...)` instead",
            ));
        }

        let crate_path = crate_path.unwrap_or_else(|| syn::parse_quote!(::aethereal_bloomery_stage));
        Ok(Self { label, input: input_ty, probe_pin, bundle, helpers, crate_path })
    }
}

pub fn expand(args: StageArgs, mut item: ItemImpl) -> syn::Result<TokenStream> {
    if item.trait_.is_some() {
        return Err(syn::Error::new(
            item.impl_token.span(),
            "`#[stage(...)]` goes directly above `#[actor(...)]` on the inherent `impl MyStage { ... }` block, not on a trait impl",
        ));
    }

    let stage_crate = &args.crate_path;
    let stage_module_path: Path = syn::parse_quote!(#stage_crate::stage);

    // Inject `#stage_crate::stage` into `#[actor(..., with(...))]` when stacked above `#[actor]`.
    for attr in &mut item.attrs {
        if attr.path().segments.last().is_some_and(|seg| seg.ident == "actor") {
            inject_with_stage(attr, &stage_module_path)?;
        }
    }

    // Partition `#[stage]`-tagged methods out of the inherent impl into `impl Stage for Self`.
    let mut kept_items: Vec<ImplItem> = Vec::with_capacity(item.items.len());
    let mut stage_methods: Vec<ImplItemFn> = Vec::new();
    for impl_item in item.items {
        match impl_item {
            ImplItem::Fn(mut method) => {
                let mut is_stage_method = false;
                let mut remaining_attrs = Vec::with_capacity(method.attrs.len());
                for attr in method.attrs {
                    if attr.path().segments.last().is_some_and(|seg| seg.ident == "stage") {
                        if !matches!(attr.meta, Meta::Path(_)) {
                            return Err(syn::Error::new(attr.span(), "method-level `#[stage]` takes no arguments"));
                        }
                        if is_stage_method {
                            return Err(syn::Error::new(attr.span(), "duplicate `#[stage]` attribute on method"));
                        }
                        is_stage_method = true;
                    } else {
                        remaining_attrs.push(attr);
                    }
                }
                method.attrs = remaining_attrs;

                if is_stage_method {
                    let name = method.sig.ident.to_string();
                    if !VALID_STAGE_METHODS.contains(&name.as_str()) {
                        return Err(syn::Error::new(
                            method.sig.ident.span(),
                            format!(
                                "unknown `#[stage]` method `{name}`; valid `Stage` hooks are: {}",
                                VALID_STAGE_METHODS.join(", ")
                            ),
                        ));
                    }
                    stage_methods.push(method);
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
    let input_ty: Type = args.input.unwrap_or_else(|| syn::parse_quote!(()));
    let probe_pin = args.probe_pin;

    let bundle_tokens = if args.bundle {
        if args.helpers.is_empty() {
            quote! { #stage_crate::stages!(#self_ty); }
        } else {
            let helpers = &args.helpers;
            quote! { #stage_crate::stages!(#self_ty; helpers: #(#helpers),*); }
        }
    } else {
        quote! {}
    };

    Ok(quote! {
        #item

        impl #impl_generics #stage_crate::Stage for #self_ty #where_clause {
            type Input = #input_ty;
            const LABEL: &'static str = #label;
            const SUPPORTS_PROBE_PIN: bool = #probe_pin;

            #(#stage_methods)*
        }

        #bundle_tokens
    })
}

fn inject_with_stage(attr: &mut Attribute, stage_module_path: &Path) -> syn::Result<()> {
    let target_str = normalize_path(stage_module_path);
    let attr_path = attr.path().clone();

    match &attr.meta {
        Meta::Path(_) => {
            *attr = syn::parse_quote!(#[#attr_path(with(#stage_module_path))]);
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
                    norm == target_str || existing.segments.last().is_some_and(|seg| seg.ident == "stage")
                });
                if !already_present {
                    paths.push(stage_module_path.clone());
                    with_list.tokens = quote!(#paths);
                }
                break;
            }
            if !found_with {
                entries.push(syn::parse_quote!(with(#stage_module_path)));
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
