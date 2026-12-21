//! Windows Explorer HKCU context-menu registration (zero admin rights, zero COM/MSIX DLL)
//! and IDE external-tool config generation.

#![deny(unsafe_code)]

pub mod ide_snippets;
pub mod registry_menu;
