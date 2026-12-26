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
//! ## Message Reader/Writer: `<msgr|msgw> <builtin|custom> <ChannelName/EventName> <msgr_id|msgw_id>`
//! - Adds access to a message reader or writer for events.
//! - `<msgr_id|msgw_id>` is the u8 id of the reader or writer.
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

use std::collections::HashSet;

use proc_macro::TokenStream;
use proc_macro2::{Literal, TokenTree};
use quote::quote;
use syn::{parse_macro_input, DeriveInput, ItemFn, LitStr, Type};
use terobit_abi::exports;

/// System macro
#[proc_macro_attribute]
pub fn system(_attr: TokenStream, item: TokenStream) -> TokenStream {
    // 1. Parse the attribute arguments (expects a string literal, e.g.,
    //    #[trace("API")])
    // let tag = parse_macro_input!(attr as LitStr);

    // 2. Parse the attached function
    let input_fn = parse_macro_input!(item as ItemFn);
    let fn_sig = &input_fn.sig;
    let fn_name = &fn_sig.ident;

    let upper_name = fn_name.to_string().to_uppercase();
    let lower_name = fn_name.to_string().to_lowercase();
    let meta_const_ident = quote::format_ident!(
        "{}{}{}",
        exports::SYSTEM_META_STATIC_PREFIX,
        upper_name,
        exports::SYSTEM_META_STATIC_SUFFIX
    );
    let meta_fn_ident = quote::format_ident!(
        "{}{}{}",
        exports::SYSTEM_FN_PREFIX,
        lower_name,
        exports::SYSTEM_META_FN_SUFFIX
    );
    let entry_fn_ident = quote::format_ident!(
        "{}{}{}",
        exports::SYSTEM_FN_PREFIX,
        lower_name,
        exports::SYSTEM_ENTRY_FN_SUFFIX
    );
    let (fmt, types) = match generate_meta(&input_fn) {
        Ok(v) => v,
        Err(e) => return e.to_compile_error().into(),
    };
    let args: Vec<proc_macro2::TokenStream> = types
        .iter()
        .flat_map(|v| {
            vec![
                quote! {
                    ::core::mem::size_of::<#v>()
                },
                quote! {
                    ::core::mem::align_of::<#v>()
                },
            ]
        })
        .collect();

    // 3. Generate the replacement function
    quote! {
        // Defined on every target so the copied component types type-check (and
        // stay active in rust-analyzer) on the host; only wasm exports it.
        #[allow(unsafe_code, dead_code)]
        #[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
        #[doc(hidden)]
        pub static #meta_const_ident: &'static str = ::terobit_sdk::const_format::formatcp!(#fmt, #(#args),*);

        #[allow(unsafe_code, dead_code)]
        #[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
        #[doc(hidden)]
        pub extern "C" fn #meta_fn_ident() -> u64 {
            (#meta_const_ident.as_ptr() as u64) << 32 | (#meta_const_ident.len() as u64)
        }

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        #[doc(hidden)]
        //#[cfg(target_arch = "wasm32")]
        pub extern "C" fn #entry_fn_ident() {
            //#fn_name()
        }

        #[allow(unused)]
        #input_fn
    }.into()
}

/// Returns the content to be added to the query, and any custom component
/// definitions.
/// (`Content`, `CustomComps`, `CustomTypes`)
fn generate_query_meta(
    t: &syn::Type,
    arg: &syn::FnArg,
) -> Result<(String, Vec<String>, Vec<syn::Type>), syn::Error> {
    let mut custom_comps: Vec<String> = Vec::new();
    let mut custom_types: Vec<syn::Type> = Vec::new();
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
                                arg,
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
                        comp_row += &format!("{name} {{}} {{}}\n");

                        custom_types.push(*v.elem.clone());
                        custom_comps.push(comp_row);
                    }

                    format!("{comp_type} {name}")
                },
                _ => return Err(syn::Error::new_spanned(
                    arg,
                    "generic is not defined",
                ))
            };

            Ok((format!("{row}\n"), custom_comps, custom_types))
        }
        Type::Tuple(v) => {
            let mut content = String::new();

            for element in &v.elems {
                let mut data = generate_query_meta(element, arg)?;

                content += &data.0;
                custom_comps.append(&mut data.1);
                custom_types.append(&mut data.2);
            }

            Ok((content, custom_comps, custom_types))
        }
        _ => Err(syn::Error::new_spanned(
            arg,
            "unexpected generic in `Query<...>`, please remove and change it to a `&T` or `&mut T` or a `(&A, &mut B, ...)`",
        ))
    }
}

