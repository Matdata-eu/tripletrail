//! A pattern whose intermediate rows take more than one id join may is joined in parts
//! (#340): the same rows as one join, one part of a variable's values at a time. A test file
//! of its own, as the join budget is the whole process's.

use oxigraph::io::RdfFormat;
use oxigraph::model::{NamedNode, TermRef};
use tripletrail_store::{GraphSelector, IdSlot, IdTriple, Store, TermId, with_join_memory};

fn id(snap: &tripletrail_store::Snapshot, iri: &str) -> TermId {
    let n = NamedNode::new(iri).unwrap();
    snap.term_id(TermRef::NamedNode(n.as_ref())).unwrap()
}

#[test]
fn a_join_in_parts_has_the_rows_of_one_join() {
    let store = Store::new();
    // 2000 features, each with a geometry and a name; a feature of another class.
    let mut data = String::new();
    for i in 0..2000 {
        data.push_str(&format!(
            "<urn:f{i}> a <urn:C> ; <urn:geom> <urn:g{i}> . <urn:g{i}> <urn:wkt> \"{i}\" .\n"
        ));
    }
    data.push_str("<urn:x> a <urn:D> ; <urn:geom> <urn:gx> . <urn:gx> <urn:wkt> \"x\" .\n");
    store.bulk_load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    let snap = store.snapshot();
    let ty = id(&snap, "http://www.w3.org/1999/02/22-rdf-syntax-ns#type");
    // ?w first, as a spatial join's side has it: ?f a C ; geom ?g . ?g wkt ?w
    let triples = [
        IdTriple {
            s: IdSlot::Var(1),
            p: IdSlot::Const(ty),
            o: IdSlot::Const(id(&snap, "urn:C")),
        },
        IdTriple {
            s: IdSlot::Var(1),
            p: IdSlot::Const(id(&snap, "urn:geom")),
            o: IdSlot::Var(2),
        },
        IdTriple {
            s: IdSlot::Var(2),
            p: IdSlot::Const(id(&snap, "urn:wkt")),
            o: IdSlot::Var(0),
        },
    ];
    let sorted = |rows: tripletrail_store::IdRows| {
        let mut r: Vec<Vec<u64>> = rows
            .rows()
            .map(|r| r.iter().map(|t| t.0).collect())
            .collect();
        r.sort();
        r
    };
    let none = || false;
    let whole = sorted(
        snap.join_ids(&triples, 3, GraphSelector::Default, &none)
            .unwrap(),
    );
    assert_eq!(whole.len(), 2000);
    // 16 KiB: 2048 ids, below the 6000 of the rows.
    with_join_memory(16 << 10, || {
        assert!(
            snap.join_ids(&triples, 3, GraphSelector::Default, &none)
                .is_none()
        );
        let parts = snap
            .join_ids_in_parts(&triples, 3, GraphSelector::Default, &none)
            .unwrap();
        assert_eq!(sorted(parts), whole);
        // Handed over part by part: `usize::MAX` values take parts within the join memory
        // (#811), each a quarter of it at most; a number of values takes parts of as many.
        for (values, most) in [(usize::MAX, 512), (100, 300)] {
            let (mut rows, mut parts) = (Vec::new(), 0);
            let done = snap.join_ids_each_part(
                &triples,
                3,
                GraphSelector::Default,
                &none,
                values,
                &mut |part| {
                    assert!(part.ids.len() <= most, "{values}: {}", part.ids.len());
                    rows.extend_from_slice(&part.ids);
                    parts += 1;
                    true
                },
            );
            assert_eq!(done, Some(true));
            assert!(parts > 1, "{values}: {parts} parts");
            let rows = tripletrail_store::IdRows {
                width: 3,
                ids: rows,
            };
            assert_eq!(sorted(rows), whole);
        }
        // Cancelled: none.
        assert!(
            snap.join_ids_in_parts(&triples, 3, GraphSelector::Default, &|| true)
                .is_none()
        );
        // A cross product of the features with themselves: none, parts would not help.
        let cross = [
            triples[0],
            IdTriple {
                s: IdSlot::Var(2),
                p: IdSlot::Const(ty),
                o: IdSlot::Const(id(&snap, "urn:C")),
            },
        ];
        assert!(
            snap.join_ids_in_parts(&cross, 3, GraphSelector::Default, &none)
                .is_none()
        );
    });
}

#[test]
fn a_part_that_gives_up_is_read_again_in_halves() {
    // #340: on a bulk-loaded store, a few features with two geometries made each part's join
    // give up (its rows a little more than the part was sized for), and so the whole side.
    let store = Store::new();
    let mut data = String::new();
    for i in 0..2000 {
        data.push_str(&format!(
            "<urn:f{i}> a <urn:C> ; <urn:geom> <urn:g{i}> . <urn:g{i}> <urn:wkt> \"{i}\" .\n"
        ));
        if i % 50 == 7 {
            data.push_str(&format!(
                "<urn:f{i}> <urn:geom> <urn:h{i}> . <urn:h{i}> <urn:wkt> \"h{i}\" .\n"
            ));
        }
    }
    store.bulk_load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    let snap = store.snapshot();
    let ty = id(&snap, "http://www.w3.org/1999/02/22-rdf-syntax-ns#type");
    let triples = [
        IdTriple {
            s: IdSlot::Var(1),
            p: IdSlot::Const(ty),
            o: IdSlot::Const(id(&snap, "urn:C")),
        },
        IdTriple {
            s: IdSlot::Var(1),
            p: IdSlot::Const(id(&snap, "urn:geom")),
            o: IdSlot::Var(2),
        },
        IdTriple {
            s: IdSlot::Var(2),
            p: IdSlot::Const(id(&snap, "urn:wkt")),
            o: IdSlot::Var(0),
        },
    ];
    let none = || false;
    let mut whole = snap
        .join_ids(&triples, 3, GraphSelector::Default, &none)
        .unwrap()
        .ids;
    assert_eq!(whole.len(), 3 * 2040);
    whole.sort();
    // 16 KiB: 2048 ids. All 2000 values in one part give up; halves of them don't.
    with_join_memory(16 << 10, || {
        let (mut ids, mut parts) = (Vec::new(), 0);
        let done = snap.join_ids_each_part(
            &triples,
            3,
            GraphSelector::Default,
            &none,
            2000,
            &mut |part| {
                ids.extend_from_slice(&part.ids);
                parts += 1;
                true
            },
        );
        assert_eq!(done, Some(true));
        assert!(parts > 1, "{parts} parts");
        ids.sort();
        assert_eq!(ids, whole);
        // The side as one: the same rows.
        let mut all = snap
            .join_ids_in_parts(&triples, 3, GraphSelector::Default, &none)
            .unwrap()
            .ids;
        all.sort();
        assert_eq!(all, whole);
    });
}
