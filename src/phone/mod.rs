//! Phone access (docs/BEHAVIOR.md, B.7): a second listener on this machine's home-network
//! address, same router, where every request must carry the pairing token. The loopback
//! listener never asks for one. Off by default; turned on from Settings, which shows a QR
//! code of the pairing URL.

pub mod addr;
pub mod control;
pub mod qr;
pub mod token;

pub use control::{PhoneAccess, Status};