/// Builds the metadata for the `#[system]` and returns it as a token stream.
fn generate_meta(input_fn: &ItemFn) -> syn::Result<(proc_macro2::TokenStream, Vec<syn::Type>)> {
    let args = &input_fn.sig.inputs;
    let name = &input_fn.sig.ident;

    let mut content = String::new();
    let mut query_count = 0;
    let mut custom_types: Vec<syn::Type> = Vec::new();

    content += "abiv 1\n";

    let sysname = name.to_string();
    if sysname.len() > 64 {
        return Err(syn::Error::new_spanned(
            name,
            format!("error while parsing system name, is too long; expected `64` characters or less, found `{}` characters", sysname.len()),
        ));
    }
    content += &format!("system {sysname}\n");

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
                                argument,
                                "error while parsing argument, unknown",
                            ))
                        }
                    };

                    match segment.ident.to_string().as_str() {
                        "Query" => {
                            if query_count == 16 {
                                return Err(syn::Error::new_spanned(
                                    argument,
                                    format!(
                                        "too many queries, expected 16 or less, found {}",
                                        query_count + 1
                                    ),
                                ));
                            }

                            content += &format!("query {query_count}\n");
                            query_count += 1;
                            let mut custom_comps: Vec<String> = Vec::new();

                            match &segment.arguments {
                                syn::PathArguments::AngleBracketed(generics) => {
                                    match generics.args.first() {
                                        Some(syn::GenericArgument::Type(inner)) => {
                                            let mut data = generate_query_meta(inner, argument)?;

                                            content += &data.0;
                                            custom_comps.append(&mut data.1);
                                            custom_types.append(&mut data.2);
                                        }
                                        _ => {
                                            return Err(syn::Error::new_spanned(
                                                argument,
                                                "unexpected generic in `Query<...>`, please remove and change it to a `&T` or `&mut T`",
                                            ))
                                        }
                                    }
                                }
                                _ => {
                                    return Err(syn::Error::new_spanned(
                                        argument,
                                        "there is a non-generic argument found in the query, please make it generic `Query<...>`",
                                    ))
                                }
                            }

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
                                argument,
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
                    argument,
                    "a non-typed argument was found, likely `&self` or `&mut self`. try removing?",
                ))
            }
        }
    }

    // Define each component once. The Nth `component` line gets its size and
    // alignment from the Nth custom type, so both must be removed together.
    // Components are compared by name only, so `a::Health` and `b::Health` count
    // as the same one.
    let mut seen: HashSet<&str> = HashSet::new();
    let mut lines = content.split('\n').collect::<Vec<&str>>();
    let mut component_idx = 0;
    let mut custom_types_to_remove: Vec<usize> = Vec::new();
    lines.retain(|v| {
        if v.starts_with("component") {
            let idx = component_idx;
            component_idx += 1;
            if seen.insert(v) {
                return true;
            }
            custom_types_to_remove.push(idx);
            return false;
        }
        true
    });
    content = lines.join("\n");
    // Each removal shifts the later types down by one.
    for (removed, idx) in custom_types_to_remove.into_iter().enumerate() {
        custom_types.remove(idx - removed);
    }

    syn::Result::Ok((
        TokenTree::Literal(Literal::string(&content)).into(),
        custom_types,
    ))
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
            ident,
            format!("`{ident}` is reserved for a builtin component; rename this component"),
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

    /// What `generate_meta` produced, in a form that's easy to assert on.
    struct Meta {
        /// The `formatcp!` format string, with `{}` for each size/alignment.
        fmt: String,
        /// The custom component types, as token text (e.g. `Health`).
        types: Vec<String>,
    }

    /// Runs `generate_meta` and unpacks its output.
    fn meta(input_fn: &ItemFn) -> Meta {
        let (tokens, types) = match generate_meta(input_fn) {
            Ok(out) => out,
            Err(e) => panic!("generate_meta failed: {e}"),
        };
        let fmt = match syn::parse2::<LitStr>(tokens.clone()) {
            Ok(lit) => lit.value(),
            Err(e) => panic!("expected the format string as a literal, got `{tokens}`: {e}"),
        };
        let types = types.iter().map(|t| quote!(#t).to_string()).collect();
        Meta { fmt, types }
    }

    /// Non-empty, trimmed lines that aren't `component` definitions, so the
    /// header and query blocks can be checked without caring where the
    /// `component` lines are placed.
    fn query_lines(fmt: &str) -> Vec<&str> {
        fmt.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("component "))
            .collect()
    }

    /// The trimmed `component` definition lines, in order.
    fn component_lines(fmt: &str) -> Vec<&str> {
        fmt.lines()
            .map(str::trim)
            .filter(|l| l.starts_with("component "))
            .collect()
    }

    /// Parses a function from source, for signatures built at runtime.
    fn parse_fn(src: &str) -> ItemFn {
        match syn::parse_str(src) {
            Ok(f) => f,
            Err(e) => panic!("test source didn't parse: {e}\n{src}"),
        }
    }

    /// Asserts that line `index` is exactly `<access> <kind> <name>`.
    fn assert_param(lines: &[&str], index: usize, access: &str, kind: &str, name: &str) {
        let expected = format!("{access} {kind} {name}");
        assert_eq!(
            lines.get(index).copied(),
            Some(expected.as_str()),
            "wrong parameter line {index} in {lines:#?}"
        );
    }

    // Header

    #[test]
    fn no_params_is_just_header() {
        let f: ItemFn = parse_quote! { fn example() {} };
        let m = meta(&f);
        assert_eq!(query_lines(&m.fmt), vec!["abiv 1", "system example"]);
        assert!(m.types.is_empty());
    }

    #[test]
    fn abiv_is_first_line() {
        let f: ItemFn = parse_quote! { fn example(q: Query<&mut Health>) {} };
        let m = meta(&f);
        assert_eq!(m.fmt.lines().next(), Some("abiv 1"));
    }

    #[test]
    fn system_line_uses_fn_name() {
        let f: ItemFn = parse_quote! { fn move_cubes() {} };
        let m = meta(&f);
        assert_eq!(query_lines(&m.fmt).get(1), Some(&"system move_cubes"));
    }

    // Query blocks

    #[test]
    fn builtin_read_has_no_component_definition() {
        let f: ItemFn = parse_quote! { fn example(q: Query<&Transform>) {} };
        let m = meta(&f);
        let l = query_lines(&m.fmt);
        assert_eq!(l.len(), 5, "unexpected meta:\n{}", m.fmt);
        assert_eq!(l.get(2), Some(&"query 0"));
        assert_param(&l, 3, "read", "builtin", "Transform");
        assert_eq!(l.get(4), Some(&"endquery"));
        assert!(component_lines(&m.fmt).is_empty());
        assert!(m.types.is_empty());
    }

    #[test]
    fn custom_write_is_defined_as_component() {
        let f: ItemFn = parse_quote! { fn example(q: Query<&mut Health>) {} };
        let m = meta(&f);
        let l = query_lines(&m.fmt);
        assert_eq!(l.len(), 5, "unexpected meta:\n{}", m.fmt);
        assert_param(&l, 3, "write", "custom", "Health");
        assert_eq!(component_lines(&m.fmt), vec!["component Health {} {}"]);
        assert_eq!(m.types, vec!["Health"]);
    }

    #[test]
    fn tuple_query_keeps_order_and_access() {
        let f: ItemFn = parse_quote! {
            fn example(q: Query<(&mut Transform, &Health, &mut Mana)>) {}
        };
        let m = meta(&f);
        let l = query_lines(&m.fmt);
        assert_eq!(l.len(), 7, "unexpected meta:\n{}", m.fmt);
        assert_eq!(l.get(2), Some(&"query 0"));
        assert_param(&l, 3, "write", "builtin", "Transform");
        assert_param(&l, 4, "read", "custom", "Health");
        assert_param(&l, 5, "write", "custom", "Mana");
        assert_eq!(l.get(6), Some(&"endquery"));
    }

    #[test]
    fn queries_are_numbered_in_order() {
        let f: ItemFn = parse_quote! {
            fn example(a: Query<&Transform>, b: Query<&mut Health>) {}
        };
        let m = meta(&f);
        let l = query_lines(&m.fmt);
        assert_eq!(l.len(), 8, "unexpected meta:\n{}", m.fmt);
        assert_eq!(l.get(2), Some(&"query 0"));
        assert_param(&l, 3, "read", "builtin", "Transform");
        assert_eq!(l.get(4), Some(&"endquery"));
        assert_eq!(l.get(5), Some(&"query 1"));
        assert_param(&l, 6, "write", "custom", "Health");
        assert_eq!(l.get(7), Some(&"endquery"));
    }

    // Custom component types (these feed size_of/align_of in formatcp!)

    #[test]
    fn custom_types_are_the_component_not_the_reference() {
        let f: ItemFn = parse_quote! { fn example(q: Query<(&Health, &mut Mana)>) {} };
        let m = meta(&f);
        assert_eq!(m.types, vec!["Health", "Mana"]);
    }

    #[test]
    fn tuple_custom_types_are_returned() {
        let f: ItemFn = parse_quote! {
            fn example(q: Query<(&Transform, &mut Health)>) {}
        };
        let m = meta(&f);
        assert_eq!(component_lines(&m.fmt), vec!["component Health {} {}"]);
        assert_eq!(m.types, vec!["Health"]);
    }

    #[test]
    fn one_type_per_component_line_in_the_same_order() {
        let f: ItemFn = parse_quote! {
            fn example(a: Query<(&Health, &Transform)>, b: Query<&mut Mana>) {}
        };
        let m = meta(&f);
        let names: Vec<&str> = component_lines(&m.fmt)
            .iter()
            .filter_map(|l| l.split_whitespace().nth(1))
            .collect();
        assert_eq!(names, m.types, "unexpected meta:\n{}", m.fmt);
    }

    #[test]
    fn two_placeholders_per_custom_type() {
        let f: ItemFn = parse_quote! {
            fn example(a: Query<(&Transform, &mut Health)>, b: Query<(&Mana, &Name)>) {}
        };
        let m = meta(&f);
        assert_eq!(
            m.fmt.matches("{}").count(),
            m.types.len() * 2,
            "format string and type list disagree:\n{}\ntypes: {:?}",
            m.fmt,
            m.types
        );
    }

    #[test]
    fn path_type_keeps_path_but_uses_last_segment_as_name() {
        let f: ItemFn = parse_quote! { fn example(q: Query<&mut components::Health>) {} };
        let m = meta(&f);
        assert_param(&query_lines(&m.fmt), 3, "write", "custom", "Health");
        assert_eq!(component_lines(&m.fmt), vec!["component Health {} {}"]);
        assert_eq!(m.types, vec!["components :: Health"]);
    }

    // Limits and errors

    #[test]
    fn sixteen_queries_are_allowed() {
        let params: Vec<String> = (0..16)
            .map(|i| format!("q{i}: Query<&Transform>"))
            .collect();
        let f = parse_fn(&format!("fn example({}) {{}}", params.join(", ")));
        let m = meta(&f);
        assert!(
            query_lines(&m.fmt).contains(&"query 15"),
            "unexpected meta:\n{}",
            m.fmt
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

    // Query shapes

    #[test]
    fn nested_tuples_flatten_in_order() {
        let f: ItemFn = parse_quote! {
            fn example(q: Query<((&Transform, &mut Health), &Mana)>) {}
        };
        let m = meta(&f);
        let l = query_lines(&m.fmt);
        assert_param(&l, 3, "read", "builtin", "Transform");
        assert_param(&l, 4, "write", "custom", "Health");
        assert_param(&l, 5, "read", "custom", "Mana");
        assert_eq!(m.types, vec!["Health", "Mana"]);
    }

    // Each custom component is defined once per system, however often it's used

    #[test]
    fn component_shared_by_two_queries_is_defined_once() {
        let f: ItemFn = parse_quote! {
            fn example(a: Query<(&Transform, &mut Health)>, b: Query<&Health>) {}
        };
        let m = meta(&f);
        assert_eq!(component_lines(&m.fmt), vec!["component Health {} {}"]);
        assert_eq!(m.types, vec!["Health"]);
    }

    #[test]
    fn removing_duplicates_keeps_the_other_components() {
        let f: ItemFn = parse_quote! {
            fn example(a: Query<(&Health, &Mana)>, b: Query<(&Mana, &Name, &Health)>) {}
        };
        let m = meta(&f);
        let mut names: Vec<&str> = component_lines(&m.fmt)
            .iter()
            .filter_map(|l| l.split_whitespace().nth(1))
            .collect();
        assert_eq!(names, m.types, "each line needs its own type, in order");
        names.sort_unstable();
        assert_eq!(names, vec!["Health", "Mana", "Name"]);
    }

    #[test]
    fn a_shared_component_stays_in_every_query() {
        let f: ItemFn = parse_quote! {
            fn example(a: Query<&mut Health>, b: Query<&Health>) {}
        };
        let m = meta(&f);
        let l = query_lines(&m.fmt);
        assert_param(&l, 3, "write", "custom", "Health");
        assert_param(&l, 6, "read", "custom", "Health");
    }

    #[test]
    fn a_path_to_query_is_still_a_query() {
        let f: ItemFn = parse_quote! { fn example(q: ecs::query::Query<&Transform>) {} };
        assert!(query_lines(&meta(&f).fmt).contains(&"query 0"));
    }

    #[test]
    fn every_query_is_closed() {
        let f: ItemFn = parse_quote! {
            fn example(a: Query<&Health>, b: Query<&Transform>, c: Query<(&Mana, &Name)>) {}
        };
        let m = meta(&f);
        let l = query_lines(&m.fmt);
        let opened = l.iter().filter(|l| l.starts_with("query ")).count();
        let closed = l.iter().filter(|l| **l == "endquery").count();
        assert_eq!((opened, closed), (3, 3), "unexpected meta:\n{}", m.fmt);
    }

    #[test]
    fn query_without_generics_is_an_error() {
        let f: ItemFn = parse_quote! { fn example(q: Query) {} };
        assert!(generate_meta(&f).is_err());
    }

    #[test]
    fn query_of_an_owned_component_is_an_error() {
        let f: ItemFn = parse_quote! { fn example(q: Query<Health>) {} };
        assert!(generate_meta(&f).is_err());
    }

    #[test]
    fn query_of_a_reference_to_a_non_component_is_an_error() {
        let f: ItemFn = parse_quote! { fn example(q: Query<&[u8]>) {} };
        assert!(generate_meta(&f).is_err());
    }

    #[test]
    fn self_param_is_an_error() {
        let f: ItemFn = parse_quote! { fn example(&self) {} };
        assert!(generate_meta(&f).is_err());
    }

    #[test]
    fn reference_param_is_an_error_not_a_panic() {
        let f: ItemFn = parse_quote! { fn example(q: &Query<&Transform>) {} };
        assert!(generate_meta(&f).is_err());
    }

    #[test]
    fn tuple_param_is_an_error_not_a_panic() {
        let f: ItemFn = parse_quote! { fn example(q: (u32, u32)) {} };
        assert!(generate_meta(&f).is_err());
    }

    // Parameters from the format docs that aren't implemented yet

    #[test]
    fn commands_param_opts_in_once() {
        let f: ItemFn = parse_quote! { fn example(c: Commands) {} };
        let m = meta(&f);
        assert_eq!(
            query_lines(&m.fmt),
            vec!["abiv 1", "system example", "commands"]
        );
    }

    #[test]
    fn res_param_requests_the_resource() {
        let f: ItemFn = parse_quote! { fn example(score: Res<Score>) {} };
        let m = meta(&f);
        assert!(
            query_lines(&m.fmt).contains(&"res custom Score"),
            "unexpected meta:\n{}",
            m.fmt
        );
    }

    #[test]
    fn message_reader_param_has_an_id_and_defines_its_event() {
        let f: ItemFn = parse_quote! { fn example(hits: MessageReader<PlayerHit>) {} };
        let m = meta(&f);
        let l = query_lines(&m.fmt);
        assert!(
            l.contains(&"msgr custom PlayerHit 0"),
            "unexpected meta:\n{}",
            m.fmt
        );
        assert!(
            l.contains(&"event PlayerHit {} {}"),
            "unexpected meta:\n{}",
            m.fmt
        );
    }

    /// The docs disagree on whether `msgw` takes an id, so it isn't checked.
    #[test]
    fn message_writer_param_defines_its_event() {
        let f: ItemFn = parse_quote! { fn example(hits: MessageWriter<PlayerHit>) {} };
        let m = meta(&f);
        let l = query_lines(&m.fmt);
        assert!(
            l.iter().any(|l| l.starts_with("msgw custom PlayerHit")),
            "unexpected meta:\n{}",
            m.fmt
        );
        assert!(
            l.contains(&"event PlayerHit {} {}"),
            "unexpected meta:\n{}",
            m.fmt
        );
    }
}
