//! `#[tools]` / `#[tool]` attribute macro implementation.

use crate::docs::extract_doc;
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{
    Attribute, Expr, FnArg, GenericArgument, Ident, ImplItem, ImplItemFn, ItemImpl, LitStr, Meta, Pat, PatType,
    PathArguments, ReturnType, Token, Type,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SheetMode {
    Json,
    Flagged,
}

pub struct BlockArgs {
    host: bool,
    sheet_mode: Option<SheetMode>,
    is_async: bool,
    prefix: Option<LitStr>,
}

impl Parse for BlockArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut args = Self { host: false, sheet_mode: None, is_async: false, prefix: None };

        while !input.is_empty() {
            if input.peek(Token![async]) {
                let kw = input.parse::<Token![async]>()?;
                if args.is_async {
                    return Err(syn::Error::new(kw.span(), "duplicate `async` in `#[tools(...)]`"));
                }
                args.is_async = true;
            } else {
                let key: Ident = input.parse()?;
                match key.to_string().as_str() {
                    "host" => {
                        if args.host {
                            return Err(syn::Error::new(key.span(), "duplicate `host` in `#[tools(...)]`"));
                        }
                        args.host = true;
                    }
                    "flagged" => {
                        if args.sheet_mode.is_some() {
                            return Err(syn::Error::new(
                                key.span(),
                                "specify at most one of `flagged` or `json` in `#[tools(...)]`",
                            ));
                        }
                        args.sheet_mode = Some(SheetMode::Flagged);
                    }
                    "json" => {
                        if args.sheet_mode.is_some() {
                            return Err(syn::Error::new(
                                key.span(),
                                "specify at most one of `flagged` or `json` in `#[tools(...)]`",
                            ));
                        }
                        args.sheet_mode = Some(SheetMode::Json);
                    }
                    "prefix" => {
                        input.parse::<Token![=]>()?;
                        if args.prefix.is_some() {
                            return Err(syn::Error::new(key.span(), "duplicate `prefix` in `#[tools(...)]`"));
                        }
                        args.prefix = Some(input.parse()?);
                    }
                    other => {
                        return Err(syn::Error::new(
                            key.span(),
                            format!(
                                "unknown `#[tools(...)]` option `{other}`; expected `host`, `flagged`, `json`, `async`, or `prefix = \"...\"`"
                            ),
                        ));
                    }
                }
            }

            if input.peek(Token![,]) {
                input.parse::<Token![,]>()?;
            }
        }

        Ok(args)
    }
}

struct MethodArgs {
    is_spec: bool,
    name: Option<LitStr>,
    doc: Option<LitStr>,
    sheet_mode: Option<SheetMode>,
    input_bytes: Option<Expr>,
}

fn parse_method_args(attr: &Attribute) -> syn::Result<MethodArgs> {
    let mut args = MethodArgs { is_spec: false, name: None, doc: None, sheet_mode: None, input_bytes: None };

    if matches!(attr.meta, Meta::Path(_)) {
        return Ok(args);
    }

    attr.parse_args_with(|stream: ParseStream<'_>| {
        while !stream.is_empty() {
            let key: Ident = stream.parse()?;
            match key.to_string().as_str() {
                "spec" => {
                    if args.is_spec {
                        return Err(syn::Error::new(key.span(), "duplicate `spec` in `#[tool(...)]`"));
                    }
                    args.is_spec = true;
                }
                "flagged" => {
                    if args.sheet_mode.is_some() {
                        return Err(syn::Error::new(
                            key.span(),
                            "specify at most one of `flagged` or `json` in `#[tool(...)]`",
                        ));
                    }
                    args.sheet_mode = Some(SheetMode::Flagged);
                }
                "json" => {
                    if args.sheet_mode.is_some() {
                        return Err(syn::Error::new(
                            key.span(),
                            "specify at most one of `flagged` or `json` in `#[tool(...)]`",
                        ));
                    }
                    args.sheet_mode = Some(SheetMode::Json);
                }
                "name" => {
                    stream.parse::<Token![=]>()?;
                    if args.name.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `name` in `#[tool(...)]`"));
                    }
                    args.name = Some(stream.parse()?);
                }
                "doc" => {
                    stream.parse::<Token![=]>()?;
                    if args.doc.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `doc` in `#[tool(...)]`"));
                    }
                    args.doc = Some(stream.parse()?);
                }
                "input_bytes" => {
                    stream.parse::<Token![=]>()?;
                    if args.input_bytes.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `input_bytes` in `#[tool(...)]`"));
                    }
                    args.input_bytes = Some(stream.parse()?);
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!(
                            "unknown `#[tool(...)]` option `{other}`; expected `spec`, `flagged`, `json`, `name = \"...\"`, `doc = \"...\"`, or `input_bytes = <expr>`"
                        ),
                    ));
                }
            }

            if stream.peek(Token![,]) {
                stream.parse::<Token![,]>()?;
            }
        }
        Ok(())
    })?;

    if args.is_spec {
        if let Some(name) = &args.name {
            return Err(syn::Error::new(
                name.span(),
                "`name` is not allowed with `#[tool(spec)]`; name comes from `ToolSpec::NAME`",
            ));
        }
        if let Some(doc) = &args.doc {
            return Err(syn::Error::new(
                doc.span(),
                "`doc` is not allowed with `#[tool(spec)]`; doc comes from `ToolSpec::DOC`",
            ));
        }
    }

    Ok(args)
}

