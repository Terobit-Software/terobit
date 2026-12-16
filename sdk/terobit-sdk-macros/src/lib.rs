//! Format documentation:
//!
//! # Root definitions:
//!
//! ## ABI Version: `abiv <version_number>` (required)
//! - Has one value after it, the version of ABI that this module or sdk uses.
//! - Currently only is `1`.
//!
//! Example:
//! ```ignore
//! abiv 1
//! ```
//!
//! ## System Definition: `system <system_id>` (required)
//! - The name of th system, only one unbroken string of characters.
//! - Must be at least 1 character, but not more than 64.
//!
//! Example:
//! ```ignore
//! abiv 1
//! system move_cubes
//! ```
//!
//! ## Query Definition: `query <query_id> ...[contents]... endquery`
//! - A query that this system requests.
//! - Starts with `query <query_id>` and ends with `endquery`.
//! - An integer between 0 and 15, inclusive.
//!    * If you need more than 16 queries, please revise your queries and
//!      markers to be more precise.
//! - `[contents]` includes any query parameters.
//! - `endquery` marks the end of the query definition.
//!
//! Example:
//! ```ignore
//! abiv 1
//! system move_cubes
//! query 0
//!     [contents]
//! endquery
//! ```
//!
//! ## Component Defintion: `component <Name> <size> <alignment>`
//! - `<Name>` is the identifier of the component, starting with an uppercase
//!   letter.
//! - `<size>` is the length of the component in bytes.
//! - `<alignment>` is the size of the alignment in bytes.
//! - Only custom components are defined here, builtin components are known and
//!   are not defined.
//!
//! Example:
//! ```ignore
//! abiv 1
//! system move_cubes
//! component Health 4 4
//! query 0
//!     [contents]
//! endquery
//! ```
//!
//! ## Entity Ref: `entity`
//! - Placed inside of a query definition.
//! - Take no arguments.
//! - Host discards, this is for SDK side only, since Entity IDs are already
//!   filled by the host.
//!
//! Example:
//! ```ignore
//! abiv 1
//! system move_cubes
//! component Health 4 4
//! query 0
//!     entity
//!     ...[contents]
//! endquery
//! ```
//!
//! ## Query Parameter: `<read|write> <builtin|custom> <Name>`
//! - `<read|write>` is what access this query requests, either immutable
//!   (`read`) or mutable (`write`) access.
//! - `<builtin|custom>` defines whether the component is from the host
//!   (`builtin`) or defined by the guest (`custom`).
//! - `<Name>` is the identifier of the component, starting with an uppercase
//!   letter.
//!
//! Example:
//! ```ignore
//! abiv 1
//! system move_cubes
//! component Health 4 4
//! query 0
//!     entity
//!     write builtin Transform
//!     read custom Health
//!     ...[contents]
//! endquery
//! ```
//!
//! ## Query Filters: `<with|without|changed> <builtin|custom> <Name>`
//! - `<with|without|changed>` is the filter, with their names denoting what
//!   they do. For example, `with builtin Transform` only checks if a component
//!   has it, but does not get read or write access.
//! - `<builtin|custom>` defines whether the component is from the host
//!   (`builtin`) or defined by the guest (`custom`).
//! - `<Name>` is the identifier of the component, starting with an uppercase
//!   letter.
//!
//! Example:
//! ```ignore
//! abiv 1
//! system move_cubes
//! component Health 4 4
//! query 0
//!     entity
//!     write builtin Transform
//!     read custom Health
//!     with builtin Parent
//! endquery
//! ```
//!
//! ## Resources: `res <builtin|custom> <Name>`
//! - Adds a request for a resource (`<Name>`).
//! - `<builtin|custom>` defines whether the resource is host-defined
//!   (`builtin`) or guest-defined (`custom`).
//!
//! Example:
//! ```ignore
//! abiv 1
//! system move_cubes
//! component Health 4 4
//! query 0
//!     entity
//!     write builtin Transform
//!     read custom Health
//!     with builtin Parent
//! endquery
//! res builtin Time
//! ```
//!
//! ## Commands: `commands`
//! - Opts-in to commands for this system.
//! - Takes no arguments and is not required.
//!
//! Example:
//! ```ignore
//! abiv 1
//! system move_cubes
//! component Health 4 4
//! query 0
//!     entity
//!     write builtin Transform
//!     read custom Health
//!     with builtin Parent
//! endquery
//! res builtin Time
//! commands
//! ```
//!
//! ## Message Reader/Writer: `<msgr|msgw> <builtin|custom> <ChannelName/EventName> <msgr_id>`
//! - Adds access to a message reader or writer for events.
//! - `msgr_id` is a u8 integer for ONLY `msgr`.
//! - `<ChannelName/EventName>` is the name of the channel or event that this
//!   reader or writer subscribes to.
//!
//! Example:
//! ```ignore
//! abiv 1
//! system move_cubes
//! component Health 4 4
//! query 0
//!     entity
//!     write builtin Transform
//!     read custom Health
//!     with builtin Parent
//! endquery
//! res builtin Time
//! commands
//! msgr builtin PhysicsCollide 0
//! ```
//!
//! ## Event: `event <Name> <size> <alignment>`
//! - `<Name>` is the identifier of the event, starting with an uppercase
//!   letter.
//! - `<size>` is the length of the event in bytes.
//! - `<alignment>` is the size of the event in bytes.
//! - Only custom event are defined here, builtin events are known and are not
//!   defined.
//!
//! Example:
//! ```ignore
//! abiv 1
//! system move_cubes
//! component Health 4 4
//! event PlayerHit 4 4
//! query 0
//!     entity
//!     write builtin Transform
//!     read custom Health
//!     with builtin Parent
//! endquery
//! res builtin Time
//! commands
//! msgr builtin PhysicsCollide 0
//! msgw custom PlayerHit 0
//! ```

