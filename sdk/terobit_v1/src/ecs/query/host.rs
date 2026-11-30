//! The raw DIRECT host calls (see `terobit_v1_abi::crosspoints::query`).
//! Off wasm32 they panic, like every host call.

#![allow(unused_variables)]

#[cfg(target_arch = "wasm32")]
use terobit_v1_abi::crosspoints::query as abi;

macro_rules! host_call {
    ($name:ident($($arg:ident),*)) => {
        pub(super) fn $name($($arg: i32),*) -> i32 {
            #[cfg(not(target_arch = "wasm32"))]
            {
                crate::outside_sandbox(stringify!($name));
                0
            }
            // SAFETY: the host only touches the guest memory the pointer and
            // length arguments name, during the call, and checks both.
            #[cfg(target_arch = "wasm32")]
            unsafe {
                abi::$name($($arg),*)
            }
        }
    };
}

host_call!(query_register(terms_ptr, terms_len));
host_call!(view_bind(query));
host_call!(row_handle(view, row, out_ptr));
host_call!(get(view, row, component, out_ptr, out_len));
host_call!(set(view, row, component, in_ptr, in_len));
host_call!(get_range(
    view, component, first_row, count, out_ptr, out_len
));
host_call!(set_range(view, component, first_row, count, in_ptr, in_len));

#[cfg(target_arch = "wasm32")]
use terobit_v1_abi::crosspoints::mirror as mirror_abi;

pub(super) fn mirror_register(query: i32, header_ptr: i32) -> i32 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::outside_sandbox("mirror_register");
        0
    }
    // SAFETY: the host only touches the mirror's header and columns, which
    // the SDK owns and keeps alive for the life of the script.
    #[cfg(target_arch = "wasm32")]
    unsafe {
        mirror_abi::mirror_register(query, header_ptr)
    }
}
