//! SeedArk Rust backend library.
//! Module layout mirrors the original Go `internal/` packages; see MIGRATION.md.

pub mod applog;
pub mod api;
pub mod automove;
pub mod config;
pub mod driver;
pub mod mcpserver;
pub mod middleware;
pub mod models;
pub mod notify;
pub mod platform;
pub mod pt;
pub mod qbittorrent;
pub mod qbmock;
pub mod rpc;
pub mod seedpolicy;
pub mod speedpolicy;
pub mod state;
pub mod torrentcreate;
pub mod traffic;
pub mod trmock;

pub mod server;
