pub mod api;
pub mod app;
pub mod auth;
pub mod config;
pub mod customers;
pub mod db;
pub mod repo;
pub mod telemetry;
pub mod templates;

pub use app::{AppState, build_router};
