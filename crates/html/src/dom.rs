//! The tree the parser builds: nodes in one vector, node 0 the document (or, for a fragment, the root
//! that holds the fragment's nodes).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Namespace {
    Html,
    Svg,
    MathMl,
}

impl Namespace {
    pub fn name(self) -> &'static str {
        match self {
            Namespace::Html => "html",
            Namespace::Svg => "svg",
            Namespace::MathMl => "mathml",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "html" => Some(Namespace::Html),
            "svg" => Some(Namespace::Svg),
            "mathml" => Some(Namespace::MathMl),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Document,
    Fragment,
    Element,
    Text,
    Comment,
    Doctype,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Document => "document",
            Kind::Fragment => "fragment",
            Kind::Element => "element",
            Kind::Text => "text",
            Kind::Comment => "comment",
            Kind::Doctype => "doctype",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    /// The local name; a foreign attribute in a namespace is written `xlink:href`, `xml:lang`, `xmlns:xlink`.
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub kind: Kind,
    pub namespace: Namespace,
    /// An element's local name, or a DOCTYPE's name.
    pub name: String,
    /// A text or comment node's data; a DOCTYPE's public identifier, a tab, its system identifier.
    pub data: String,
    pub attrs: Vec<Attribute>,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

impl Node {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.value.as_str())
    }

    pub fn is_html(&self, name: &str) -> bool {
        self.kind == Kind::Element && self.namespace == Namespace::Html && self.name == name
    }
}

#[derive(Clone, Debug)]
pub struct Document {
    pub nodes: Vec<Node>,
    /// `no-quirks`, `limited-quirks` or `quirks`.
    pub quirks: &'static str,
}

impl Document {
    pub fn new(root: Kind) -> Self {
        let mut document = Document {
            nodes: Vec::new(),
            quirks: "no-quirks",
        };
        document.create(
            root,
            Namespace::Html,
            String::new(),
            String::new(),
            Vec::new(),
        );
        document
    }

    pub fn create(
        &mut self,
        kind: Kind,
        namespace: Namespace,
        name: String,
        data: String,
        attrs: Vec<Attribute>,
    ) -> usize {
        self.nodes.push(Node {
            kind,
            namespace,
            name,
            data,
            attrs,
            parent: None,
            children: Vec::new(),
        });
        self.nodes.len() - 1
    }

    /// Where `child` stands among its parent's children; the search starts at the end, where the parser works.
    pub fn index_of(&self, parent: usize, child: usize) -> Option<usize> {
        self.nodes[parent]
            .children
            .iter()
            .rposition(|c| *c == child)
    }

    pub fn detach(&mut self, child: usize) {
        if let Some(parent) = self.nodes[child].parent.take() {
            if let Some(at) = self.index_of(parent, child) {
                self.nodes[parent].children.remove(at);
            }
        }
    }

    pub fn append(&mut self, parent: usize, child: usize) {
        self.detach(child);
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.push(child);
    }

    pub fn insert_before(&mut self, parent: usize, child: usize, before: Option<usize>) {
        self.detach(child);
        self.nodes[child].parent = Some(parent);
        let at = before.and_then(|b| self.index_of(parent, b));
        match at {
            Some(at) => self.nodes[parent].children.insert(at, child),
            None => self.nodes[parent].children.push(child),
        }
    }
}
