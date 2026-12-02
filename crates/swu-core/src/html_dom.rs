//! Minimal zero-`unsafe` HTML5 DOM arena backed by `html5ever` for offline auth page inspection.

use std::borrow::Cow;
use std::cell::RefCell;

use html5ever::interface::{Attribute, ElemName, ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{LocalName, Namespace, ParseOpts, QualName, parse_document};

struct Node {
    parent: Option<usize>,
    children: Vec<usize>,
    data: NodeData,
}

enum NodeData {
    Document,
    DocumentFragment,
    Doctype,
    Text(String),
    Comment,
    ProcessingInstruction,
    Element {
        name: QualName,
        attrs: Vec<Attribute>,
        template_contents: Option<usize>,
        mathml_annotation_xml_integration_point: bool,
    },
}

#[derive(Debug)]
struct OwnedElemName {
    ns: Namespace,
    local: LocalName,
}

impl ElemName for OwnedElemName {
    fn ns(&self) -> &Namespace {
        &self.ns
    }

    fn local_name(&self) -> &LocalName {
        &self.local
    }
}

/// Parsed HTML5 document stored in a flat node arena (no `Debug`/`Display` to avoid HTML leaks).
pub(crate) struct HtmlDocument {
    nodes: Vec<Node>,
}

/// Read-only handle to an element node inside an [`HtmlDocument`].
#[derive(Clone, Copy)]
pub(crate) struct ElementRef<'a> {
    doc: &'a HtmlDocument,
    id: usize,
}

impl HtmlDocument {
    pub(crate) fn parse_document(html: &str) -> Self {
        parse_document(ArenaSink::new(), ParseOpts::default()).one(html)
    }

    pub(crate) fn elements(&self) -> impl Iterator<Item = ElementRef<'_>> {
        self.descendant_elements_of(0)
    }

    fn descendant_elements_of(&self, root: usize) -> impl Iterator<Item = ElementRef<'_>> {
        Descendants::of(self, root).filter_map(|id| match self.nodes.get(id) {
            Some(Node {
                data: NodeData::Element { .. },
                ..
            }) => Some(ElementRef { doc: self, id }),
            _ => None,
        })
    }
}

impl<'a> ElementRef<'a> {
    pub(crate) fn tag_name(&self) -> &'a str {
        match self.doc.nodes.get(self.id) {
            Some(Node {
                data: NodeData::Element { name, .. },
                ..
            }) => name.local.as_ref(),
            _ => "",
        }
    }

    pub(crate) fn attr(&self, name: &str) -> Option<&'a str> {
        let NodeData::Element { attrs, .. } = &self.doc.nodes.get(self.id)?.data else {
            return None;
        };
        attrs
            .iter()
            .find(|attr| attr.name.ns.is_empty() && &*attr.name.local == name)
            .map(|attr| &*attr.value)
    }

    pub(crate) fn descendant_elements(&self) -> impl Iterator<Item = ElementRef<'a>> {
        self.doc.descendant_elements_of(self.id)
    }

    pub(crate) fn text(&self) -> String {
        let mut out = String::new();
        for id in Descendants::of(self.doc, self.id) {
            if let Some(Node {
                data: NodeData::Text(text),
                ..
            }) = self.doc.nodes.get(id)
            {
                out.push_str(text);
            }
        }
        out
    }
}

struct Descendants<'a> {
    doc: &'a HtmlDocument,
    stack: Vec<usize>,
}

impl<'a> Descendants<'a> {
    fn of(doc: &'a HtmlDocument, root: usize) -> Self {
        let mut stack = Vec::new();
        if let Some(node) = doc.nodes.get(root) {
            stack.extend(node.children.iter().rev().copied());
        }
        Self { doc, stack }
    }
}

impl Iterator for Descendants<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<Self::Item> {
        let id = self.stack.pop()?;
        if let Some(node) = self.doc.nodes.get(id) {
            self.stack.extend(node.children.iter().rev().copied());
        }
        Some(id)
    }
}

struct ArenaSink {
    nodes: RefCell<Vec<Node>>,
}

impl ArenaSink {
    fn new() -> Self {
        Self {
            nodes: RefCell::new(vec![Node {
                parent: None,
                children: Vec::new(),
                data: NodeData::Document,
            }]),
        }
    }
}

fn push_node(nodes: &mut Vec<Node>, parent: Option<usize>, data: NodeData) -> usize {
    let id = nodes.len();
    nodes.push(Node {
        parent,
        children: Vec::new(),
        data,
    });
    id
}

fn detach(nodes: &mut [Node], child: usize) {
    let Some(parent_id) = nodes.get_mut(child).and_then(|node| node.parent.take()) else {
        return;
    };
    if let Some(parent) = nodes.get_mut(parent_id)
        && let Some(pos) = parent.children.iter().position(|&id| id == child)
    {
        parent.children.remove(pos);
    }
}

impl TreeSink for ArenaSink {
    type Handle = usize;
    type Output = HtmlDocument;
    type ElemName<'a> = OwnedElemName;

