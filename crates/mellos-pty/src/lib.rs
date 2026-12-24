//! ConPTY host, Win32 Job Object lifecycle, idempotent shutdown state machine,
//! and 512 KB ring-buffer multi-client broadcast engine.

#![deny(unsafe_code)]

pub mod initial_dsr;
pub mod input_injection;
pub mod job_object;
pub mod private_modes;
pub mod program_path;
pub mod program_status;
pub mod protocol;
pub mod registry;
pub mod ring_buffer;
pub mod screen_text;
pub mod session;
pub mod shutdown;
pub mod spawn;
pub mod terminal_key;
