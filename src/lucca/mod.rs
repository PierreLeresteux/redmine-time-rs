//! Lucca absences: reading them, matching people, planning what an import writes to Redmine, and the sign-in.

pub mod absences;
pub mod client;
pub mod import;
pub mod login;
pub mod login_window;
pub mod model;
pub mod people;
pub mod session;
pub mod targets;

pub use client::{LuccaClient, LuccaError};
