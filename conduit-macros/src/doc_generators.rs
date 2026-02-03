use std::{fmt::Display, path::Path};

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{ToTokens, quote};
use syn::{Attribute, Expr, Field, Ident, ItemEnum, Lit, MetaNameValue, Variant, parse::Parse};

pub struct Restrictions {
    ident: Ident,
    variants: Vec<Restriction>,
}

pub struct Restriction {
    ident: Ident,
    doc_comments: Vec<String>,
}

impl Parse for Restrictions {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let ItemEnum {
            ident,
            variants,
            // Might be useful later.
            attrs: _,
            ..
        } = ItemEnum::parse(input)?;

        let variants = variants
            .into_iter()
            .map(|Variant { attrs, ident, .. }| {
                let doc_comments = attrs
                    .into_iter()
                    .filter_map(|attr| {
                        if let syn::Meta::NameValue(MetaNameValue { path, value, .. }) = attr.meta
                            && path.is_ident("doc")
                            && let Expr::Lit(lit) = value
                            && let Lit::Str(string) = lit.lit
                        {
                            Some(string.value().trim().to_owned() + "\n")
                        } else {
                            None
                        }
                    })
                    .collect();

                Ok(Restriction {
                    ident,
                    doc_comments,
                })
            })
            .collect::<syn::Result<Vec<_>>>()?;

        Ok(Self { ident, variants })
    }
}

/// Produces the following function on said restriction:
/// - `variant_doc_comments`, returning each variant and it's doc comment.
impl ToTokens for Restrictions {
    fn to_tokens(&self, tokens: &mut TokenStream2) {
        let Self { ident, variants } = self;
        let output = quote! {
            impl DocumentRestrictions for #ident {
                fn variant_doc_comments() -> Vec<(Self, String)> {
                    vec![#( (#variants), )*]
                }
            }
        };

        tokens.extend(output);
    }
}

impl ToTokens for Restriction {
    fn to_tokens(&self, tokens: &mut TokenStream2) {
        let Self {
            ident,
            doc_comments,
        } = self;

        let doc_comment = doc_comments
            .iter()
            .map(|attr| attr.trim())
            .collect::<Vec<_>>()
            .join("\n");

        // `String::from` because despite `doc_comment` being a `String`, the macro still ends up
        // with a `&str` somehow.
        tokens.extend(quote!( (Self::#ident, String::from(#doc_comment) ) ))
    }
}
