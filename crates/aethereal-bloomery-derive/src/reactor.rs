//! Typed handler attribute macro implementations for `#[view]` and `#[reactor]` (ADR-0065).

use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{Attribute, FnArg, GenericArgument, ImplItem, ImplItemFn, ItemImpl, LitStr, PathArguments, Token, Type};

pub(crate) struct ViewArgs {
    name: LitStr,
    doc: Option<LitStr>,
    query: Type,
    answer: Type,
}

impl Parse for ViewArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut name = None;
        let mut doc = None;
        let mut query = None;
        let mut answer = None;

        while !input.is_empty() {
            let key: syn::Ident = input.parse()?;
            let _eq: Token![=] = input.parse()?;
            match key.to_string().as_str() {
                "name" => {
                    if name.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `name` in `#[view(...)]`"));
                    }
                    name = Some(input.parse::<LitStr>()?);
                }
                "doc" => {
                    if doc.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `doc` in `#[view(...)]`"));
                    }
                    doc = Some(input.parse::<LitStr>()?);
                }
                "query" => {
                    if query.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `query` in `#[view(...)]`"));
                    }
                    query = Some(input.parse::<Type>()?);
                }
                "answer" => {
                    if answer.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `answer` in `#[view(...)]`"));
                    }
                    answer = Some(input.parse::<Type>()?);
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!(
                            "unknown argument `{other}` in `#[view(...)]`; expected `name`, `doc`, `query`, or `answer`"
                        ),
                    ));
                }
            }
            if input.peek(Token![,]) {
                let _comma: Token![,] = input.parse()?;
            }
        }

        let name = name.ok_or_else(|| syn::Error::new(input.span(), "`#[view(...)]` requires `name = \"...\"`"))?;
        let query = query.ok_or_else(|| syn::Error::new(input.span(), "`#[view(...)]` requires `query = Type`"))?;
        let answer = answer.ok_or_else(|| syn::Error::new(input.span(), "`#[view(...)]` requires `answer = Type`"))?;
        Ok(Self { name, doc, query, answer })
    }
}

pub(crate) struct ReactorArgs {
    name: LitStr,
    doc: Option<LitStr>,
    reads: Option<Type>,
    emits: Option<Type>,
    config: Option<Type>,
}

impl Parse for ReactorArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut name = None;
        let mut doc = None;
        let mut reads = None;
        let mut emits = None;
        let mut config = None;

        while !input.is_empty() {
            let key: syn::Ident = input.parse()?;
            let _eq: Token![=] = input.parse()?;
            match key.to_string().as_str() {
                "name" => {
                    if name.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `name` in `#[reactor(...)]`"));
                    }
                    name = Some(input.parse::<LitStr>()?);
                }
                "doc" => {
                    if doc.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `doc` in `#[reactor(...)]`"));
                    }
                    doc = Some(input.parse::<LitStr>()?);
                }
                "reads" => {
                    if reads.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `reads` in `#[reactor(...)]`"));
                    }
                    reads = Some(input.parse::<Type>()?);
                }
                "emits" => {
                    if emits.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `emits` in `#[reactor(...)]`"));
                    }
                    emits = Some(input.parse::<Type>()?);
                }
                "config" => {
                    if config.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `config` in `#[reactor(...)]`"));
                    }
                    config = Some(input.parse::<Type>()?);
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!(
                            "unknown argument `{other}` in `#[reactor(...)]`; expected `name`, `doc`, `reads`, `emits`, or `config`"
                        ),
                    ));
                }
            }
            if input.peek(Token![,]) {
                let _comma: Token![,] = input.parse()?;
            }
        }

        let name = name.ok_or_else(|| syn::Error::new(input.span(), "`#[reactor(...)]` requires `name = \"...\"`"))?;
        Ok(Self { name, doc, reads, emits, config })
    }
}

enum OnKind {
    Event,
    Artifact(Option<Box<Type>>),
}

