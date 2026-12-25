//! The names of classes in addresses (#2008): the REST API's `/v1/{name}`, the collections of the
//! OGC API and of the map, and the classes of a search.
//!
//! A class has the same name with and without a shape of the dataset's own:
//!
//! 1. `tts:key`, which every generated node shape has. A shape of several classes gives its key
//!    to none of them.
//! 2. Without it, the class's name in the generated shapes
//!    ([`tripletrail::shapes::property_key`]): its local name as written, with a number when
//!    another class has it.

use crate::ogc::{TTS, targets_of};
use std::collections::HashMap;
use tripletrail::oxigraph::model::{Graph, NamedNode, NamedOrBlankNode, TermRef};

/// A class that a node shape targets, with its name.
pub(crate) struct Named {
    pub(crate) node: NamedOrBlankNode,
    pub(crate) class: NamedNode,
    /// Whether the node shape targets other classes too.
    pub(crate) shared: bool,
    pub(crate) name: String,
    /// The name is the class's own, not the shape's `tts:key`.
    pub(crate) own: bool,
}

/// The classes the node shapes of `shapes` target, in the order of [`targets_of`]. A name may be
/// there twice, for two shapes of a class or with one `tts:key`: the first is the one that counts.
pub(crate) fn class_names(shapes: &Graph) -> Vec<Named> {
    let key = NamedNode::new_unchecked(format!("{TTS}key"));
    let mut out: Vec<Named> = targets_of(shapes)
        .into_iter()
        .map(|(node, class, shared)| {
            let given = match shapes.object_for_subject_predicate(node.as_ref(), &key) {
                Some(TermRef::Literal(l)) if !shared => Some(l.value().to_owned()),
                _ => None,
            };
            Named {
                own: given.is_none(),
                name: given.unwrap_or_default(),
                node,
                class,
                shared,
            }
        })
        .collect();
    // The names that shapes give stay theirs, wherever they are in the order.
    let mut taken: HashMap<String, NamedNode> = HashMap::new();
    for n in out.iter().filter(|n| !n.own) {
        taken
            .entry(n.name.clone())
            .or_insert_with(|| n.class.clone());
    }
    for n in out.iter_mut().filter(|n| n.own) {
        let base = tripletrail::shapes::property_key(n.class.as_str());
        let mut name = base.clone();
        let mut number = 2;
        // Two shapes of one class both have its name.
        while taken.get(&name).is_some_and(|class| *class != n.class) {
            name = format!("{base}_{number}");
            number += 1;
        }
        taken.insert(name.clone(), n.class.clone());
        n.name = name;
    }
    out
}
