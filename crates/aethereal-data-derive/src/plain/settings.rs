//! `#[settings]` and `#[flag]`: a settings kind, with a handle for each named field and the flags it suggests
//! (ADR-0028); or a tool's input, with the flags its command line is typed with (ADR-0053).

use super::kind::Declaration;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{Attribute, Data, DeriveInput, Expr, ExprLit, Field, Fields, Lit, LitChar, LitStr, Meta, Path};

/// Whether the derived type is a settings kind or a tool's input, read from its attributes.
pub enum Marked {
    /// `#[settings]` is written, by the attribute of this path.
    Settings(Path),
    /// No `#[settings]` is written, and a field is marked `#[flag]`: the derive writes `Flagged`, for a tool's input
    /// (ADR-0053).
    Flagged,
    /// Neither: the derive writes no `Settings`, no `Flagged`, and no handles.
    Plain,
}

/// Where a `#[flag]` is read: whether it may name a field filled by position.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Marking {
    /// On a field of a settings kind: never by position.
    Setting,
    /// On a field of a tool's input: by position too.
    ToolInput,
}

impl Marked {
    /// The mark `input` carries, refusing a `#[settings]` that is repeated, misplaced, holds anything, or marks a
    /// type that is not a kind, and a `#[flag]` anywhere but on a named field of a struct.
    pub fn of(input: &DeriveInput, declaration: &Declaration) -> syn::Result<Self> {
        let mut marked = Self::Plain;

        for attr in input.attrs.iter().filter(|attr| is_settings(attr)) {
            let already = matches!(marked, Self::Settings(_));
            if already {
                return Err(syn::Error::new_spanned(attr, "`settings` is written once on a type"));
            }
            let bare = matches!(attr.meta, Meta::Path(_));
            if !bare {
                let message = "`settings` holds nothing: the section's name is given where it is added";
                return Err(syn::Error::new_spanned(attr, message));
            }
            marked = Self::Settings(attr.path().clone());
        }

        marked.refuse_misplaced(input, declaration)?;

        let Self::Plain = marked else {
            return Ok(marked);
        };
        let Data::Struct(data) = &input.data else {
            return Ok(marked);
        };
        let flagged = data.fields.iter().flat_map(|field| &field.attrs).any(is_flag);
        if !flagged {
            return Ok(marked);
        }
        let has_parameters = !input.generics.params.is_empty();
        if has_parameters {
            return Err(syn::Error::new_spanned(
                &input.generics,
                "a struct whose fields are flags has no type parameters",
            ));
        }

        Ok(Self::Flagged)
    }

    /// Refuses settings that are not a plain struct kind, and `#[settings]` or `#[flag]` where they do not belong.
    fn refuse_misplaced(&self, input: &DeriveInput, declaration: &Declaration) -> syn::Result<()> {
        let Data::Struct(data) = &input.data else {
            return refuse_in_enum(input, self);
        };

        for attr in data.fields.iter().flat_map(|field| &field.attrs) {
            if is_settings(attr) {
                return Err(syn::Error::new_spanned(attr, "`settings` marks the type and is written on the type"));
            }
        }

        let positional = matches!(data.fields, Fields::Unnamed(_));
        if positional {
            let flagged = data.fields.iter().flat_map(|field| &field.attrs).find(|attr| is_flag(attr));
            if let Some(attr) = flagged {
                return Err(syn::Error::new_spanned(attr, "`flag` is written on a named field"));
            }
        }

        let Self::Settings(mark) = self else {
            return Ok(());
        };

        let is_kind = matches!(declaration, Declaration::Named(_));
        if !is_kind {
            let message = "settings are a kind: write `#[kind(name = \"…\")]` beside `#[settings]`";
            return Err(syn::Error::new_spanned(mark, message));
        }
        let has_parameters = !input.generics.params.is_empty();
        if has_parameters {
            return Err(syn::Error::new_spanned(&input.generics, "a settings kind has no type parameters"));
        }

        Ok(())
    }

