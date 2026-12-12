//! The workspace registry and its Dominio: the read side (spec 0059 D34) and the index writes and
//! validation of `navori dominio` (spec 0060 T15).

pub mod dominio;
pub mod dominio_store;
pub mod manifest;
pub mod patterns;
pub mod registry;
pub mod repo_registry;
