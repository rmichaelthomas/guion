//! Guion's own HTML engine.
//!
//! [`builder::parse`] reads a page or a fragment as the HTML Standard does (13.2: the tokenizer and tree
//! construction), checked against html5lib-tests. [`serialize`] writes a tree back (13.3). [`lxml`] is the
//! tolerant table reader of the frames package, which makes the tree pandas' lxml parser makes; the two
//! share the table of named character references.

#![forbid(unsafe_code)]

pub mod builder;
pub mod dom;
mod entities;
pub mod entity;
mod foreign;
pub mod lxml;
pub mod sanitize;
pub mod serialize;
pub mod sniff;
pub mod text;
pub mod tokenizer;

pub use builder::{parse, Limits};
pub use dom::{Attribute, Document, Kind, Namespace, Node};
pub use foreign::is_namespaced_attribute;
