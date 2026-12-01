use core::cell::RefCell;

use terobit_v1_abi::commands::HEADER_LEN;

use crate::ecs::{
    Command,
    commands::status::{self, CommandRejected},
};

thread_local! {
    /// The guest's command buffer. The host reads it in place.
    static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Queues [`Command`]s into the command buffer.
///
/// Nothing is sent to the host here; the host reads the buffer at the end of
/// the cycle, or when [`flush`](Self::flush) is called.
pub struct Commands;

impl Commands {
    /// Writes a command into the buffer.
    pub fn push<C: Command>(command: &C) {
        BUFFER.with_borrow_mut(|buffer| {
            let header = buffer.len();
            buffer.extend_from_slice(&C::OPCODE.to_le_bytes());
            buffer.extend_from_slice(&0u32.to_le_bytes());

            command.encode(buffer);

            let payload_len = crate::abi::u32_of(buffer.len() - header - HEADER_LEN);
            if let Some(len_word) = buffer
                .get_mut(header + 4..)
                .and_then(<[u8]>::first_chunk_mut::<4>)
            {
                *len_word = payload_len.to_le_bytes();
            }
        });
    }

    /// Asks the host to apply everything queued so far, then clears the buffer
    /// either way.
    ///
    /// The buffer is all or nothing: on `Err` nothing in it was applied, and
    /// every entity it spawned is already stale. An empty buffer is `Ok`
    /// without calling the host.
    ///
    /// # Errors
    ///
    /// Returns a [`CommandRejected`] saying what failed.
    pub fn flush() -> Result<(), CommandRejected> {
        BUFFER.with_borrow_mut(|buffer| {
            if buffer.is_empty() {
                return Ok(());
            }
            #[cfg(not(target_arch = "wasm32"))]
            let code: i32 = {
                crate::outside_sandbox("flush_commands");
                0
            };

            // SAFETY: the host only reads `len` bytes from `ptr` during the
            // call, and wasm32 pointers and lengths always fit in an i32.
            #[cfg(target_arch = "wasm32")]
            let code = unsafe {
                terobit_v1_abi::crosspoints::commands::flush_commands(
                    buffer.as_ptr() as i32,
                    crate::abi::i32_of(buffer.len()),
                )
            };
            buffer.clear();
            status::to_result(code.cast_unsigned(), status::read())
        })
    }

    /// Whether the host applied the last command buffer it read: at the end
    /// of the previous stage, in `main`, or on the last [`flush`](Self::flush),
    /// whichever was most recent.
    ///
    /// # Errors
    ///
    /// Returns a [`CommandRejected`] saying what failed.
    pub fn last_status() -> Result<(), CommandRejected> {
        let status = status::read();
        status::to_result(status.code, status)
    }
}

// Exports the host uses to read the buffer at the end of every cycle.
// Names match `terobit_v1_abi::endpoints::COMMANDS_*_ENDPOINT`.

/// where the command buffer starts in guest memory; called by the host
#[unsafe(no_mangle)]
pub extern "C" fn _terobit_v1_commands_ptr() -> i32 {
    BUFFER.with_borrow(|buffer| buffer.as_ptr() as i32)
}

/// the command buffer's length in bytes; called by the host
#[unsafe(no_mangle)]
pub extern "C" fn _terobit_v1_commands_len() -> i32 {
    BUFFER.with_borrow(|buffer| crate::abi::i32_of(buffer.len()))
}

/// empties the command buffer; called by the host once it is read
#[unsafe(no_mangle)]
pub extern "C" fn _terobit_v1_commands_clear() {
    BUFFER.with_borrow_mut(std::vec::Vec::clear);
}