#[derive(Clone, Copy)]
enum ReceiverKind {
    None,
    Ref,
    MutRef,
}

enum ParamRole {
    Turn,
    Caller { by_ref: bool },
    Input(Box<InputParam>),
}

struct InputParam {
    ident: Ident,
    ty: Type,
    field_attrs: Vec<Attribute>,
    has_flag: bool,
}

enum ReturnKind {
    Unit,
    Value(Type),
    Called,
    ReplyCalled,
    ResultValue(Type),
    ResultCalled,
    ResultReplyCalled,
}

fn is_turn_param(ty: &Type) -> bool {
    let Type::Reference(reference) = ty else {
        return false;
    };
    if reference.mutability.is_none() {
        return false;
    }
    let Type::Path(path) = &*reference.elem else {
        return false;
    };
    path.path.segments.last().is_some_and(|seg| seg.ident == "Turn")
}

fn caller_param(ty: &Type) -> Option<bool> {
    match ty {
        Type::Reference(reference) => {
            if reference.mutability.is_some() {
                return None;
            }
            let Type::Path(path) = &*reference.elem else {
                return None;
            };
            path.path.segments.last().is_some_and(|seg| seg.ident == "Caller").then_some(true)
        }
        Type::Path(path) => path.path.segments.last().is_some_and(|seg| seg.ident == "Caller").then_some(false),
        _ => None,
    }
}

fn extract_arg_doc(attr: &Attribute) -> syn::Result<LitStr> {
    attr.parse_args_with(|stream: ParseStream<'_>| {
        let key: Ident = stream.parse()?;
        if key != "doc" {
            return Err(syn::Error::new(key.span(), "expected `#[arg(doc = \"...\")]`"));
        }
        stream.parse::<Token![=]>()?;
        stream.parse::<LitStr>()
    })
}

fn is_called_type(ty: &Type) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };
    path.path.segments.last().is_some_and(|seg| seg.ident == "Called")
}

fn is_reply_called_type(ty: &Type) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };
    let Some(last) = path.path.segments.last() else {
        return false;
    };
    if last.ident != "Reply" {
        return false;
    }
    let PathArguments::AngleBracketed(args) = &last.arguments else {
        return false;
    };
    matches!(args.args.first(), Some(GenericArgument::Type(inner)) if is_called_type(inner))
}

