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
use syn::{parse_macro_input, DeriveInput, ItemFn, LitStr};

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
    let meta = generate_meta(&input_fn).unwrap();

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

/// Builds the metadata for the `#[system]` and returns it as a token stream.
fn generate_meta(input_fn: &ItemFn) -> syn::Result<proc_macro2::TokenStream> {
    let args = &input_fn.sig.inputs;
    let name = &input_fn.sig.ident;

    let mut content = String::new();

    content += "abiv 1\n";
    content += &format!("system {}\n", name.to_string());

    for argument in args {
        let tokens = argument.to_token_stream();
        let mut buff = String::new();
        for token in tokens {
            match token {
                TokenTree::Group(group) => {}
                TokenTree::Ident(ident) => {}
                TokenTree::Punct(punct) => {
                    panic!("`{}`", punct.to_string())
                }
                TokenTree::Literal(literal) => {
                    panic!(
                        "A literal was not expected, but a literal was found: `{}`",
                        literal.to_string()
                    )
                }
            };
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

    quote! {
        impl ::terobit_sdk::ecs::Component for #ident {
            fn name() -> &'static str {
                #name
            }
        }
    }
    .into()
}
