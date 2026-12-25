//! `#[derive(Upgrades)]`: live-upgrade readiness and field-by-field state takeover over a type's portable form
//! (ADR-0054). `aethereal-actor` re-exports it beside the trait.

use crate::lifetimes::reject_lifetimes;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::meta::ParseNestedMeta;
use syn::spanned::Spanned;
use syn::{Attribute, Data, DeriveInput, Expr, Field, Fields, Index, LitStr, Path, Token};

/// How `Upgrades::upgrade` answers whether the actor is ready to move.
enum Readiness {
    /// Always ready (`Upgrade::Now`).
    Now,
    /// Delegates to a method or function path `fn(&Self) -> Upgrade`.
    When(Path),
}

/// Container-level `#[upgrade(…)]` options on the actor struct.
struct ContainerOptions {
    readiness: Readiness,
    after: Option<Path>,
}

/// Where one field's value comes from during `take_over`.
enum FieldSource {
    /// `old.form.<field>.ok().flatten().unwrap_or_default()`.
    Default,
    /// `old.form.<field>?.ok_or_else(|| TakeOverError::missing("<field>"))?`.
    Required,
    /// `old.form.<field>.ok().flatten().unwrap_or_else(|| <expr>)`.
    DefaultExpr(Expr),
    /// `Default::default()`, ignoring `old.form.<field>`.
    ResetDefault,
    /// `<expr>`, ignoring `old.form.<field>`.
    ResetExpr(Expr),
}

/// Field-level `#[upgrade(…)]` options on one struct field.
struct FieldSpec {
    source: FieldSource,
    map: Option<Expr>,
}

/// `impl Upgrades for <struct>` built from `#[upgrade(…)]` container and field attributes.
pub fn expand(input: &DeriveInput) -> syn::Result<TokenStream2> {
    reject_lifetimes(&input.generics, "Upgrades")?;

    let fields = match &input.data {
        Data::Struct(data) => &data.fields,
        Data::Enum(_) => {
            let message = "`Upgrades` builds a struct's state by field: implement `Upgrades` by hand for an enum";
            return Err(syn::Error::new_spanned(&input.ident, message));
        }
        Data::Union(_) => {
            let message = "`Upgrades` builds a struct's state by field: derive it on a struct";
            return Err(syn::Error::new_spanned(&input.ident, message));
        }
    };

    let options = parse_container(&input.attrs)?;
    let (bindings, construction, reads_old) = build_fields(fields)?;
    let upgrade_body = match &options.readiness {
        Readiness::Now => quote!(::aethereal_actor::Upgrade::Now),
        Readiness::When(path) => quote!(#path(self)),
    };
    let old_param = if reads_old {
        quote!(__old)
    } else {
        quote!(_old)
    };
    let finish = options.after.as_ref().map_or_else(
        || quote!(::core::result::Result::Ok(#construction)),
        |path| {
            quote! {
                let mut __built = #construction;
                ::aethereal_actor::__derive::AfterUpgrade::into_take_over(#path(&mut __built))?;
                ::core::result::Result::Ok(__built)
            }
        },
    );

    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics ::aethereal_actor::Upgrades for #name #ty_generics #where_clause {
            fn upgrade(&self) -> ::aethereal_actor::Upgrade {
                #upgrade_body
            }

            #[allow(
                clippy::too_many_lines,
                clippy::redundant_closure_call,
                clippy::unnecessary_lazy_evaluations,
            )]
            fn take_over(
                #old_param: ::aethereal_actor::Portable<'_, Self>,
            ) -> ::core::result::Result<Self, ::aethereal_actor::TakeOverError> {
                #( #bindings )*
                #finish
            }
        }
    })
}

/// Parses container-level `#[upgrade(…)]` attributes on a struct.
fn parse_container(attrs: &[Attribute]) -> syn::Result<ContainerOptions> {
    let mut readiness: Option<Readiness> = None;
    let mut after: Option<Path> = None;

    for attr in attrs.iter().filter(|attr| attr.path().is_ident("upgrade")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("now") {
                if readiness.is_some() {
                    return Err(meta.error("`now` or `when` is written once in `#[upgrade(…)]`"));
                }
                readiness = Some(Readiness::Now);
                return Ok(());
            }
            if meta.path.is_ident("when") {
                if readiness.is_some() {
                    return Err(meta.error("`now` or `when` is written once in `#[upgrade(…)]`"));
                }
                readiness = Some(Readiness::When(parse_path_value(&meta)?));
                return Ok(());
            }
            if meta.path.is_ident("after") {
                if after.is_some() {
                    return Err(meta.error("`after` is written once in `#[upgrade(…)]`"));
                }
                after = Some(parse_path_value(&meta)?);
                return Ok(());
            }

            Err(meta.error("expected `now`, `when = …`, or `after = …` inside `#[upgrade(…)]`"))
        })?;
    }

    Ok(ContainerOptions { readiness: readiness.unwrap_or(Readiness::Now), after })
}