use proc_macro::TokenStream;
use proc_macro2::{Literal, Span, TokenTree};
use quote::{quote, ToTokens};
use syn::{
    parse_macro_input, token::Mut, DeriveInput, Ident, ItemFn, LitStr, PatType, Token, Type,
    TypePath,
};

/// System macro
#[proc_macro_attribute]
pub fn system(attr: TokenStream, item: TokenStream) -> TokenStream {
    // 1. Parse the attribute arguments (expects a string literal, e.g.,
    //    #[trace("API")])
    // let tag = parse_macro_input!(attr as LitStr);

    // 2. Parse the attached function
    let input_fn = parse_macro_input!(item as ItemFn);
    let fn_sig = &input_fn.sig;
    let fn_name = &fn_sig.ident;

    let meta_const_ident =
        quote::format_ident!("__SYSTEM_{}_META_CONST", fn_name.to_string().to_uppercase());
    let meta_fn_ident =
        quote::format_ident!("__system_{}_meta", fn_name.to_string().to_lowercase());
    let entry_fn_ident =
        quote::format_ident!("__system_{}_entry", fn_name.to_string().to_lowercase());
    let meta = match generate_meta(&input_fn) {
        Ok(v) => v,
        Err(e) => return e.to_compile_error().into(),
    };

    // 3. Generate the replacement function
    quote! {
        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        #[doc(hidden)]
        #[cfg(target_arch = "wasm32")]
        pub static #meta_const_ident: &'static str = #meta;

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        #[doc(hidden)]
        #[cfg(target_arch = "wasm32")]
        pub extern "C" fn #meta_fn_ident() -> u64 {
            (#meta_const_ident.as_ptr() as u64) << 32 | (#meta_const_ident.len() as u64)
        }

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        #[doc(hidden)]
        #[cfg(target_arch = "wasm32")]
        pub extern "C" fn #entry_fn_ident() {
            #fn_name()
        }

        #[allow(unused)]
        #input_fn
    }
    .into()
}

