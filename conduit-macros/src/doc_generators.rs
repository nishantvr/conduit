use proc_macro2::TokenStream as TokenStream2;
use quote::{ToTokens, quote};
use syn::{Attribute, Expr, Ident, ItemEnum, Lit, MetaNameValue, Variant, parse::Parse};

pub(super) struct Restrictions {
    ident: Ident,
    doc_comment: String,
    variants: Vec<Restriction>,
}

struct Restriction {
    ident: Ident,
    doc_comment: String,
}

impl Parse for Restrictions {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let ItemEnum {
            ident,
            variants,
            attrs,
            ..
        } = ItemEnum::parse(input)?;

        let variants = variants
            .into_iter()
            .map(|Variant { attrs, ident, .. }| {
                let doc_comment = attrs_to_doc_comment(attrs);

                Ok(Restriction { ident, doc_comment })
            })
            .collect::<syn::Result<Vec<_>>>()?;

        let doc_comment = attrs_to_doc_comment(attrs);

        Ok(Self {
            ident,
            variants,
            doc_comment,
        })
    }
}

fn attrs_to_doc_comment(attrs: Vec<Attribute>) -> String {
    attrs
        .into_iter()
        .filter_map(|attr| {
            if let syn::Meta::NameValue(MetaNameValue { path, value, .. }) = attr.meta
                && path.is_ident("doc")
                && let Expr::Lit(lit) = value
                && let Lit::Str(string) = lit.lit
            {
                Some(string.value().trim().to_owned())
            } else {
                None
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Produces the following function on said restriction:
/// - `variant_doc_comments`, returning each variant and it's doc comment.
/// - `container_doc_comment`, returning each variant and it's doc comment.
impl ToTokens for Restrictions {
    fn to_tokens(&self, tokens: &mut TokenStream2) {
        let Self {
            ident,
            variants,
            doc_comment, /* , doc_comments */
        } = self;
        let output = quote! {
            impl DocumentRestrictions for #ident {
                fn variant_doc_comments() -> Vec<(Self, String)> {
                    vec![#((#variants)),*]
                }

                fn container_doc_comment() -> String {
                    #doc_comment.to_owned()
                }
            }
        };

        tokens.extend(output);
    }
}

impl ToTokens for Restriction {
    fn to_tokens(&self, tokens: &mut TokenStream2) {
        let Self { ident, doc_comment } = self;

        // `clone` because `to_tokens` takes a reference to self.
        tokens.extend(quote!( (Self::#ident, #doc_comment.to_owned() ) ))
    }
}
