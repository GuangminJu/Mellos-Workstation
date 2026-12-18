//! Windows Explorer HKCU context-menu registration (zero admin rights, zero COM/MSIX DLL),
//! IDE external-tool config generation, and single-instance desktop window activation.

#![deny(unsafe_code)]

pub mod ide_snippets;
pub mod registry_menu;
pub mod window_focus;
