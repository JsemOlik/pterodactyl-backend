pub mod activity;
mod app;
pub mod backups;
pub mod catalog;
pub mod config;
mod console;
pub mod databases;
pub mod http;
pub mod import;
pub mod jobs;
pub mod mail;
pub mod models;
pub mod openapi;
pub mod permissions;
pub mod ptdl;
pub mod routes;
pub mod s3;
pub mod schedules;
#[path = "../database/seeders/mod.rs"]
pub mod seeders;
pub mod servers;
pub mod smtp;
pub mod testing;
pub mod transfers;
pub mod two_factor;
pub mod variable_rules;
pub mod wings;

pub use app::{configure, create};
