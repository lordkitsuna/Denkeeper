//! What denkeeper-server's test binaries share (dev-only, never
//! published): the application as tests build it, API and page requests
//! through it in process, the vendored OpenAPI specs' response checks,
//! the pages' markup read element by element, fixtures, and stand-in
//! programs. The fakes of outside services are `denkeeper-fakes`.

pub mod app;
pub mod fixtures;
pub mod html;
pub mod http;
pub mod page;
pub mod program;
pub mod spec;