fn take_on_attr(attrs: &mut Vec<Attribute>) -> syn::Result<Option<OnKind>> {
    let mut found = None;
    let mut kept = Vec::with_capacity(attrs.len());
    for attr in attrs.drain(..) {
        if !attr.path().is_ident("on") {
            kept.push(attr);
            continue;
        }
        if found.is_some() {
            return Err(syn::Error::new(attr.span(), "duplicate `#[on]` attribute on method"));
        }
        let kind = match &attr.meta {
            syn::Meta::Path(_) => OnKind::Event,
            syn::Meta::List(_) => {
                let mut parsed = None;
                attr.parse_nested_meta(|meta| {
                    if meta.path.is_ident("artifact") {
                        let explicit = if meta.input.peek(Token![=]) {
                            let value = meta.value()?;
                            Some(Box::new(value.parse::<Type>()?))
                        } else {
                            None
                        };
                        parsed = Some(OnKind::Artifact(explicit));
                        return Ok(());
                    }
                    Err(syn::Error::new(meta.path.span(), "expected `artifact` or `artifact = Type` in `#[on(...)]`"))
                })?;
                parsed.ok_or_else(|| {
                    syn::Error::new(attr.span(), "empty `#[on(...)]` list; use `#[on]` or `#[on(artifact)]`")
                })?
            }
            syn::Meta::NameValue(_) => {
                return Err(syn::Error::new(attr.span(), "use `#[on]` or `#[on(artifact)]`"));
            }
        };
        found = Some(kind);
    }
    *attrs = kept;
    Ok(found)
}

fn take_flag_attr(attrs: &mut Vec<Attribute>, name: &str) -> syn::Result<bool> {
    let mut found = false;
    let mut kept = Vec::with_capacity(attrs.len());
    for attr in attrs.drain(..) {
        if !attr.path().is_ident(name) {
            kept.push(attr);
            continue;
        }
        if found {
            return Err(syn::Error::new(attr.span(), format!("duplicate `#[{name}]` attribute on method")));
        }
        if !matches!(attr.meta, syn::Meta::Path(_)) {
            return Err(syn::Error::new(attr.span(), format!("`#[{name}]` takes no arguments")));
        }
        found = true;
    }
    *attrs = kept;
    Ok(found)
}

fn unwrap_ref_type(ty: &Type) -> syn::Result<Type> {
    if let Type::Path(path) = ty {
        if let Some(last) = path.path.segments.last() {
            if let PathArguments::AngleBracketed(args) = &last.arguments {
                if args.args.len() == 1 {
                    if let GenericArgument::Type(inner) = &args.args[0] {
                        return Ok(inner.clone());
                    }
                }
            }
        }
    }
    Err(syn::Error::new(
        ty.span(),
        "`#[on(artifact)]` parameter must be `Ref<ArtifactType>`, or pass `#[on(artifact = ArtifactType)]`",
    ))
}

