//! Format documentation:
//!
//! # Root definitions:
//!
//! ## `abiv`
//! - Has one value after it, the version of ABI that this module or sdk uses.
//! - Currently only is `1`.
//!
//! Example:
//! ```ignore
//! abiv 1
//! ```
//!
//! ## `system`
//! - The name of th system, only one unbroken string of characters.
//! - Must be at least 1 character, but not more than 30.
//!
//! Example:
//! ```ignore
//! abiv 1
//! system everyframemove
//! ```

use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, ItemFn, LitStr};

/// System macro
#[proc_macro_attribute]
pub fn system(attr: TokenStream, item: TokenStream) -> TokenStream {
    // 1. Parse the attribute arguments (expects a string literal, e.g.,
    //    #[trace("API")])
    let tag = parse_macro_input!(attr as LitStr);

    // 2. Parse the attached function
    let input_fn = parse_macro_input!(item as ItemFn);
    let fn_vis = &input_fn.vis;
    let fn_sig = &input_fn.sig;
    let fn_block = &input_fn.block;
    let fn_name = &fn_sig.ident;

    // 3. Generate the replacement function
    quote! {
        #fn_vis #fn_sig {
            println!("[{}] Entering function: {}", #tag, stringify!(#fn_name));
            let result = (|| #fn_block)();
            println!("[{}] Exiting function: {}", #tag, stringify!(#fn_name));
            result
        }
    }
    .into()
}
