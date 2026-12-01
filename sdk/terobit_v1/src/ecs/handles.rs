//! Guest side of the handle pool (see `terobit_v1_abi::handles`).

use core::cell::RefCell;

use terobit_v1_abi::handles::{HANDLE_POOL_CAPACITY, Handle, HandlePool};

thread_local! {
    /// Drop spot the host fills with reserved handles.
    static POOL: RefCell<HandlePool> = const { RefCell::new(HandlePool::EMPTY) };
}

/// Takes the top handle from the pool, or `None` if it is empty.
pub fn pop() -> Option<Handle> {
    POOL.with_borrow_mut(|pool| {
        let count = (pool.count as usize).min(HANDLE_POOL_CAPACITY);
        let index = count.checked_sub(1)?;
        pool.count = crate::abi::u32_of(index);
        pool.handles.get(index).copied()
    })
}

#[cfg(test)]
pub fn fill(handles: &[Handle]) {
    POOL.with_borrow_mut(|pool| {
        *pool = HandlePool::EMPTY;
        for (slot, handle) in pool.handles.iter_mut().zip(handles) {
            *slot = *handle;
        }
        pool.count = crate::abi::u32_of(handles.len().min(HANDLE_POOL_CAPACITY));
    });
}

// Name matches `terobit_v1_abi::endpoints::HANDLE_POOL_PTR_ENDPOINT`.
#[unsafe(no_mangle)]
pub extern "C" fn _terobit_v1_handle_pool_ptr() -> i32 {
    POOL.with(|pool| pool.as_ptr() as i32)
}