    fn finish(self) -> Self::Output {
        HtmlDocument {
            nodes: self.nodes.into_inner(),
        }
    }

    fn parse_error(&self, _msg: Cow<'static, str>) {}

    fn get_document(&self) -> Self::Handle {
        0
    }

    fn elem_name<'a>(&'a self, target: &'a Self::Handle) -> Self::ElemName<'a> {
        let nodes = self.nodes.borrow();
        match nodes.get(*target) {
            Some(Node {
                data: NodeData::Element { name, .. },
                ..
            }) => OwnedElemName {
                ns: name.ns.clone(),
                local: name.local.clone(),
            },
            _ => OwnedElemName {
                ns: Namespace::from(""),
                local: LocalName::from(""),
            },
        }
    }

    fn create_element(
        &self,
        name: QualName,
        attrs: Vec<Attribute>,
        flags: ElementFlags,
    ) -> Self::Handle {
        let mut nodes = self.nodes.borrow_mut();
        let template_contents = flags
            .template
            .then(|| push_node(&mut nodes, None, NodeData::DocumentFragment));
        push_node(
            &mut nodes,
            None,
            NodeData::Element {
                name,
                attrs,
                template_contents,
                mathml_annotation_xml_integration_point: flags
                    .mathml_annotation_xml_integration_point,
            },
        )
    }

    fn create_comment(&self, _text: StrTendril) -> Self::Handle {
        push_node(&mut self.nodes.borrow_mut(), None, NodeData::Comment)
    }

    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> Self::Handle {
        push_node(
            &mut self.nodes.borrow_mut(),
            None,
            NodeData::ProcessingInstruction,
        )
    }

    fn append(&self, parent: &Self::Handle, child: NodeOrText<Self::Handle>) {
        let mut nodes = self.nodes.borrow_mut();
        match child {
            NodeOrText::AppendText(text) => {
                if let Some(&last_id) = nodes.get(*parent).and_then(|node| node.children.last())
                    && let Some(Node {
                        data: NodeData::Text(existing),
                        ..
                    }) = nodes.get_mut(last_id)
                {
                    existing.push_str(&text);
                    return;
                }
                let id = push_node(&mut nodes, Some(*parent), NodeData::Text(text.to_string()));
                if let Some(parent_node) = nodes.get_mut(*parent) {
                    parent_node.children.push(id);
                }
            }
            NodeOrText::AppendNode(child_id) => {
                if child_id == *parent {
                    return;
                }
                detach(&mut nodes, child_id);
                if let Some(child_node) = nodes.get_mut(child_id) {
                    child_node.parent = Some(*parent);
                }
                if let Some(parent_node) = nodes.get_mut(*parent) {
                    parent_node.children.push(child_id);
                }
            }
        }
    }

    fn append_based_on_parent_node(
        &self,
        element: &Self::Handle,
        prev_element: &Self::Handle,
        child: NodeOrText<Self::Handle>,
    ) {
        let has_parent = self
            .nodes
            .borrow()
            .get(*element)
            .is_some_and(|node| node.parent.is_some());
        if has_parent {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(
        &self,
        _name: StrTendril,
        _public_id: StrTendril,
        _system_id: StrTendril,
    ) {
        let mut nodes = self.nodes.borrow_mut();
        let id = push_node(&mut nodes, Some(0), NodeData::Doctype);
        nodes[0].children.push(id);
    }

    fn mark_script_already_started(&self, _node: &Self::Handle) {}

    fn get_template_contents(&self, target: &Self::Handle) -> Self::Handle {
        match self.nodes.borrow().get(*target) {
            Some(Node {
                data:
                    NodeData::Element {
                        template_contents: Some(id),
                        ..
                    },
                ..
            }) => *id,
            _ => *target,
        }
    }

    fn same_node(&self, x: &Self::Handle, y: &Self::Handle) -> bool {
        x == y
    }

    fn set_quirks_mode(&self, _mode: QuirksMode) {}

    fn append_before_sibling(&self, sibling: &Self::Handle, new_node: NodeOrText<Self::Handle>) {
        let mut nodes = self.nodes.borrow_mut();
        let Some(parent_id) = nodes.get(*sibling).and_then(|node| node.parent) else {
            return;
        };
        match new_node {
            NodeOrText::AppendText(text) => {
                let Some(pos) = nodes[parent_id]
                    .children
                    .iter()
                    .position(|&id| id == *sibling)
                else {
                    return;
                };
                if pos > 0 {
                    let prev_id = nodes[parent_id].children[pos - 1];
                    if let Some(Node {
                        data: NodeData::Text(existing),
                        ..
                    }) = nodes.get_mut(prev_id)
                    {
                        existing.push_str(&text);
                        return;
                    }
                }
                let id = push_node(
                    &mut nodes,
                    Some(parent_id),
                    NodeData::Text(text.to_string()),
                );
                nodes[parent_id].children.insert(pos, id);
            }
            NodeOrText::AppendNode(child_id) => {
                if child_id == *sibling || child_id == parent_id {
                    return;
                }
                detach(&mut nodes, child_id);
                let Some(pos) = nodes[parent_id]
                    .children
                    .iter()
                    .position(|&id| id == *sibling)
                else {
                    return;
                };
                if let Some(child_node) = nodes.get_mut(child_id) {
                    child_node.parent = Some(parent_id);
                }
                nodes[parent_id].children.insert(pos, child_id);
            }
        }
    }

    fn add_attrs_if_missing(&self, target: &Self::Handle, attrs: Vec<Attribute>) {
        let mut nodes = self.nodes.borrow_mut();
        let Some(Node {
            data: NodeData::Element {
                attrs: existing, ..
            },
            ..
        }) = nodes.get_mut(*target)
        else {
            return;
        };
        for attr in attrs {
            if !existing.iter().any(|current| current.name == attr.name) {
                existing.push(attr);
            }
        }
    }

    fn remove_from_parent(&self, target: &Self::Handle) {
        detach(&mut self.nodes.borrow_mut(), *target);
    }

    fn reparent_children(&self, node: &Self::Handle, new_parent: &Self::Handle) {
        if node == new_parent {
            return;
        }
        let mut nodes = self.nodes.borrow_mut();
        let children = match nodes.get_mut(*node) {
            Some(source) => std::mem::take(&mut source.children),
            None => return,
        };
        for &child_id in &children {
            if let Some(child) = nodes.get_mut(child_id) {
                child.parent = Some(*new_parent);
            }
        }
        if let Some(target) = nodes.get_mut(*new_parent) {
            target.children.extend(children);
        }
    }

    fn is_mathml_annotation_xml_integration_point(&self, handle: &Self::Handle) -> bool {
        matches!(
            self.nodes.borrow().get(*handle),
            Some(Node {
                data: NodeData::Element {
                    mathml_annotation_xml_integration_point: true,
                    ..
                },
                ..
            })
        )
    }
}

#[cfg(test)]
mod tests {
    use super::HtmlDocument;

    #[test]
    fn isolates_template_contents_and_handles_foster_parented_inputs() {
        let dom = HtmlDocument::parse_document(
            r#"
            <template><form name="Login"><input type="hidden" name="ghost"></form></template>
            <form name="Login">
                <table><input type="hidden" name="fostered" value="ok"><tr><td><input type="hidden" name="nested" value="1"></td></tr></table>
            </form>
            <input type="hidden" name="outside" value="nope">
            "#,
        );
        let forms: Vec<_> = dom
            .elements()
            .filter(|el| el.tag_name() == "form" && el.attr("name") == Some("Login"))
            .collect();
        assert_eq!(forms.len(), 1);
        let names: Vec<_> = forms[0]
            .descendant_elements()
            .filter(|el| el.tag_name() == "input")
            .filter_map(|el| el.attr("name"))
            .collect();
        assert_eq!(names, vec!["fostered", "nested"]);
    }

    #[test]
    fn decodes_attribute_entities_and_handles_malformed_markup_without_panicking() {
        let dom = HtmlDocument::parse_document(
            "<!doctype html><html><body><b><i>unclosed</b></i>\
             <form name=\"Login\" action=\"/am/UI/Login?a=1&amp;b=2\">\
             <input name=\"x\" value=\"&quot;ok&quot;\">\
             <script>var a = 1; <!-- comment --> var b = 2;</script>",
        );
        let form = dom
            .elements()
            .find(|el| el.tag_name() == "form" && el.attr("name") == Some("Login"))
            .unwrap();
        assert_eq!(form.attr("action"), Some("/am/UI/Login?a=1&b=2"));
        let input = form
            .descendant_elements()
            .find(|el| el.tag_name() == "input")
            .unwrap();
        assert_eq!(input.attr("value"), Some("\"ok\""));
        let script = dom.elements().find(|el| el.tag_name() == "script").unwrap();
        assert_eq!(script.text(), "var a = 1; <!-- comment --> var b = 2;");
    }

    #[test]
    fn concatenates_nested_text_and_handles_deep_nesting_iteratively() {
        let dom = HtmlDocument::parse_document(
            "<div id=\"wrap\">alpha<span>beta<b>gamma</b></span>delta</div>",
        );
        let wrap = dom
            .elements()
            .find(|el| el.attr("id") == Some("wrap"))
            .unwrap();
        assert_eq!(wrap.text(), "alphabetagammadelta");

        let mut deep = String::new();
        for _ in 0..1024 {
            deep.push_str("<div>");
        }
        deep.push_str("<input id=\"codeRandom\" value=\"deep-ok\">");
        for _ in 0..1024 {
            deep.push_str("</div>");
        }
        let deep_dom = HtmlDocument::parse_document(&deep);
        let input = deep_dom
            .elements()
            .find(|el| el.tag_name() == "input" && el.attr("id") == Some("codeRandom"))
            .unwrap();
        assert_eq!(input.attr("value"), Some("deep-ok"));
    }
}