/// Parses a function or method path written either bare (`Self::after_upgrade`) or quoted (`"Self::after_upgrade"`).
fn parse_path_value(meta: &ParseNestedMeta<'_>) -> syn::Result<Path> {
    let value = meta.value()?;
    if value.peek(LitStr) {
        let literal: LitStr = value.parse()?;
        return literal.parse();
    }

    value.parse()
}

/// Builds per-field `let` bindings in declaration order, the `Self` constructor expression, and whether `__old` is read.
fn build_fields(fields: &Fields) -> syn::Result<(Vec<TokenStream2>, TokenStream2, bool)> {
    match fields {
        Fields::Unit => Ok((Vec::new(), quote!(Self), false)),
        Fields::Named(named) => {
            let mut bindings = Vec::with_capacity(named.named.len());
            let mut idents = Vec::with_capacity(named.named.len());
            let mut reads_old = false;

            for field in &named.named {
                let ident = field.ident.as_ref().expect("named field has ident");
                let key = ident.to_string();
                let spec = parse_field(field)?;
                let (expr, uses_old) = field_expr(&quote!(#ident), &key, &spec);
                reads_old |= uses_old;
                bindings.push(quote!(let #ident = #expr;));
                idents.push(ident);
            }

            Ok((bindings, quote!(Self { #( #idents, )* }), reads_old))
        }
        Fields::Unnamed(unnamed) => {
            let mut bindings = Vec::with_capacity(unnamed.unnamed.len());
            let mut names = Vec::with_capacity(unnamed.unnamed.len());
            let mut reads_old = false;

            for (position, field) in unnamed.unnamed.iter().enumerate() {
                let member = Index::from(position);
                let key = position.to_string();
                let binding = format_ident!("__field_{position}");
                let spec = parse_field(field)?;
                let (expr, uses_old) = field_expr(&quote!(#member), &key, &spec);
                reads_old |= uses_old;
                bindings.push(quote!(let #binding = #expr;));
                names.push(binding);
            }

            Ok((bindings, quote!(Self ( #( #names, )* )), reads_old))
        }
    }
}

/// Parses field-level `#[upgrade(…)]` attributes on one struct field.
fn parse_field(field: &Field) -> syn::Result<FieldSpec> {
    let mut source: Option<FieldSource> = None;
    let mut map: Option<Expr> = None;

    for attr in field.attrs.iter().filter(|attr| attr.path().is_ident("upgrade")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("required") {
                if source.is_some() {
                    return Err(meta.error("`required`, `default`, and `reset` are mutually exclusive"));
                }
                source = Some(FieldSource::Required);
                return Ok(());
            }
            if meta.path.is_ident("default") {
                if source.is_some() {
                    return Err(meta.error("`required`, `default`, and `reset` are mutually exclusive"));
                }
                let expr: Expr = meta.value()?.parse()?;
                source = Some(FieldSource::DefaultExpr(expr));
                return Ok(());
            }
            if meta.path.is_ident("reset") {
                if source.is_some() {
                    return Err(meta.error("`required`, `default`, and `reset` are mutually exclusive"));
                }
                if meta.input.peek(Token![=]) {
                    let expr: Expr = meta.value()?.parse()?;
                    source = Some(FieldSource::ResetExpr(expr));
                } else {
                    source = Some(FieldSource::ResetDefault);
                }
                return Ok(());
            }
            if meta.path.is_ident("map") {
                if map.is_some() {
                    return Err(meta.error("`map` is written once on a field"));
                }
                let expr: Expr = meta.value()?.parse()?;
                map = Some(expr);
                return Ok(());
            }

            Err(meta.error(
                "expected `required`, `default = <expr>`, `reset`, `reset = <expr>`, or `map = <expr>` \
                 inside `#[upgrade(…)]`",
            ))
        })?;
    }

    let source = source.unwrap_or(FieldSource::Default);
    let is_reset = matches!(source, FieldSource::ResetDefault | FieldSource::ResetExpr(_));
    if is_reset {
        if let Some(expr) = &map {
            return Err(syn::Error::new(expr.span(), "`map` cannot be combined with `reset`"));
        }
    }

    Ok(FieldSpec { source, map })
}

/// The expression producing one field's value, and whether it reads `__old`.
fn field_expr(member: &TokenStream2, key: &str, spec: &FieldSpec) -> (TokenStream2, bool) {
    let (base, uses_old) = match &spec.source {
        FieldSource::Default => (quote!(__old.form.#member.ok().flatten().unwrap_or_default()), true),
        FieldSource::Required => {
            (quote!(__old.form.#member?.ok_or_else(|| ::aethereal_actor::TakeOverError::missing(#key))?), true)
        }
        FieldSource::DefaultExpr(expr) => (quote!(__old.form.#member.ok().flatten().unwrap_or_else(|| #expr)), true),
        FieldSource::ResetDefault => (quote!(::core::default::Default::default()), false),
        FieldSource::ResetExpr(expr) => (quote!(#expr), false),
    };

    let expr = match &spec.map {
        Some(map) => quote!(::aethereal_actor::__derive::map_field(#base, #map)),
        None => base,
    };

    (expr, uses_old)
}
