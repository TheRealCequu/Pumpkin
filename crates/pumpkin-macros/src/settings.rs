use proc_macro2::TokenStream;
use quote::{ToTokens, quote, quote_spanned};
use syn::meta::ParseNestedMeta;
use syn::spanned::Spanned;
use syn::{
    Attribute, Data, DeriveInput, Error, Expr, ExprLit, ExprRange, Field, Fields, Lit, LitStr,
    Meta, RangeLimits, Result, Token,
};

pub fn derive(input: &DeriveInput) -> Result<TokenStream> {
    let name = &input.ident;
    let (is_section, shape, checks) = match &input.data {
        Data::Struct(data) => {
            let Fields::Named(fields) = &data.fields else {
                return Err(Error::new_spanned(name, "Settings needs named fields"));
            };
            let container = Attributes::read(&input.attrs)?;
            let mut described = Vec::new();
            let mut checks = Vec::new();
            for field in &fields.named {
                let (field, check) = describe_field(field, &container)?;
                described.push(field);
                checks.push(check);
            }
            let shape = quote!(crate::settings::Shape::Section(
                ::std::vec![#(#described),*]
            ));
            (true, shape, checks)
        }
        Data::Enum(data) => {
            if let Some(variant) = data.variants.iter().find(|v| !v.fields.is_empty()) {
                return Err(Error::new_spanned(
                    variant,
                    "Settings can only describe variants without fields, write the impl by hand",
                ));
            }
            let docs = data
                .variants
                .iter()
                .map(|variant| description(&variant.attrs));
            (
                false,
                quote!(crate::settings::choice::<Self>(&[#(#docs),*])),
                Vec::new(),
            )
        }
        Data::Union(_) => return Err(Error::new_spanned(name, "a union is no setting")),
    };
    Ok(quote! {
        #[automatically_derived]
        #[allow(clippy::all, clippy::pedantic, clippy::nursery)]
        impl crate::settings::Describe for #name {
            const IS_SECTION: bool = #is_section;

            fn shape() -> crate::settings::Shape {
                #shape
            }
        }
        #(#checks)*
    })
}

/// Returns the description of the field, and a check that somebody has said when a change of it
/// takes effect.
fn describe_field(field: &Field, container: &Attributes) -> Result<(TokenStream, TokenStream)> {
    let ident = field
        .ident
        .as_ref()
        .ok_or_else(|| Error::new_spanned(field, "Settings needs named fields"))?;
    let own = Attributes::read(&field.attrs)?;
    let (mut aliases, flatten) = file_names(&field.attrs)?;
    let ty = &field.ty;
    let name = ident.to_string();
    aliases.retain(|alias| *alias != name);
    let description = description(&field.attrs);
    if description.is_empty() {
        return Err(Error::new_spanned(
            field,
            "a setting needs a doc comment, the owner of the server reads it",
        ));
    }

    let effect = own.effect.as_ref().or(container.effect.as_ref());
    let check = if own.effect.is_some() {
        let message = format!("the fields of `{name}` say themselves when they take effect");
        quote_spanned!(ty.span()=> !<#ty as crate::settings::Describe>::IS_SECTION, #message)
    } else if effect.is_none() {
        let message = format!(
            "say when a change of `{name}` takes effect: #[setting(live)], \
             #[setting(next = \"players who join from now on\")], #[setting(restart)] or \
             #[setting(new_world)]"
        );
        quote_spanned!(ty.span()=> <#ty as crate::settings::Describe>::IS_SECTION, #message)
    } else {
        quote!(true)
    };
    let effect = effect.map_or_else(
        || quote!(::core::option::Option::None),
        |effect| quote!(::core::option::Option::Some(crate::settings::Effect::#effect)),
    );
    let console = own.console || container.console;
    let secret = own.secret || container.secret;
    let multiline = own.multiline;
    let choices = &own.choices;
    let range = own.range()?;
    Ok((
        quote! {
            crate::settings::Field {
                name: #name,
                aliases: &[#(#aliases),*],
                description: #description,
                flatten: #flatten,
                effect: #effect,
                console: #console,
                secret: #secret,
                multiline: #multiline,
                range: #range,
                choices: &[#(#choices),*],
                shape: <#ty as crate::settings::Describe>::shape(),
            }
        },
        quote!(
            const _: () = ::core::assert!(#check);
        ),
    ))
}

/// What stands in `#[setting(...)]`.
#[derive(Default)]
struct Attributes {
    effect: Option<TokenStream>,
    console: bool,
    secret: bool,
    multiline: bool,
    range: Option<ExprRange>,
    choices: Vec<LitStr>,
}

impl Attributes {
    fn read(attributes: &[Attribute]) -> Result<Self> {
        let mut read = Self::default();
        for attribute in attributes {
            if !attribute.path().is_ident("setting") {
                continue;
            }
            attribute.parse_nested_meta(|meta| {
                let effect = if meta.path.is_ident("live") {
                    quote!(Now)
                } else if meta.path.is_ident("restart") {
                    quote!(Restart)
                } else if meta.path.is_ident("new_world") {
                    quote!(NewWorld)
                } else if meta.path.is_ident("next") {
                    let whom: LitStr = meta.value()?.parse()?;
                    quote!(Next(#whom))
                } else {
                    if meta.path.is_ident("console") {
                        read.console = true;
                    } else if meta.path.is_ident("secret") {
                        read.secret = true;
                    } else if meta.path.is_ident("multiline") {
                        read.multiline = true;
                    } else if meta.path.is_ident("range") {
                        read.range = Some(meta.value()?.parse()?);
                    } else if meta.path.is_ident("choices") {
                        let list: syn::ExprArray = meta.value()?.parse()?;
                        for choice in &list.elems {
                            read.choices.push(syn::parse2(choice.to_token_stream())?);
                        }
                    } else {
                        return Err(meta.error("unknown setting attribute"));
                    }
                    return Ok(());
                };
                if read.effect.replace(effect).is_some() {
                    return Err(meta.error("a setting takes effect in one way"));
                }
                Ok(())
            })?;
        }
        Ok(read)
    }

    fn range(&self) -> Result<TokenStream> {
        let Some(range) = &self.range else {
            return Ok(quote!(::core::option::Option::None));
        };
        if range.end.is_some() && matches!(range.limits, RangeLimits::HalfOpen(_)) {
            return Err(Error::new_spanned(
                range,
                "write `..=`, the end is allowed too",
            ));
        }
        let start = range.start.as_ref().map_or_else(
            || quote!(f64::NEG_INFINITY),
            |start| quote!((#start) as f64),
        );
        let end = range
            .end
            .as_ref()
            .map_or_else(|| quote!(f64::INFINITY), |end| quote!((#end) as f64));
        Ok(quote!(::core::option::Option::Some((#start, #end))))
    }
}

/// The other names the file may use for a field, and whether its fields stand beside it.
fn file_names(attributes: &[Attribute]) -> Result<(Vec<String>, bool)> {
    let mut aliases = Vec::new();
    let mut flatten = false;
    for attribute in attributes {
        if !attribute.path().is_ident("serde") && !attribute.path().is_ident("toml") {
            continue;
        }
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("flatten") {
                flatten = true;
            } else if meta.path.is_ident("alias") {
                let alias = meta.value()?.parse::<LitStr>()?.value();
                if !aliases.contains(&alias) {
                    aliases.push(alias);
                }
            } else if meta.path.is_ident("rename") || meta.path.is_ident("skip") {
                return Err(meta.error("Settings uses the name of the field"));
            } else {
                skip_value(&meta)?;
            }
            Ok(())
        })?;
    }
    Ok((aliases, flatten))
}

fn skip_value(meta: &ParseNestedMeta<'_>) -> Result<()> {
    if meta.input.peek(Token![=]) {
        meta.value()?.parse::<Expr>()?;
    }
    Ok(())
}

/// The doc comment as plain text, without the examples in it.
fn description(attributes: &[Attribute]) -> String {
    let mut text = String::new();
    for attribute in attributes {
        let Meta::NameValue(doc) = &attribute.meta else {
            continue;
        };
        let Expr::Lit(ExprLit {
            lit: Lit::Str(line),
            ..
        }) = &doc.value
        else {
            continue;
        };
        if !doc.path.is_ident("doc") {
            continue;
        }
        let line = line.value().replace('`', "");
        let line = line.trim();
        if line.starts_with("Example:") {
            break;
        }
        if line.is_empty() || line.starts_with("- ") {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
        } else if !text.is_empty() && !text.ends_with('\n') {
            text.push(' ');
        }
        text.push_str(line);
    }
    text.trim_end().to_string()
}