/// Returns the content to be added to the query, and any custom component
/// definitions.
/// (Content, CustomComps)
fn generate_query_meta(
    t: &syn::Type,
    arg: &syn::FnArg,
) -> Result<(String, Vec<String>), syn::Error> {
    let mut custom_comps: Vec<String> = Vec::new();
    match t {
        Type::Reference(v) => {
            let mut row = String::new();

            row += match v.mutability {
                Some(_) => "write",
                _ => "read"
            };
            row += " ";

            row += &match &*v.elem {
                syn::Type::Path(path) => {
                    let seg = match path.path.segments.last() {
                        Some(seg) => seg,
                        None => {
                            return Err(syn::Error::new_spanned(
                                &arg,
                                "error while parsing generic, unknown",
                            ))
                        }
                    };

                    let name = seg.ident.to_string();

                    let comp_type = if terobit_abi::components::builtin::BUILTIN_COMPONENTS.contains(&name.as_str()) {
                        "builtin"
                    } else {
                        "custom"
                    };

                    if comp_type == "custom" {
                        let mut comp_row = String::new();

                        comp_row += "component ";
                        comp_row += &format!("{} ", name);
                        comp_row += "0";

                        custom_comps.push(comp_row);
                    }

                    format!("{} {}", comp_type, name)
                },
                _ => return Err(syn::Error::new_spanned(
                    &arg,
                    "generic is not defined",
                ))
            };

            return Ok((format!("{}\n", row), custom_comps));
        }
        Type::Tuple(v) => {
            let mut content = String::new();

            for element in &v.elems {
                let mut data = generate_query_meta(element, arg)?;

                content += &data.0;
                custom_comps.append(&mut data.1);
            }

            return Ok((content, custom_comps));
        }
        _ => return Err(syn::Error::new_spanned(
            &arg,
            "unexpected generic in `Query<...>`, please remove and change it to a `&T` or `&mut T` or a `(&A, &mut B, ...)`",
        ))
    }
}

/// Builds the metadata for the `#[system]` and returns it as a token stream.
fn generate_meta(input_fn: &ItemFn) -> syn::Result<proc_macro2::TokenStream> {
    let args = &input_fn.sig.inputs;
    let name = &input_fn.sig.ident;

    let mut content = String::new();
    let mut query_count = 0;

    content += "abiv 1\n";

    let sysname = name.to_string();
    if sysname.len() > 64 {
        return Err(syn::Error::new_spanned(
            &name,
            format!("error while parsing system name, is too long; expected `64` characters or less, found `{}` characters", sysname.len()),
        ));
    }
    content += &format!("system {}\n", sysname);

    // prepare yourself, FOR NEVER DEBUGGING THIS EVER AGAIN
    // this code is disgusting, if it works please dont touch it

    for argument in args {
        match argument {
            syn::FnArg::Typed(v) => match &*v.ty {
                syn::Type::Path(path) => {
                    let segment = match path.path.segments.last() {
                        Some(seg) => seg,
                        None => {
                            return Err(syn::Error::new_spanned(
                                &argument,
                                "error while parsing argument, unknown",
                            ))
                        }
                    };

                    match segment.ident.to_string().as_str() {
                        "Query" => {
                            if query_count == 16 {
                                return Err(syn::Error::new_spanned(
                                    &argument,
                                    &format!(
                                        "too many queries, expected 16 or less, found {}",
                                        query_count + 1
                                    ),
                                ));
                            }

                            content += &format!("query {}\n", query_count);
                            query_count += 1;
                            let mut custom_comps: Vec<String> = Vec::new();

                            match &segment.arguments {
                                syn::PathArguments::AngleBracketed(generics) => {
                                    match generics.args.first() {
                                        Some(syn::GenericArgument::Type(inner)) => {
                                            let mut data = generate_query_meta(inner, argument)?;

                                            content += &data.0;
                                            custom_comps.append(&mut data.1);
                                        }
                                        _ => {
                                            return Err(syn::Error::new_spanned(
                                                &argument,
                                                "unexpected generic in `Query<...>`, please remove and change it to a `&T` or `&mut T`",
                                            ))
                                        }
                                    }
                                }
                                _ => {
                                    return Err(syn::Error::new_spanned(
                                        &argument,
                                        "there is a non-generic argument found in the query, please make it generic `Query<...>`",
                                    ))
                                }
                            };

                            content += "endquery\n";
                            for c in custom_comps.drain(..) {
                                content += &c;
                            }
                        }
                        "Res" => {
                            todo!("Res needs implementation")
                        }
                        "Commands" => {
                            todo!("Cmds needs implementation")
                        }
                        "MessageWriter" => {
                            todo!("Msgw needs implementation")
                        }
                        "MessageReader" => {
                            todo!("Msgr needs implementation")
                        }
                        _ => {
                            return Err(syn::Error::new_spanned(
                                &argument,
                                "system parameters can only contain `Query<...>`, `Res<...>`, `Commands`, `MessageWriter`, or a `MessageReader`.",
                            ))
                        }
                    }
                }
                _ => {
                    todo!("not path")
                }
            },
            _ => {
                return Err(syn::Error::new_spanned(
                    &argument,
                    "a non-typed argument was found, likely `&self` or `&mut self`. try removing?",
                ))
            }
        }
    }

    syn::Result::Ok(TokenTree::Literal(Literal::string(&content)).into())
}

