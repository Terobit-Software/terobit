//! Proc macros for `ugc-sdk`.
//!
//! `#[system]` keeps the user's function as written and adds two exports
//! (kebab-case `ugc-meta-<name>`/`ugc-run-<name>` under `backend-direct`):
//! - `ugc_meta_<name>`: describes every parameter (queries, resources,
//!   commands, locals, messages) so the host can build a real Bevy system;
//! - `ugc_run_<name>`: fetches each parameter from the staged buffers and
//!   calls the function.
//!
//! Parameter types are only named, never inspected: all knowledge lives in
//! the `SystemParam` impls in `ugc-sdk`, the same split Bevy uses.

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{Data, DeriveInput, Fields, FnArg, ItemFn, LitStr, parse_macro_input};

/// Turn a function into a script system.
#[proc_macro_attribute]
pub fn system(attr: TokenStream, item: TokenStream) -> TokenStream {
    if !attr.is_empty() {
        return syn::Error::new(proc_macro2::Span::call_site(), "#[system] takes no arguments")
            .to_compile_error()
            .into();
    }
    let f = parse_macro_input!(item as ItemFn);
    let name = &f.sig.ident;
    let name_str = name.to_string();
    if !f.sig.generics.params.is_empty() || f.sig.asyncness.is_some() {
        return syn::Error::new_spanned(&f.sig, "a #[system] must be a plain, non-generic fn")
            .to_compile_error()
            .into();
    }
    let mut tys = Vec::new();
    for a in &f.sig.inputs {
        match a {
            FnArg::Typed(p) => tys.push(p.ty.clone()),
            FnArg::Receiver(r) => {
                return syn::Error::new_spanned(r, "a #[system] can't take self").to_compile_error().into();
            }
        }
    }
    let meta = format_ident!("__ugc_meta_{}", name);
    let run = format_ident!("__ugc_run_{}", name);
    let meta_w = format_ident!("__ugc_meta_export_{}", name);
    let run_w = format_ident!("__ugc_run_export_{}", name);
    let kebab = name_str.replace('_', "-");
    let meta_export = LitStr::new(&format!("ugc_meta_{name_str}"), name.span());
    let run_export = LitStr::new(&format!("ugc_run_{name_str}"), name.span());
    let meta_kebab = LitStr::new(&format!("ugc-meta-{kebab}"), name.span());
    let run_kebab = LitStr::new(&format!("ugc-run-{kebab}"), name.span());
    let describes = tys.iter().map(|t| quote! { <#t as ::ugc_sdk::SystemParam>::describe(&mut __m); });
    let fetches = tys.iter().map(|t| quote! { <#t as ::ugc_sdk::SystemParam>::fetch() });
    quote! {
        #f

        #[doc(hidden)]
        fn #meta() -> u64 {
            let mut __m = match ::ugc_sdk::__private::Meta::begin(#name_str) {
                Ok(m) => m,
                Err(cached) => return cached,
            };
            #(#describes)*
            __m.finish()
        }

        #[doc(hidden)]
        fn #run() {
            ::ugc_sdk::__private::begin_run(#name_str);
            // SAFETY: the host called the meta export (and, when staging,
            // `ugc_prepare`) for this system first; each param is fetched
            // once, in describe order.
            unsafe { #name(#(#fetches),*); }
            ::ugc_sdk::__private::end_run();
        }

        ::ugc_sdk::__export_system!(#meta_export, #meta_kebab, #run_export, #run_kebab, #meta, #run, #meta_w, #run_w);
    }
    .into()
}

/// Checks shared by the Component and Message derives: `#[repr(C)]`, named
/// or tuple fields that are all `Pod`, and no padding.
fn pod_checks(input: &DeriveInput) -> Result<proc_macro2::TokenStream, syn::Error> {
    let is_repr_c = input.attrs.iter().any(|a| {
        a.path().is_ident("repr") && a.parse_args::<syn::Ident>().map(|i| i == "C" || i == "transparent").unwrap_or(false)
    });
    let Data::Struct(s) = &input.data else {
        return Err(syn::Error::new_spanned(input, "only structs can be script components or messages"));
    };
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&input.generics, "script components can't be generic"));
    }
    let fields: Vec<_> = match &s.fields {
        Fields::Named(n) => n.named.iter().map(|f| f.ty.clone()).collect(),
        Fields::Unnamed(u) => u.unnamed.iter().map(|f| f.ty.clone()).collect(),
        Fields::Unit => vec![],
    };
    if !fields.is_empty() && !is_repr_c {
        return Err(syn::Error::new_spanned(input, "script components and messages need #[repr(C)] (the host copies their bytes)"));
    }
    let ident = &input.ident;
    Ok(quote! {
        const _: () = {
            // Every field must be plain data (any bit pattern valid) ...
            const fn __pod<T: ::ugc_sdk::Pod>() {}
            #(__pod::<#fields>();)*
            // ... and there must be no padding, so every byte is initialized.
            assert!(
                ::core::mem::size_of::<#ident>() == 0 #(+ ::core::mem::size_of::<#fields>())*,
                "script components and messages must not contain padding"
            );
            assert!(::core::mem::align_of::<#ident>() <= 8, "alignment above 8 isn't supported");
        };
        // SAFETY: repr(C), all fields Pod, no padding (checked above).
        unsafe impl ::ugc_sdk::Pod for #ident {}
    })
}

/// Derive a script-defined component. Must be `#[repr(C)]` plain data.
#[proc_macro_derive(Component)]
pub fn derive_component(item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as DeriveInput);
    let checks = match pod_checks(&input) {
        Ok(c) => c,
        Err(e) => return e.to_compile_error().into(),
    };
    let ident = &input.ident;
    let name = LitStr::new(&ident.to_string(), ident.span());
    quote! {
        #checks
        impl ::ugc_sdk::Component for #ident {
            const NAME: &'static str = #name;
            const KIND: ::ugc_sdk::Kind = ::ugc_sdk::Kind::Script;
        }
    }
    .into()
}

/// Derive a script message. Must be `#[repr(C)]` plain data.
#[proc_macro_derive(Message)]
pub fn derive_message(item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as DeriveInput);
    let checks = match pod_checks(&input) {
        Ok(c) => c,
        Err(e) => return e.to_compile_error().into(),
    };
    let ident = &input.ident;
    let name = LitStr::new(&ident.to_string(), ident.span());
    quote! {
        #checks
        impl ::ugc_sdk::Message for #ident {
            const NAME: &'static str = #name;
        }
    }
    .into()
}
