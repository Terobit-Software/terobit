use core::{cell::RefCell, fmt};

use terobit_v1_abi::commands::{
    CommandStatus, Opcode, NO_RECORD, STATUS_BAD_COMPONENT, STATUS_BAD_PAYLOAD, STATUS_ENTITY_GONE,
    STATUS_LIMIT_REACHED, STATUS_MALFORMED_BUFFER, STATUS_OK, STATUS_STALE_HANDLE,
    STATUS_UNKNOWN_COMPONENT, STATUS_UNKNOWN_HANDLE, STATUS_UNKNOWN_OPCODE,
    STATUS_WRONG_HANDLE_STATE,
};

thread_local! {
    /// Drop spot the host writes a status into after every buffer it reads.
    static STATUS: RefCell<CommandStatus> = const { RefCell::new(CommandStatus::OK) };
}

/// Why the host rejected a command buffer. See `terobit_v1_abi::commands`
/// for what each means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    /// the buffer couldn't be parsed
    MalformedBuffer,
    /// a record has an opcode the host doesn't know
    UnknownOpcode,
    /// a record's payload is the wrong length or invalid
    BadPayload,
    /// a handle names no entity this module can use
    UnknownHandle,
    /// a handle's entity is gone
    StaleHandle,
    /// a handle can't be used that way, e.g. writing through a read-only one
    WrongHandleState,
    /// the entity was despawned earlier in the buffer
    EntityGone,
    /// a component value is invalid
    BadComponent,
    /// a component id isn't known
    UnknownComponent,
    /// The module would own more rigid bodies or colliders than allowed.
    LimitReached,
    /// A code this SDK doesn't know, from a newer host.
    Other(u32),
}

impl RejectReason {
    const fn from_code(code: u32) -> Self {
        match code {
            STATUS_MALFORMED_BUFFER => Self::MalformedBuffer,
            STATUS_UNKNOWN_OPCODE => Self::UnknownOpcode,
            STATUS_BAD_PAYLOAD => Self::BadPayload,
            STATUS_UNKNOWN_HANDLE => Self::UnknownHandle,
            STATUS_STALE_HANDLE => Self::StaleHandle,
            STATUS_WRONG_HANDLE_STATE => Self::WrongHandleState,
            STATUS_ENTITY_GONE => Self::EntityGone,
            STATUS_BAD_COMPONENT => Self::BadComponent,
            STATUS_UNKNOWN_COMPONENT => Self::UnknownComponent,
            STATUS_LIMIT_REACHED => Self::LimitReached,
            code => Self::Other(code),
        }
    }
}

/// The host rejected a whole command buffer: nothing in it was applied, and
/// every entity it spawned is already stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandRejected {
    /// why the buffer was rejected
    pub reason: RejectReason,
    /// Index of the failing record in the buffer, if one is to blame.
    pub record: Option<u32>,
    /// Opcode of the failing record, `0` if none is to blame.
    pub opcode: Opcode,
}

impl fmt::Display for CommandRejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.record {
            Some(record) => write!(
                f,
                "command buffer rejected at record {record} (opcode {}): {:?}",
                self.opcode, self.reason
            ),
            None => write!(f, "command buffer rejected: {:?}", self.reason),
        }
    }
}

impl core::error::Error for CommandRejected {}

/// Turns a raw status into a result. The code comes from `code`; record and
/// opcode come from `status` only if its code agrees, since the guest may
/// have overwritten it.
pub const fn to_result(code: u32, status: CommandStatus) -> Result<(), CommandRejected> {
    if code == STATUS_OK {
        return Ok(());
    }
    let (record, opcode) = if status.code == code && status.record != NO_RECORD {
        (Some(status.record), status.opcode)
    } else {
        (None, 0)
    };
    Err(CommandRejected {
        reason: RejectReason::from_code(code),
        record,
        opcode,
    })
}

/// The status the host last wrote.
pub fn read() -> CommandStatus {
    STATUS.with(|status| *status.borrow())
}

#[cfg(test)]
pub fn write(status: CommandStatus) {
    STATUS.with(|s| *s.borrow_mut() = status);
}

// Name matches `terobit_v1_abi::endpoints::COMMAND_STATUS_PTR_ENDPOINT`.
#[unsafe(no_mangle)]
pub extern "C" fn _terobit_v1_command_status_ptr() -> i32 {
    STATUS.with(|status| status.as_ptr() as i32)
}

#[cfg(test)]
mod tests {
    use terobit_v1_abi::commands::{DESPAWN, SPAWN};

    use super::*;
    use crate::ecs::Commands;

    #[test]
    fn last_status_reads_what_the_host_wrote() {
        write(CommandStatus::OK);
        assert_eq!(Commands::last_status(), Ok(()));

        write(CommandStatus {
            code: STATUS_STALE_HANDLE,
            record: 3,
            opcode: DESPAWN,
        });
        assert_eq!(
            Commands::last_status(),
            Err(CommandRejected {
                reason: RejectReason::StaleHandle,
                record: Some(3),
                opcode: DESPAWN,
            })
        );
    }

    #[test]
    fn scribbled_or_unknown_statuses_do_not_panic() {
        // flush returned one code but the struct says another: trust the code
        let status = CommandStatus {
            code: STATUS_BAD_COMPONENT,
            record: 7,
            opcode: SPAWN,
        };
        assert_eq!(
            to_result(STATUS_UNKNOWN_OPCODE, status),
            Err(CommandRejected {
                reason: RejectReason::UnknownOpcode,
                record: None,
                opcode: 0,
            })
        );

        for code in [11, 0xdead_beef, u32::MAX] {
            write(CommandStatus {
                code,
                record: u32::MAX - 1,
                opcode: u32::MAX,
            });
            let Err(rejected) = Commands::last_status() else {
                panic!("code {code} read as ok");
            };
            assert_eq!(rejected.reason, RejectReason::Other(code));
            // displays without panicking
            assert_ne!(rejected.to_string(), "");
        }

        write(CommandStatus {
            code: STATUS_MALFORMED_BUFFER,
            record: NO_RECORD,
            opcode: 0,
        });
        assert_eq!(Commands::last_status().map_err(|e| e.record), Err(None));
        write(CommandStatus::OK);
    }

    #[test]
    fn flushing_an_empty_buffer_does_not_call_the_host() {
        assert_eq!(Commands::flush(), Ok(()));
    }
}