fn classify_return(output: &ReturnType, is_spec: bool, is_async: bool) -> syn::Result<ReturnKind> {
    let ty = match output {
        ReturnType::Default => return Ok(ReturnKind::Unit),
        ReturnType::Type(_, ty) => &**ty,
    };

    if let Type::Tuple(tuple) = ty {
        if tuple.elems.is_empty() {
            return Ok(ReturnKind::Unit);
        }
    }

    if is_called_type(ty) {
        if !is_spec {
            return Err(syn::Error::new(
                ty.span(),
                "returning `Called` directly requires `#[tool(spec)]` so the output schema is known",
            ));
        }
        return Ok(ReturnKind::Called);
    }

    if is_reply_called_type(ty) {
        if !is_async {
            return Err(syn::Error::new(
                ty.span(),
                "returning `Reply<Called>` requires `#[tools(..., async)]` on the impl block",
            ));
        }
        if !is_spec {
            return Err(syn::Error::new(
                ty.span(),
                "returning `Reply<Called>` requires `#[tool(spec)]` so the output schema is known",
            ));
        }
        return Ok(ReturnKind::ReplyCalled);
    }

    if let Type::Path(path) = ty {
        if let Some(last) = path.path.segments.last() {
            if last.ident == "Result" {
                if let PathArguments::AngleBracketed(args) = &last.arguments {
                    if let Some(GenericArgument::Type(ok_ty)) = args.args.first() {
                        if is_called_type(ok_ty) {
                            if !is_spec {
                                return Err(syn::Error::new(
                                    ok_ty.span(),
                                    "returning `Result<Called, _>` requires `#[tool(spec)]` so the output schema is known",
                                ));
                            }
                            return Ok(ReturnKind::ResultCalled);
                        }
                        if is_reply_called_type(ok_ty) {
                            if !is_async {
                                return Err(syn::Error::new(
                                    ok_ty.span(),
                                    "returning `Result<Reply<Called>, _>` requires `#[tools(..., async)]` on the impl block",
                                ));
                            }
                            if !is_spec {
                                return Err(syn::Error::new(
                                    ok_ty.span(),
                                    "returning `Result<Reply<Called>, _>` requires `#[tool(spec)]` so the output schema is known",
                                ));
                            }
                            return Ok(ReturnKind::ResultReplyCalled);
                        }
                        return Ok(ReturnKind::ResultValue(ok_ty.clone()));
                    }
                }
            }
        }
    }

    Ok(ReturnKind::Value(ty.clone()))
}

struct GeneratedTool {
    synthesized_struct: Option<TokenStream>,
    sheet_expr: TokenStream,
    dispatch_branch: TokenStream,
}

/// What the dispatch hands a `#[tool]` method: how it takes `self`, then each parameter's role, in order.
struct MethodInputs {
    receiver: ReceiverKind,
    params: Vec<ParamRole>,
}

impl MethodInputs {
    /// Reads `method`'s parameters, taking off them the attributes that belong to the tool's input.
    fn read(method: &mut ImplItemFn, is_spec: bool) -> syn::Result<Self> {
        let mut receiver = ReceiverKind::None;
        let mut params: Vec<ParamRole> = Vec::new();

        for arg in &mut method.sig.inputs {
            match arg {
                FnArg::Receiver(rec) => {
                    if rec.reference.is_none() {
                        return Err(syn::Error::new(
                            rec.span(),
                            "`#[tool]` methods cannot take `self` by value; use `&mut self`, `&self`, or no receiver",
                        ));
                    }
                    receiver = if rec.mutability.is_some() {
                        ReceiverKind::MutRef
                    } else {
                        ReceiverKind::Ref
                    };
                }
                FnArg::Typed(pat_ty) => {
                    let role = read_param(pat_ty, is_spec)?;
                    let duplicate = params.iter().find_map(|seen| match (seen, &role) {
                        (ParamRole::Turn, ParamRole::Turn) => Some("duplicate `Turn` parameter in `#[tool]` method"),
                        (ParamRole::Caller { .. }, ParamRole::Caller { .. }) => {
                            Some("duplicate `Caller` parameter in `#[tool]` method")
                        }
                        _ => None,
                    });
                    if let Some(message) = duplicate {
                        return Err(syn::Error::new(pat_ty.span(), message));
                    }
                    params.push(role);
                }
            }
        }

        Ok(Self { receiver, params })
    }

    /// The parameters read from the call's input, in order.
    fn inputs(&self) -> Vec<&InputParam> {
        self.params
            .iter()
            .filter_map(|role| match role {
                ParamRole::Input(param) => Some(param.as_ref()),
                ParamRole::Turn | ParamRole::Caller { .. } => None,
            })
            .collect()
    }