fn subscription_item_tokens(kind: OnKind, param_ty: &Type) -> syn::Result<TokenStream2> {
    match kind {
        OnKind::Event => Ok(quote!(::aethereal_bloomery_reactor::Event<#param_ty>)),
        OnKind::Artifact(Some(art_ty)) => Ok(quote!(::aethereal_bloomery_reactor::Artifact<#art_ty>)),
        OnKind::Artifact(None) => {
            let inner = unwrap_ref_type(param_ty)?;
            Ok(quote!(::aethereal_bloomery_reactor::Artifact<#inner>))
        }
    }
}

fn tuple_type(items: &[TokenStream2]) -> TokenStream2 {
    if items.is_empty() {
        quote!(())
    } else {
        quote!(( #( #items, )* ))
    }
}

pub(crate) fn expand_view(args: ViewArgs, mut impl_block: ItemImpl) -> syn::Result<TokenStream2> {
    if impl_block.trait_.is_some() {
        return Err(syn::Error::new(impl_block.span(), "`#[view]` belongs on an inherent `impl MyView { ... }` block"));
    }

    let self_ty = (*impl_block.self_ty).clone();
    let (impl_generics, _, where_clause) = impl_block.generics.split_for_impl();

    let mut subscriptions = Vec::new();
    let mut on_impls = Vec::new();
    let mut query_fn: Option<ImplItemFn> = None;
    let mut snapshot_fn: Option<ImplItemFn> = None;
    let mut restore_fn: Option<ImplItemFn> = None;
    let mut kept_items = Vec::with_capacity(impl_block.items.len());

    for item in impl_block.items.drain(..) {
        let ImplItem::Fn(mut method) = item else {
            kept_items.push(item);
            continue;
        };

        let is_query = take_flag_attr(&mut method.attrs, "query")?;
        let is_snapshot = take_flag_attr(&mut method.attrs, "snapshot")?;
        let is_restore = take_flag_attr(&mut method.attrs, "restore")?;
        let on_kind = take_on_attr(&mut method.attrs)?;

        if is_query {
            if query_fn.is_some() {
                return Err(syn::Error::new(method.sig.span(), "multiple `#[query]` methods in `#[view]`"));
            }
            query_fn = Some(method);
            continue;
        }
        if is_snapshot {
            if snapshot_fn.is_some() {
                return Err(syn::Error::new(method.sig.span(), "multiple `#[snapshot]` methods in `#[view]`"));
            }
            snapshot_fn = Some(method);
            continue;
        }
        if is_restore {
            if restore_fn.is_some() {
                return Err(syn::Error::new(method.sig.span(), "multiple `#[restore]` methods in `#[view]`"));
            }
            restore_fn = Some(method);
            continue;
        }

        if let Some(kind) = on_kind {
            let (sub_item, on_impl) = build_view_on_handler(&method, kind, &impl_block.generics, &self_ty)?;
            subscriptions.push(sub_item);
            on_impls.push(on_impl);
            continue;
        }

        kept_items.push(ImplItem::Fn(method));
    }

    let query_fn = query_fn.ok_or_else(|| {
        syn::Error::new(
            impl_block.span(),
            "`#[view]` requires one `#[query]` method returning `Result<Answer, FaultError>`",
        )
    })?;

    impl_block.items = kept_items;
    let inherent = if impl_block.items.is_empty() {
        quote!()
    } else {
        quote!(#impl_block)
    };

    let name_lit = args.name;
    let doc_const = args.doc.map(|doc| quote!(const DOC: &'static str = #doc;));
    let query_ty = args.query;
    let answer_ty = args.answer;
    let subs_ty = tuple_type(&subscriptions);

    let query_method = render_query(&query_fn)?;
    let snapshot_method = snapshot_fn.as_ref().map(render_snapshot);
    let restore_method = restore_fn.as_ref().map(render_restore).transpose()?;

    Ok(quote! {
        #inherent

        impl #impl_generics ::aethereal_bloomery_reactor::View for #self_ty #where_clause {
            const NAME: ::aethereal_bloomery_reactor::ViewName = ::aethereal_bloomery_reactor::ViewName::new(#name_lit);
            #doc_const
            type Subscribes = #subs_ty;
            type Query = #query_ty;
            type Answer = #answer_ty;

            async fn fold(
                &mut self,
                entry: &::aethereal_bloomery_journal::Entry,
                env: &mut ::aethereal_bloomery_reactor::ViewEnv,
            ) -> ::core::result::Result<(), ::aethereal_bloomery_program::FaultError> {
                ::aethereal_bloomery_reactor::dispatch_fold(self, entry, env).await
            }

            #query_method

            #snapshot_method
            #restore_method
        }

        #( #on_impls )*
    })
}

pub(crate) fn expand_reactor(args: ReactorArgs, mut impl_block: ItemImpl) -> syn::Result<TokenStream2> {
    if impl_block.trait_.is_some() {
        return Err(syn::Error::new(
            impl_block.span(),
            "`#[reactor]` belongs on an inherent `impl MyReactor { ... }` block",
        ));
    }

    let self_ty = (*impl_block.self_ty).clone();
    let (impl_generics, _, where_clause) = impl_block.generics.split_for_impl();

    let mut subscriptions = Vec::new();
    let mut on_impls = Vec::new();
    let mut kept_items = Vec::with_capacity(impl_block.items.len());

    for item in impl_block.items.drain(..) {
        let ImplItem::Fn(mut method) = item else {
            kept_items.push(item);
            continue;
        };

        if let Some(kind) = take_on_attr(&mut method.attrs)? {
            let (sub_item, on_impl) = build_reactor_on_handler(&method, kind, &impl_block.generics, &self_ty)?;
            subscriptions.push(sub_item);
            on_impls.push(on_impl);
            continue;
        }

        kept_items.push(ImplItem::Fn(method));
    }

    impl_block.items = kept_items;
    let inherent = if impl_block.items.is_empty() {
        quote!()
    } else {
        quote!(#impl_block)
    };

    let name_lit = args.name;
    let doc_const = args.doc.map(|doc| quote!(const DOC: &'static str = #doc;));
    let subs_ty = tuple_type(&subscriptions);
    let reads_ty = args.reads.map_or_else(|| quote!(()), |ty| quote!(#ty));
    let emits_ty = args.emits.map_or_else(|| quote!(()), |ty| quote!(#ty));
    let config_ty = args.config.map_or_else(|| quote!(()), |ty| quote!(#ty));

    Ok(quote! {
        #inherent

        impl #impl_generics ::aethereal_bloomery_reactor::Reactor for #self_ty #where_clause {
            const NAME: ::aethereal_bloomery_reactor::ReactorName = ::aethereal_bloomery_reactor::ReactorName::new(#name_lit);
            #doc_const
            type Subscribes = #subs_ty;
            type Reads = #reads_ty;
            type Emits = #emits_ty;
            type Config = #config_ty;

            async fn react(
                &self,
                entry: &::aethereal_bloomery_journal::Entry,
                env: &mut ::aethereal_bloomery_reactor::ReactorEnv<Self::Reads, Self::Emits, Self::Config>,
            ) -> ::core::result::Result<(), ::aethereal_bloomery_program::FaultError> {
                ::aethereal_bloomery_reactor::dispatch_reaction(self, entry, env).await
            }
        }

        #( #on_impls )*
    })
}

struct OnParams {
    value_pat: syn::Pat,
    value_ty: Type,
    by_ref: bool,
    second_pat: Option<syn::Pat>,
    third_pat: Option<syn::Pat>,
}

fn extract_on_params(method: &ImplItemFn) -> syn::Result<OnParams> {
    let mut typed = method.sig.inputs.iter().filter_map(|arg| match arg {
        FnArg::Typed(pat_ty) => Some(pat_ty),
        FnArg::Receiver(_) => None,
    });
    let first = typed.next().ok_or_else(|| {
        syn::Error::new(method.sig.span(), "`#[on]` method must take a typed event or artifact parameter")
    })?;
    let (value_ty, by_ref) = match &*first.ty {
        Type::Reference(reference) => ((*reference.elem).clone(), true),
        other => (other.clone(), false),
    };
    let second_pat = typed.next().map(|arg| (*arg.pat).clone());
    let third_pat = typed.next().map(|arg| (*arg.pat).clone());
    if typed.next().is_some() {
        return Err(syn::Error::new(method.sig.span(), "`#[on]` handler accepts at most 3 parameters after `self`"));
    }
    Ok(OnParams { value_pat: (*first.pat).clone(), value_ty, by_ref, second_pat, third_pat })
}

fn build_view_on_handler(
    method: &ImplItemFn,
    kind: OnKind,
    generics: &syn::Generics,
    self_ty: &Type,
) -> syn::Result<(TokenStream2, TokenStream2)> {
    let params = extract_on_params(method)?;
    let sub_item = subscription_item_tokens(kind, &params.value_ty)?;
    let value_pat = &params.value_pat;
    let entry_pat = params.second_pat.as_ref().map_or_else(|| quote!(_), |pat| quote!(#pat));
    let env_pat = params.third_pat.as_ref().map_or_else(|| quote!(_), |pat| quote!(#pat));
    let block = &method.block;
    let attrs = &method.attrs;
    let bind_value = if params.by_ref {
        quote!(let #value_pat = &__aethereal_value;)
    } else {
        quote!(let #value_pat = __aethereal_value;)
    };
    let body = match &method.sig.output {
        syn::ReturnType::Default => quote!({ #bind_value #block; ::core::result::Result::Ok(()) }),
        syn::ReturnType::Type(_, _) => quote!({ #bind_value #block }),
    };
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let on_impl = quote! {
        impl #impl_generics ::aethereal_bloomery_reactor::OnFold<#sub_item> for #self_ty #where_clause {
            #( #attrs )*
            async fn on(
                &mut self,
                #entry_pat: &::aethereal_bloomery_journal::Entry,
                __aethereal_value: <#sub_item as ::aethereal_bloomery_reactor::Deliverable>::Delivered,
                #env_pat: &mut ::aethereal_bloomery_reactor::ViewEnv,
            ) -> ::core::result::Result<(), ::aethereal_bloomery_program::FaultError> #body
        }
    };
    Ok((sub_item, on_impl))
}

fn build_reactor_on_handler(
    method: &ImplItemFn,
    kind: OnKind,
    generics: &syn::Generics,
    self_ty: &Type,
) -> syn::Result<(TokenStream2, TokenStream2)> {
    let params = extract_on_params(method)?;
    let sub_item = subscription_item_tokens(kind, &params.value_ty)?;
    let value_pat = &params.value_pat;
    let (entry_pat, env_pat) = match (&params.second_pat, &params.third_pat) {
        (None, None) => (quote!(_), quote!(_)),
        (Some(env), None) => (quote!(_), quote!(#env)),
        (Some(entry), Some(env)) => (quote!(#entry), quote!(#env)),
        (None, Some(_)) => unreachable!(),
    };
    let block = &method.block;
    let attrs = &method.attrs;
    let bind_value = if params.by_ref {
        quote!(let #value_pat = &__aethereal_value;)
    } else {
        quote!(let #value_pat = __aethereal_value;)
    };
    let body = match &method.sig.output {
        syn::ReturnType::Default => quote!({ #bind_value #block; ::core::result::Result::Ok(()) }),
        syn::ReturnType::Type(_, _) => quote!({ #bind_value #block }),
    };
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let on_impl = quote! {
        impl #impl_generics ::aethereal_bloomery_reactor::OnReaction<#sub_item> for #self_ty #where_clause {
            #( #attrs )*
            async fn on(
                &self,
                #entry_pat: &::aethereal_bloomery_journal::Entry,
                __aethereal_value: <#sub_item as ::aethereal_bloomery_reactor::Deliverable>::Delivered,
                #env_pat: &mut ::aethereal_bloomery_reactor::ReactorEnv<Self::Reads, Self::Emits, Self::Config>,
            ) -> ::core::result::Result<(), ::aethereal_bloomery_program::FaultError> #body
        }
    };
    Ok((sub_item, on_impl))
}

fn render_snapshot(func: &ImplItemFn) -> TokenStream2 {
    let attrs = &func.attrs;
    let block = &func.block;
    quote! {
        #( #attrs )*
        fn snapshot(&self) -> ::core::option::Option<::alloc::vec::Vec<u8>> #block
    }
}

fn render_restore(func: &ImplItemFn) -> syn::Result<TokenStream2> {
    let attrs = &func.attrs;
    let block = &func.block;
    let pat = func
        .sig
        .inputs
        .iter()
        .find_map(|arg| match arg {
            FnArg::Typed(pat_ty) => Some(&pat_ty.pat),
            FnArg::Receiver(_) => None,
        })
        .ok_or_else(|| syn::Error::new(func.sig.span(), "`#[restore]` method must take `(&mut self, bytes: &[u8])`"))?;
    Ok(quote! {
        #( #attrs )*
        fn restore(&mut self, #pat: &[u8]) -> ::core::result::Result<(), ::aethereal_bloomery_program::FaultError> #block
    })
}

fn render_query(func: &ImplItemFn) -> syn::Result<TokenStream2> {
    let attrs = &func.attrs;
    let block = &func.block;
    let pat = func
        .sig
        .inputs
        .iter()
        .find_map(|arg| match arg {
            FnArg::Typed(pat_ty) => Some(&pat_ty.pat),
            FnArg::Receiver(_) => None,
        })
        .ok_or_else(|| syn::Error::new(func.sig.span(), "`#[query]` method must take `(&self, query: &Query)`"))?;
    Ok(quote! {
        #( #attrs )*
        fn query(&self, #pat: &Self::Query) -> ::core::result::Result<Self::Answer, ::aethereal_bloomery_program::FaultError> #block
    })
}