    /// `impl Settings` and the field handles for a settings kind, `impl Flagged` for a tool's input; nothing
    /// otherwise.
    pub fn implementation(&self, input: &DeriveInput) -> syn::Result<TokenStream2> {
        let marking = match self {
            Self::Settings(_) => Marking::Setting,
            Self::Flagged => Marking::ToolInput,
            Self::Plain => return Ok(TokenStream2::new()),
        };
        let Data::Struct(data) = &input.data else {
            return Ok(TokenStream2::new());
        };
        let name = &input.ident;
        let named: Vec<&Field> = match &data.fields {
            Fields::Named(fields) => fields.named.iter().collect(),
            Fields::Unnamed(_) | Fields::Unit => Vec::new(),
        };

        let mut declared = Vec::new();
        let mut handles = Vec::new();
        for field in named {
            let Some(ident) = &field.ident else {
                return Err(syn::Error::new_spanned(field, "the derive expects named fields to have names"));
            };
            let field_name = ident.to_string();
            let field_name = field_name.trim_start_matches("r#");
            let doc = doc_of(&field.attrs);
            let flag = suggested(field, field_name, marking)?;
            declared.push(quote! {
                ::aethereal_data::config::Declared { name: #field_name, doc: #doc, flag: #flag }
            });

            let handle = format_ident!("{}", field_name.to_uppercase());
            let visibility = &field.vis;
            let field_type = &field.ty;
            let handle_doc = format!("The handle of the field `{field_name}`.");
            handles.push(quote! {
                #[doc = #handle_doc]
                #visibility const #handle: ::aethereal_data::config::Field<Self, #field_type> =
                    ::aethereal_data::__derive::field(#field_name, #doc);
            });
        }

        let shape = match &data.fields {
            Fields::Named(_) => quote! {
                #[automatically_derived]
                impl ::aethereal_data::config::Members for #name {}
            },
            Fields::Unnamed(fields) if fields.unnamed.len() == 1 => {
                let value = &fields.unnamed[0].ty;
                quote! {
                    #[automatically_derived]
                    impl ::aethereal_data::config::Sole for #name {
                        type Value = #value;
                    }
                }
            }
            Fields::Unnamed(_) | Fields::Unit => TokenStream2::new(),
        };

        if marking == Marking::ToolInput {
            return Ok(quote! {
                #[automatically_derived]
                impl ::aethereal_data::config::Flagged for #name {
                    const FIELDS: &'static [::aethereal_data::config::Declared] = &[ #( #declared ),* ];
                }
            });
        }

        Ok(quote! {
            #[automatically_derived]
            impl ::aethereal_data::config::Settings for #name {
                const FIELDS: &'static [::aethereal_data::config::Declared] = &[ #( #declared ),* ];
            }

            #shape

            #[automatically_derived]
            #[allow(dead_code)]
            impl #name {
                #( #handles )*
            }
        })
    }
}

/// Refuses `#[settings]` and `#[flag]` on an enum: a settings kind is a struct of fields.
fn refuse_in_enum(input: &DeriveInput, marked: &Marked) -> syn::Result<()> {
    if let Marked::Settings(mark) = marked {
        return Err(syn::Error::new_spanned(mark, "a settings kind is a struct"));
    }
    let Data::Enum(data) = &input.data else {
        return Ok(());
    };
    let variants = data.variants.iter().flat_map(|variant| &variant.attrs);
    let fields = data.variants.iter().flat_map(|variant| &variant.fields).flat_map(|field| &field.attrs);
    for attr in variants.chain(fields) {
        let misplaced = is_settings(attr) || is_flag(attr);
        if misplaced {
            return Err(syn::Error::new_spanned(attr, "`settings` and `flag` belong on a struct and its fields"));
        }
    }

    Ok(())
}

/// Whether `attr` is `#[settings …]`.
fn is_settings(attr: &Attribute) -> bool {
    attr.path().is_ident("settings")
}

/// Whether `attr` is `#[flag …]`.
fn is_flag(attr: &Attribute) -> bool {
    attr.path().is_ident("flag")
}

/// The string literal `value` is, through the invisible groups a `macro_rules!` fragment arrives in.
fn string_value(mut value: Expr) -> syn::Result<LitStr> {
    while let Expr::Group(group) = value {
        value = *group.expr;
    }
    let Expr::Lit(ExprLit { lit: Lit::Str(literal), .. }) = value else {
        return Err(syn::Error::new_spanned(value, "expected a string literal"));
    };

    Ok(literal)
}

