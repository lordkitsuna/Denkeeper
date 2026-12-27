//! What denkeeper-server's test binaries share (dev-only, never
//! published): the application as tests build it, API and page requests
//! through it in process, and the vendored OpenAPI specs' response
//! checks. The fakes of outside services are `denkeeper-fakes`.

pub mod app;
pub mod http;
pub mod page;
pub mod spec;