/// Implements `Component` for a struct, using its identifier as the ABI name.
#[proc_macro_derive(Component)]
pub fn derive_component(item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as DeriveInput);

    // The type being derived on, e.g. `Health`.
    let ident = &input.ident;

    let name = LitStr::new(&ident.to_string(), proc_macro2::Span::call_site());

    if terobit_abi::components::builtin::BUILTIN_COMPONENTS.contains(&ident.to_string().as_str()) {
        return syn::Error::new_spanned(
            &ident,
            &format!("`{ident}` is reserved for a builtin component; rename this component"),
        )
        .to_compile_error()
        .into();
    }

    quote! {
        impl ::terobit_sdk::ecs::Component for #ident {
            fn name() -> &'static str {
                #name
            }
        }
    }
    .into()
}

#[cfg(test)]
mod tests {
    use syn::parse_quote;

    use super::*;

    /// Runs `generate_meta` and returns the metadata text it produced.
    fn meta(input_fn: &ItemFn) -> String {
        let tokens = match generate_meta(input_fn) {
            Ok(tokens) => tokens,
            Err(e) => panic!("generate_meta failed: {e}"),
        };
        match syn::parse2::<LitStr>(tokens.clone()) {
            Ok(lit) => lit.value(),
            Err(e) => panic!("expected a string literal, got `{tokens}`: {e}"),
        }
    }

    /// Non-empty lines with surrounding whitespace removed, so indentation
    /// inside `query` blocks doesn't matter.
    fn lines(meta: &str) -> Vec<&str> {
        meta.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect()
    }

    /// Parses a function from source, for signatures built at runtime.
    fn parse_fn(src: &str) -> ItemFn {
        match syn::parse_str(src) {
            Ok(f) => f,
            Err(e) => panic!("test source didn't parse: {e}\n{src}"),
        }
    }