/// The char literal `value` is, through the invisible groups a `macro_rules!` fragment arrives in.
fn char_value(mut value: Expr) -> syn::Result<LitChar> {
    while let Expr::Group(group) = value {
        value = *group.expr;
    }
    let Expr::Lit(ExprLit { lit: Lit::Char(literal), .. }) = value else {
        return Err(syn::Error::new_spanned(value, "expected a char literal"));
    };

    Ok(literal)
}

/// The field's doc comment: each `///` line without its first space, joined by newlines.
fn doc_of(attrs: &[Attribute]) -> String {
    let mut lines = Vec::new();
    for attr in attrs {
        let is_doc = attr.path().is_ident("doc");
        if !is_doc {
            continue;
        }
        let Meta::NameValue(pair) = &attr.meta else {
            continue;
        };
        let Expr::Lit(ExprLit { lit: Lit::Str(literal), .. }) = &pair.value else {
            continue;
        };
        let line = literal.value();
        let line = line.strip_prefix(' ').unwrap_or(&line).to_owned();
        lines.push(line);
    }

    lines.join("\n").trim().to_owned()
}

/// The `Suggested` the field's `#[flag]` writes: `position`, read only on a tool's input; or its `long`, by default
/// the field's name with `_` written `-`, and its `short` when it has one, which only a tool's input has.
fn suggested(field: &Field, field_name: &str, marking: Marking) -> syn::Result<TokenStream2> {
    let mut flags = field.attrs.iter().filter(|attr| is_flag(attr));
    let Some(attr) = flags.next() else {
        return Ok(quote! { ::aethereal_data::config::Suggested::NoFlag });
    };
    if let Some(second) = flags.next() {
        return Err(syn::Error::new_spanned(second, "`flag` is written once on a field"));
    }

    let mut long: Vec<LitStr> = Vec::new();
    let mut short: Vec<LitChar> = Vec::new();
    let mut position = false;
    let bare = matches!(attr.meta, Meta::Path(_));
    if !bare {
        attr.parse_nested_meta(|meta| {
            let is_long = meta.path.is_ident("long");
            let is_short = meta.path.is_ident("short");
            let is_position = meta.path.is_ident("position");
            if is_position {
                if position {
                    return Err(meta.error("`position` is written once"));
                }
                position = true;
                return Ok(());
            }
            if is_long {
                let already = !long.is_empty();
                if already {
                    return Err(meta.error("`long` is written once"));
                }
                long.push(string_value(meta.value()?.parse()?)?);
                return Ok(());
            }
            if is_short {
                let already = !short.is_empty();
                if already {
                    return Err(meta.error("`short` is written once"));
                }
                short.push(char_value(meta.value()?.parse()?)?);
                return Ok(());
            }
            Err(meta.error("`flag` holds `long = \"…\"` and `short = '…'`, or `position`"))
        })?;
    }

    if position {
        let setting = marking == Marking::Setting;
        if setting {
            let message = "a setting is not filled by position: a program's sections come from several roots, and no \
                           order among them is one a person could type";
            return Err(syn::Error::new_spanned(attr, message));
        }
        let named = !long.is_empty() || !short.is_empty();
        if named {
            return Err(syn::Error::new_spanned(attr, "a flag filled by position has no `long` or `short` name"));
        }
        return Ok(quote! { ::aethereal_data::config::Suggested::Position });
    }

    // A setting's flag is named within its section, so two sections never collide; a short letter is a top-level
    // name, which only the program gives.
    let setting = marking == Marking::Setting;
    let lettered = !short.is_empty();
    let refused = setting && lettered;
    if refused {
        let message = "a setting suggests no short letter: its flag is named within its section, and a short letter \
                       is the program's to give, with `Flags::flag`";
        return Err(syn::Error::new_spanned(attr, message));
    }

    let long = long.pop().map_or_else(|| field_name.replace('_', "-"), |literal| literal.value());
    let flag = short.pop().map_or_else(
        || quote! { ::aethereal_data::config::Suggested::Long { long: #long } },
        |letter| quote! { ::aethereal_data::config::Suggested::LongAndShort { long: #long, short: #letter } },
    );

    Ok(flag)
}
