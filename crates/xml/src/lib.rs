//! Guion's own XML engine.
//!
//! XML 1.0 (Fifth Edition) and Namespaces in XML 1.0, well-formedness only. Documents in UTF-8,
//! UTF-16 (with a byte order mark, or starting `<?xml` without one) or any encoding of the WHATWG
//! Encoding Standard that the XML declaration names. The five predefined entities and character
//! references are read; a DOCTYPE without an internal subset is skipped, and one with an internal
//! subset is refused (`E_XML_DOCTYPE`), so no entity is ever declared, expanded or fetched.
//!
//! Three forms: the [`Document`] tree, which renders untouched markup byte for byte; the
//! [`Reader`], which streams events holding memory in proportion to depth; and the [`Writer`].
//! Every input is held to [`Limits`], checked before the work each one bounds.

#![forbid(unsafe_code)]

mod chars;
mod detect;
mod driver;
mod error;
mod escape;
mod lexer;
mod reader;
mod tree;
mod writer;

pub use chars::{is_name, is_ncname, XMLNS_NAMESPACE, XML_NAMESPACE};
pub use driver::Name;
pub use error::{Limits, XmlError, DOCTYPE, EDIT, ENCODING, LIMIT, NAMESPACE, NODE, PARSE, WRITE};
pub use escape::{escape_attribute, escape_text};
pub use reader::{Event, EventKind, Pull, Reader};
pub use tree::{Document, Kind};
pub use writer::Writer;