    /// Asserts a `<read|write> <builtin|custom> <Name>` line, without
    /// deciding builtin vs custom.
    fn assert_param(line: &str, access: &str, name: &str) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(parts.len(), 3, "malformed parameter line `{line}`");
        assert_eq!(parts.first(), Some(&access), "wrong access in `{line}`");
        assert!(
            matches!(parts.get(1), Some(&"builtin" | &"custom")),
            "expected builtin or custom in `{line}`"
        );
        assert_eq!(parts.get(2), Some(&name), "wrong name in `{line}`");
    }

    #[test]
    fn no_params_is_just_header() {
        let f: ItemFn = parse_quote! { fn example() {} };
        assert_eq!(lines(&meta(&f)), vec!["abiv 1", "system example"]);
    }

    #[test]
    fn abiv_is_first_line() {
        let f: ItemFn = parse_quote! { fn example(q: Query<&Transform>) {} };
        assert_eq!(lines(&meta(&f)).first(), Some(&"abiv 1"));
    }

    #[test]
    fn system_line_uses_fn_name() {
        let f: ItemFn = parse_quote! { fn move_cubes() {} };
        assert_eq!(lines(&meta(&f)).get(1), Some(&"system move_cubes"));
    }

    #[test]
    fn shared_ref_query_is_read() {
        let f: ItemFn = parse_quote! { fn example(q: Query<&Transform>) {} };
        let meta = meta(&f);
        let l = lines(&meta);
        assert_eq!(l.len(), 5, "unexpected meta:\n{meta}");
        assert_eq!(l.get(2), Some(&"query 0"));
        assert_param(l.get(3).copied().unwrap_or_default(), "read", "Transform");
        assert_eq!(l.get(4), Some(&"endquery"));
    }

    #[test]
    fn mut_ref_query_is_write() {
        let f: ItemFn = parse_quote! { fn example(q: Query<&mut Health>) {} };
        let meta = meta(&f);
        let l = lines(&meta);
        assert_eq!(l.len(), 5, "unexpected meta:\n{meta}");
        assert_param(l.get(3).copied().unwrap_or_default(), "write", "Health");
    }

    #[test]
    fn tuple_query_keeps_order_and_access() {
        let f: ItemFn = parse_quote! {
            fn example(q: Query<(&mut Transform, &Health, &mut Mana)>) {}
        };
        let meta = meta(&f);
        let l = lines(&meta);
        assert_eq!(l.len(), 7, "unexpected meta:\n{meta}");
        assert_eq!(l.get(2), Some(&"query 0"));
        assert_param(l.get(3).copied().unwrap_or_default(), "write", "Transform");
        assert_param(l.get(4).copied().unwrap_or_default(), "read", "Health");
        assert_param(l.get(5).copied().unwrap_or_default(), "write", "Mana");
        assert_eq!(l.get(6), Some(&"endquery"));
    }

    #[test]
    fn queries_are_numbered_in_order() {
        let f: ItemFn = parse_quote! {
            fn example(a: Query<&Transform>, b: Query<&mut Health>) {}
        };
        let meta = meta(&f);
        let l = lines(&meta);
        assert_eq!(l.len(), 8, "unexpected meta:\n{meta}");
        assert_eq!(l.get(2), Some(&"query 0"));
        assert_param(l.get(3).copied().unwrap_or_default(), "read", "Transform");
        assert_eq!(l.get(4), Some(&"endquery"));
        assert_eq!(l.get(5), Some(&"query 1"));
        assert_param(l.get(6).copied().unwrap_or_default(), "write", "Health");
        assert_eq!(l.get(7), Some(&"endquery"));
    }

    #[test]
    fn sixteen_queries_are_allowed() {
        let params: Vec<String> = (0..16)
            .map(|i| format!("q{i}: Query<&Transform>"))
            .collect();
        let f = parse_fn(&format!("fn example({}) {{}}", params.join(", ")));
        let meta = meta(&f);
        assert!(
            lines(&meta).contains(&"query 15"),
            "unexpected meta:\n{meta}"
        );
    }

    #[test]
    fn seventeen_queries_is_an_error() {
        let params: Vec<String> = (0..17)
            .map(|i| format!("q{i}: Query<&Transform>"))
            .collect();
        let f = parse_fn(&format!("fn example({}) {{}}", params.join(", ")));
        assert!(generate_meta(&f).is_err());
    }

    #[test]
    fn unsupported_param_is_an_error_not_a_panic() {
        let f: ItemFn = parse_quote! { fn example(x: u32) {} };
        assert!(generate_meta(&f).is_err());
    }

    #[test]
    fn non_query_generic_is_an_error() {
        let f: ItemFn = parse_quote! { fn example(x: Vec<&Transform>) {} };
        assert!(generate_meta(&f).is_err());
    }

    #[test]
    fn system_name_of_64_chars_is_allowed() {
        let f = parse_fn(&format!("fn {}() {{}}", "a".repeat(64)));
        assert!(generate_meta(&f).is_ok());
    }

    #[test]
    fn system_name_over_64_chars_is_an_error() {
        let f = parse_fn(&format!("fn {}() {{}}", "a".repeat(65)));
        assert!(generate_meta(&f).is_err());
    }
}