    /// The call of `method` with each parameter's argument, `input` giving an input parameter's.
    fn invocation(&self, method: &Ident, input: impl Fn(&InputParam) -> TokenStream) -> TokenStream {
        let args = self.params.iter().map(|role| match role {
            ParamRole::Turn => quote!(turn),
            ParamRole::Caller { by_ref: true } => quote!(&call.caller),
            ParamRole::Caller { by_ref: false } => quote!(call.caller),
            ParamRole::Input(param) => input(param),
        });
        match self.receiver {
            ReceiverKind::None => quote!(Self::#method(#( #args ),*)),
            ReceiverKind::Ref | ReceiverKind::MutRef => quote!(self.#method(#( #args ),*)),
        }
    }
}

/// The role of one parameter besides `self`.
fn read_param(pat_ty: &mut PatType, is_spec: bool) -> syn::Result<ParamRole> {
    if is_turn_param(&pat_ty.ty) {
        return Ok(ParamRole::Turn);
    }
    if let Some(by_ref) = caller_param(&pat_ty.ty) {
        return Ok(ParamRole::Caller { by_ref });
    }

    let mut field_attrs = Vec::new();
    let mut has_flag = false;
    let mut kept_attrs = Vec::new();
    for attr in pat_ty.attrs.drain(..) {
        if attr.path().is_ident("flag") {
            has_flag = true;
            field_attrs.push(attr);
        } else if attr.path().is_ident("arg") {
            let doc_lit = extract_arg_doc(&attr)?;
            field_attrs.push(syn::parse_quote!(#[doc = #doc_lit]));
        } else if attr.path().is_ident("doc") {
            field_attrs.push(attr);
        } else {
            kept_attrs.push(attr);
        }
    }
    pat_ty.attrs = kept_attrs;

    let ident = match &*pat_ty.pat {
        Pat::Ident(pat_ident) => pat_ident.ident.clone(),
        Pat::Wild(_) if is_spec => format_ident!("__spec_input"),
        other => {
            return Err(syn::Error::new(other.span(), "`#[tool]` parameters must be simple identifiers"));
        }
    };

    Ok(ParamRole::Input(Box::new(InputParam { ident, ty: (*pat_ty.ty).clone(), field_attrs, has_flag })))
}

/// The tokens a tool's declaration gives its sheet and its dispatch.
struct ToolParts {
    synthesized_struct: Option<TokenStream>,
    name_expr: TokenStream,
    sheet_expr: TokenStream,
    decode_type: TokenStream,
    invocation: TokenStream,
}

/// The parts of a `#[tool(spec)]` method, whose one input parameter is a `ToolSpec` naming and describing the tool.
fn spec_parts(method: &ImplItemFn, inputs: &MethodInputs, sheet_mode: SheetMode) -> syn::Result<ToolParts> {
    let [spec_param] = inputs.inputs()[..] else {
        return Err(syn::Error::new(
            method.sig.span(),
            "`#[tool(spec)]` requires exactly one `ToolSpec` input parameter",
        ));
    };
    if spec_param.has_flag {
        return Err(syn::Error::new(
            spec_param.ident.span(),
            "`#[flag]` belongs on the `ToolSpec` struct fields, not on the `#[tool(spec)]` parameter",
        ));
    }

    let spec_ty = &spec_param.ty;
    let sheet_expr = match sheet_mode {
        SheetMode::Flagged => quote!(::aethereal_tools::ToolSheet::of_spec::<#spec_ty>()),
        SheetMode::Json => quote!(::aethereal_tools::ToolSheet::json_spec::<#spec_ty>()),
    };
    Ok(ToolParts {
        synthesized_struct: None,
        name_expr: quote!(<#spec_ty as ::aethereal_tools::ToolSpec>::NAME),
        sheet_expr,
        decode_type: quote!(<#spec_ty as ::aethereal_tools::ToolSpec>::Input),
        invocation: inputs.invocation(&method.sig.ident, |_| quote!(__aethereal_input)),
    })
}

/// The parts of an inline `#[tool]` method, the `index`th of its block, whose input parameters become the fields of a
/// struct written here.
fn inline_parts(
    index: usize,
    method: &ImplItemFn,
    inputs: &MethodInputs,
    method_args: MethodArgs,
    prefix: Option<&LitStr>,
    return_kind: &ReturnKind,
) -> syn::Result<ToolParts> {
    let fn_ident = &method.sig.ident;
    let tool_name = method_args.name.unwrap_or_else(|| {
        let prefix = prefix.map(LitStr::value).unwrap_or_default();
        LitStr::new(&format!("{prefix}{fn_ident}"), fn_ident.span())
    });
    let written_doc = method_args.doc.or_else(|| {
        let doc = extract_doc(&method.attrs)?;
        Some(LitStr::new(&doc, fn_ident.span()))
    });
    let tool_doc = written_doc.ok_or_else(|| {
        syn::Error::new(
            fn_ident.span(),
            "inline `#[tool]` method requires a `///` doc comment or `#[tool(doc = \"...\")]`",
        )
    })?;

    let struct_ident = format_ident!("__AetherealToolInput{index}", span = Span::mixed_site());
    let input_params = inputs.inputs();
    let field_defs = input_params.iter().map(|param| {
        let attrs = &param.field_attrs;
        let ident = &param.ident;
        let ty = &param.ty;
        quote! {
            #( #attrs )*
            #ident: #ty,
        }
    });
    let synthesized = quote! {
        #[derive(::aethereal_tools::__derive::Plain)]
        #[allow(dead_code)]
        struct #struct_ident {
            #( #field_defs )*
        }
    };

    let output_schema_expr = match return_kind {
        ReturnKind::Unit => {
            quote!(<::aethereal_tools::__derive::Done as ::aethereal_tools::ToolOutput>::output())
        }
        ReturnKind::Value(ty) | ReturnKind::ResultValue(ty) => {
            quote!(<#ty as ::aethereal_tools::ToolOutput>::output())
        }
        ReturnKind::Called | ReturnKind::ReplyCalled | ReturnKind::ResultCalled | ReturnKind::ResultReplyCalled => {
            unreachable!("validated in classify_return")
        }
    };
    let any_flagged = input_params.iter().any(|param| param.has_flag);
    let sheet_ctor = if any_flagged {
        quote!(::aethereal_tools::ToolSheet::of::<#struct_ident>)
    } else {
        quote!(::aethereal_tools::ToolSheet::json::<#struct_ident>)
    };
    let sheet_expr = quote! {
        #sheet_ctor(
            ::aethereal_tools::__derive::Str::from_static(#tool_name),
            ::aethereal_tools::__derive::Str::from_static(#tool_doc),
            #output_schema_expr,
        )
    };

    Ok(ToolParts {
        synthesized_struct: Some(synthesized),
        name_expr: quote!(#tool_name),
        sheet_expr,
        decode_type: quote!(#struct_ident),
        invocation: inputs.invocation(fn_ident, |param| {
            let field = &param.ident;
            quote!(__aethereal_input.#field)
        }),
    })
}

/// `invocation`, with what it returns made into what the dispatch answers.
fn reply_conversion(return_kind: &ReturnKind, is_async: bool, invocation: &TokenStream) -> TokenStream {
    match (return_kind, is_async) {
        (ReturnKind::Unit, false) => quote! {
            #invocation;
            ::aethereal_tools::__derive::encode_value(::aethereal_tools::__derive::Done {}, turn)
        },
        (ReturnKind::Unit, true) => quote! {
            #invocation;
            ::aethereal_tools::__derive::encode_value(::aethereal_tools::__derive::Done {}, turn)
                .map(::aethereal_tools::__derive::Reply::Now)
        },
        (ReturnKind::Value(_), false) => quote! {
            ::aethereal_tools::__derive::encode_value(#invocation, turn)
        },
        (ReturnKind::Value(_), true) => quote! {
            ::aethereal_tools::__derive::encode_value(#invocation, turn)
                .map(::aethereal_tools::__derive::Reply::Now)
        },
        (ReturnKind::Called, false) | (ReturnKind::ReplyCalled, true) => {
            quote!(::core::result::Result::Ok(#invocation))
        }
        (ReturnKind::Called, true) => {
            quote!(::core::result::Result::Ok(::aethereal_tools::__derive::Reply::Now(#invocation)))
        }
        (ReturnKind::ResultValue(_), false) => quote! {
            ::aethereal_tools::__derive::encode_result(#invocation, turn)
        },
        (ReturnKind::ResultValue(_), true) => quote! {
            ::aethereal_tools::__derive::encode_result(#invocation, turn)
                .map(::aethereal_tools::__derive::Reply::Now)
        },
        (ReturnKind::ResultCalled, false) => quote! {
            ::aethereal_tools::__derive::encode_called_result(#invocation)
        },
        (ReturnKind::ResultCalled, true) => quote! {
            ::aethereal_tools::__derive::encode_called_result(#invocation)
                .map(::aethereal_tools::__derive::Reply::Now)
        },
        (ReturnKind::ResultReplyCalled, true) => quote!(#invocation),
        (ReturnKind::ReplyCalled | ReturnKind::ResultReplyCalled, false) => {
            unreachable!("validated in classify_return")
        }
    }
}

fn process_tool_method(
    index: usize,
    method: &mut ImplItemFn,
    method_args: MethodArgs,
    block_args: &BlockArgs,
) -> syn::Result<GeneratedTool> {
    let is_spec = method_args.is_spec;
    let inputs = MethodInputs::read(method, is_spec)?;
    let return_kind = classify_return(&method.sig.output, is_spec, block_args.is_async)?;
    let budget_expr = method_args
        .input_bytes
        .as_ref()
        .map_or_else(|| quote!(::aethereal_tools::__derive::DEFAULT_DECODE_BUDGET_BYTES), |expr| quote!(#expr));

    let ToolParts { synthesized_struct, name_expr, sheet_expr, decode_type, invocation } = if is_spec {
        let sheet_mode = method_args.sheet_mode.or(block_args.sheet_mode).unwrap_or(SheetMode::Json);
        spec_parts(method, &inputs, sheet_mode)?
    } else {
        inline_parts(index, method, &inputs, method_args, block_args.prefix.as_ref(), &return_kind)?
    };
    let reply_conversion = reply_conversion(&return_kind, block_args.is_async, &invocation);

    let decode_fail_return = if block_args.is_async {
        quote!(return ::core::result::Result::Ok(::aethereal_tools::__derive::Reply::Now(refused)))
    } else {
        quote!(return ::core::result::Result::Ok(refused))
    };

    let dispatch_branch = quote! {
        if call.tool.as_str() == #name_expr {
            let __aethereal_input = match ::aethereal_tools::__derive::decode_input::<#decode_type, Self>(
                call,
                turn,
                #name_expr,
                #budget_expr,
            ) {
                ::core::result::Result::Ok(input) => input,
                ::core::result::Result::Err(refused) => #decode_fail_return,
            };
            return { #reply_conversion };
        }
    };

    Ok(GeneratedTool { synthesized_struct, sheet_expr, dispatch_branch })
}

/// The `#[tool]` attribute of `method`, taken off it.
fn take_tool_attr(method: &mut ImplItemFn) -> syn::Result<Option<Attribute>> {
    let mut tool_attr = None;
    let mut kept_attrs = Vec::new();
    for attr in method.attrs.drain(..) {
        if attr.path().is_ident("tool") {
            if tool_attr.is_some() {
                return Err(syn::Error::new(attr.span(), "duplicate `#[tool]` attribute on method"));
            }
            tool_attr = Some(attr);
        } else {
            kept_attrs.push(attr);
        }
    }
    method.attrs = kept_attrs;
    Ok(tool_attr)
}

/// The `Tool` impl of a `#[tools(host)]` block's type, which gives a host its sheets and the actor that serves them.
fn host_impl(item: &ItemImpl) -> TokenStream {
    let self_ty = &item.self_ty;
    let (impl_generics, _, where_clause) = item.generics.split_for_impl();
    quote! {
        impl #impl_generics ::aethereal_tools::Tool for #self_ty #where_clause {
            type Needs = ();

            fn config((): ()) -> Self::Config {
                ::core::default::Default::default()
            }

            fn sheets() -> ::aethereal_tools::__derive::Vec<::aethereal_tools::ToolSheet> {
                Self::tool_sheets()
            }

            fn worker(
                me: ::aethereal_tools::__derive::ActorRef<Self>,
            ) -> ::aethereal_tools::__derive::ProtocolRef<::aethereal_tools::Tooling> {
                me.protocol()
            }
        }
    }
}

pub fn expand(block_args: &BlockArgs, mut item: ItemImpl) -> syn::Result<TokenStream> {
    if item.trait_.is_some() {
        return Err(syn::Error::new(
            item.impl_token.span(),
            "`#[tools]` must be placed on an inherent `impl Type { ... }` block, not a trait impl",
        ));
    }

    let mut generated = Vec::new();
    for impl_item in &mut item.items {
        let ImplItem::Fn(method) = impl_item else {
            continue;
        };

        if let Some(attr) = take_tool_attr(method)? {
            let method_args = parse_method_args(&attr)?;
            generated.push(process_tool_method(generated.len(), method, method_args, block_args)?);
            // The dispatch hands a method the input it decoded, and a spec's type is read off its parameter: that the
            // input is taken by value is not the method's own to choose.
            method.attrs.push(syn::parse_quote!(#[allow(clippy::needless_pass_by_value)]));
        }
    }

    if generated.is_empty() {
        return Err(syn::Error::new(item.impl_token.span(), "`#[tools]` block contains no `#[tool]` methods"));
    }

    let has_actor_attr =
        item.attrs.iter().any(|attr| attr.path().segments.last().is_some_and(|seg| seg.ident == "actor"));
    if has_actor_attr {
        item.items.push(syn::parse_quote! {
            #[request]
            fn __aethereal_tool_call(
                &mut self,
                call: ::aethereal_tools::Call,
                turn: &mut ::aethereal_tools::__derive::Turn<'_, Self>,
            ) -> ::core::result::Result<
                ::aethereal_tools::__derive::Reply<::aethereal_tools::Called>,
                ::aethereal_tools::__derive::Fault,
            > {
                self.dispatch_tool_reply(&call, turn)
            }
        });
    }

    let self_ty = &item.self_ty;
    let (impl_generics, _, where_clause) = item.generics.split_for_impl();

    let synthesized_structs: Vec<&TokenStream> =
        generated.iter().filter_map(|tool| tool.synthesized_struct.as_ref()).collect();
    let sheet_exprs: Vec<&TokenStream> = generated.iter().map(|tool| &tool.sheet_expr).collect();
    let dispatch_branches: Vec<&TokenStream> = generated.iter().map(|tool| &tool.dispatch_branch).collect();

    let (dispatch_ret, unknown_ret) = if block_args.is_async {
        (
            quote!(::aethereal_tools::__derive::Reply<::aethereal_tools::Called>),
            quote!(::core::result::Result::Ok(::aethereal_tools::__derive::Reply::Now(
                ::aethereal_tools::__derive::unknown_tool(&call.tool)
            ))),
        )
    } else {
        (
            quote!(::aethereal_tools::Called),
            quote!(::core::result::Result::Ok(::aethereal_tools::__derive::unknown_tool(&call.tool))),
        )
    };

    let reply_body = if block_args.is_async {
        quote!(self.dispatch_tool(call, turn))
    } else {
        quote!(self.dispatch_tool(call, turn).map(::aethereal_tools::__derive::Reply::Now))
    };

    let host_impl = block_args.host.then(|| host_impl(&item));

    Ok(quote! {
        #item

        const _: () = {
            #( #synthesized_structs )*

            impl #impl_generics #self_ty #where_clause {
                /// Returns the `ToolSheet` definitions for every `#[tool]` method declared on this type.
                #[must_use]
                pub fn tool_sheets() -> ::aethereal_tools::__derive::Vec<::aethereal_tools::ToolSheet> {
                    ::aethereal_tools::__derive::vec![
                        #( #sheet_exprs, )*
                    ]
                }

                /// Dispatches `call` to the matching `#[tool]` method declared on this type.
                #[allow(dead_code)]
                pub fn dispatch_tool(
                    &mut self,
                    call: &::aethereal_tools::Call,
                    turn: &mut ::aethereal_tools::__derive::Turn<'_, Self>,
                ) -> ::core::result::Result<#dispatch_ret, ::aethereal_tools::__derive::Fault> {
                    #( #dispatch_branches )*
                    #unknown_ret
                }

                /// Uniform `Reply<Called>` dispatcher called by `#[actor(..., tools)]` for both sync and async blocks.
                #[doc(hidden)]
                #[allow(dead_code)]
                pub fn dispatch_tool_reply(
                    &mut self,
                    call: &::aethereal_tools::Call,
                    turn: &mut ::aethereal_tools::__derive::Turn<'_, Self>,
                ) -> ::core::result::Result<
                    ::aethereal_tools::__derive::Reply<::aethereal_tools::Called>,
                    ::aethereal_tools::__derive::Fault,
                > {
                    #reply_body
                }
            }

            #host_impl
        };
    })
}
