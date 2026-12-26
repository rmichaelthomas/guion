//! The one writer of the XML of both formats. Each piece is a call that hands the text on, which
//! costs the browser VM far less than a formatted string at every place something is written.

/// A value as markup writes it. Texts are written as they are: what needs escaping is escaped
/// before.
pub(crate) trait Shown {
    fn show(&self, out: &mut String);
}

impl<T: Shown + ?Sized> Shown for &T {
    fn show(&self, out: &mut String) {
        (**self).show(out);
    }
}

impl Shown for str {
    fn show(&self, out: &mut String) {
        out.push_str(self);
    }
}

impl Shown for String {
    fn show(&self, out: &mut String) {
        out.push_str(self);
    }
}

macro_rules! whole {
    ($($kind:ty),*) => {$(
        impl Shown for $kind {
            fn show(&self, out: &mut String) {
                number(out, *self as u64);
            }
        }
    )*};
}
whole!(u8, u32, u64, usize);

#[inline(never)]
fn number(out: &mut String, value: u64) {
    out.push_str(&value.to_string());
}

impl Shown for f64 {
    #[inline(never)]
    fn show(&self, out: &mut String) {
        out.push_str(&self.to_string());
    }
}

impl Shown for bool {
    fn show(&self, out: &mut String) {
        out.push_str(if *self { "true" } else { "false" });
    }
}

pub(crate) trait Markup {
    /// Markup, or text already escaped.
    fn s(&mut self, piece: &str) -> &mut Self;
    fn v(&mut self, value: impl Shown) -> &mut Self;
    /// ` name="value"`.
    fn attr(&mut self, name: &str, value: impl Shown) -> &mut Self;
    /// What was written, leaving nothing.
    fn take(&mut self) -> String;
}

impl Markup for String {
    #[inline(never)]
    fn s(&mut self, piece: &str) -> &mut Self {
        self.push_str(piece);
        self
    }

    fn v(&mut self, value: impl Shown) -> &mut Self {
        value.show(self);
        self
    }

    fn attr(&mut self, name: &str, value: impl Shown) -> &mut Self {
        self.s(" ").s(name).s("=\"").v(value).s("\"")
    }

    fn take(&mut self) -> String {
        std::mem::take(self)
    }
}
