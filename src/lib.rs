#![forbid(unsafe_code)]

#[cfg(not(target_os = "linux"))]
compile_error!("gerty runs on Linux only: DHCP binds its sockets with SO_BINDTODEVICE");

pub mod app;
pub mod config;
pub mod dhcp;
pub mod dns;
pub mod ha;
pub mod inventory;
pub mod leases;
pub mod mac;
pub mod notify;
pub mod ntp;
pub mod problems;
pub mod state;
pub mod supervise;
pub mod tls;
pub mod util;
pub mod web;
