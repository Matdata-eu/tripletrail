//! The dataset profile (#137): classes, their properties and their paths to a geometry.

use oxigraph::io::RdfFormat;
use oxigraph::model::{NamedNode, NamedNodeRef, Term};
use tripletrail::{Engine, ProfileOptions, ReadableGraphs};

const EX: &str = "http://example.org/";

fn data() -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.org/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         @prefix skos: <http://www.w3.org/2004/02/skos/core#> .\n\
         ex:Signal rdfs:label \"Signal\"@en ; rdfs:subClassOf ex:Asset .\n\
         ex:status rdfs:label \"status\" .\n",
    );
    for i in 0..30 {
        // Signals: a direct geometry, a label, a code list and a link to a track.
        ttl.push_str(&format!(
            "ex:sig{i} a ex:Signal ; skos:prefLabel \"S{i}\"@en ; ex:status ex:status{} ;\n\
             \x20 ex:onTrack ex:track{} ; geo:hasGeometry [ geo:asWKT \"POINT({i} 1)\"^^geo:wktLiteral ] .\n",
            i % 3,
            i % 5
        ));
        if i % 2 == 0 {
            ttl.push_str(&format!("ex:sig{i} ex:height {} .\n", 3 + i));
        }
    }
    for i in 0..5 {
        // Tracks reach their geometry through a net reference (three hops).
        ttl.push_str(&format!(
            "ex:track{i} a ex:Track ; rdfs:label \"T{i}\" ; ex:netReference ex:ref{i} .\n\
             ex:ref{i} a ex:NetReference ; geo:hasGeometry ex:geom{i} .\n\
             ex:geom{i} geo:asWKT \"LINESTRING({i} 0, {i} 9)\"^^geo:wktLiteral .\n"
        ));
    }
    ttl
}

#[test]
fn profile_of_classes_properties_and_geometry_paths() {
    for engine in [Engine::new_tripletrail(), Engine::new_oxigraph().unwrap()] {
        engine.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
        let profile = engine.dataset_profile(ProfileOptions::default()).unwrap();
        assert_eq!(profile.classes_total, 3);
        let class = |name: &str| {
            profile
                .classes
                .iter()
                .find(|c| c.class.as_str() == format!("{EX}{name}"))
                .unwrap_or_else(|| panic!("{name} in {profile:?}"))
        };

        let signal = class("Signal");
        assert_eq!(
            profile.classes[0].class, signal.class,
            "most instances first"
        );
        assert_eq!((signal.instances, signal.sampled), (30, 30));
        assert_eq!(signal.label.as_deref(), Some("Signal"));
        assert_eq!(signal.superclasses[0].as_str(), format!("{EX}Asset"));
        assert_eq!(
            signal.label_properties[0].as_str(),
            "http://www.w3.org/2004/02/skos/core#prefLabel"
        );
        let prop = |name: &str| {
            signal
                .properties
                .iter()
                .find(|p| p.property.as_str().ends_with(name))
                .unwrap()
        };
        let status = prop("status");
        assert_eq!(status.label.as_deref(), Some("status"));
        assert_eq!((status.min_count, status.max_count), (1, 1));
        assert_eq!(status.distinct_values.as_ref().map(Vec::len), Some(3));
        let height = prop("height");
        assert_eq!((height.instances, height.min_count), (15, 0));
        assert!(height.datatypes[0].0.as_str().ends_with("#integer"));
        assert!(
            height.distinct_values.is_none(),
            "15 values: not a code list"
        );
        let track = prop("onTrack");
        assert_eq!(track.classes[0].0.as_str(), format!("{EX}Track"));
        assert_eq!(track.iris, 30);
        let label = prop("prefLabel");
        assert_eq!(label.languages[0], ("en".to_owned(), 30));
        // The direct geometry, through a blank node; and through the track too, longer.
        let geometry = &signal.geometries[0];
        assert_eq!(
            geometry
                .path
                .iter()
                .map(|p| p.as_str().rsplit(['#', '/']).next().unwrap())
                .collect::<Vec<_>>(),
            ["hasGeometry", "asWKT"]
        );
        assert_eq!(geometry.instances, 20, "path-searched instances");
        assert_eq!(geometry.types, [("POINT".to_owned(), 20)]);

        let track = class("Track");
        let path: Vec<&str> = track.geometries[0]
            .path
            .iter()
            .map(|p| p.as_str().rsplit(['#', '/']).next().unwrap())
            .collect();
        assert_eq!(path, ["netReference", "hasGeometry", "asWKT"]);
        assert_eq!(track.geometries[0].types[0].0, "LINESTRING");
        assert_eq!(
            track.label_properties[0].as_str(),
            "http://www.w3.org/2000/01/rdf-schema#label"
        );
    }
}

#[test]
fn profile_options_bound_the_work_and_the_profile_is_kept() {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
    let small = ProfileOptions {
        sample: 4,
        path_sample: 2,
        max_classes: 1,
    };
    let profile = engine.dataset_profile(small).unwrap();
    assert_eq!(profile.classes.len(), 1);
    assert_eq!(profile.classes_total, 3);
    assert_eq!(profile.classes[0].sampled, 4);
    assert_eq!(profile.classes[0].geometries[0].instances, 2);
    // Kept until the data changes.
    let again = engine.dataset_profile(small).unwrap();
    assert!(std::sync::Arc::ptr_eq(&profile, &again));
    engine
        .update("INSERT DATA { <http://example.org/x> a <http://example.org/Track> }")
        .unwrap();
    let after = engine.dataset_profile(small).unwrap();
    assert!(!std::sync::Arc::ptr_eq(&profile, &after));
}

#[test]
fn a_hub_is_read_up_to_the_cap_and_a_cancelled_profile_stops() {
    // One instance with more links than are read per node: its counts are a lower bound.
    let mut ttl = String::from("@prefix ex: <http://example.org/> .\nex:hub a ex:Hub .\n");
    for i in 0..tripletrail::MAX_LINKS_PER_NODE + 100 {
        ttl.push_str(&format!("ex:hub ex:member ex:m{i} .\n"));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let profile = engine.dataset_profile(ProfileOptions::default()).unwrap();
    let member = profile.classes[0]
        .properties
        .iter()
        .find(|p| p.property.as_str().ends_with("member"))
        .unwrap();
    assert!(member.max_count < tripletrail::MAX_LINKS_PER_NODE as u64);
    assert!(member.max_count > 3000, "{}", member.max_count);

    let token = oxigraph::sparql::CancellationToken::new();
    token.cancel();
    let fresh = Engine::new_tripletrail();
    fresh.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
    let cancelled = fresh.with_cancellation_token(token);
    assert!(
        cancelled
            .dataset_profile(ProfileOptions::default())
            .is_err()
    );
    // Nothing half-made was kept.
    assert!(fresh.dataset_profile(ProfileOptions::default()).is_ok());
}

/// A class larger than the sample (#1293): a property with one value on every instance is
/// known to have at most one (`max_count_all`), and the generated shape says `sh:maxCount 1`;
/// one with two values on an instance past the sample is not; a triple in two graphs is one
/// value.
#[test]
fn one_value_per_instance_is_known_past_the_sample() {
    let mut nq = String::new();
    for i in 0..300 {
        let s = format!("<{EX}item{i}>");
        nq.push_str(&format!(
            "{s} <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <{EX}Item> .\n"
        ));
        nq.push_str(&format!(
            "{s} <{EX}number> \"{i}\"^^<http://www.w3.org/2001/XMLSchema#integer> .\n"
        ));
        nq.push_str(&format!("{s} <{EX}code> \"c{i}\" .\n"));
        if i == 250 {
            // Past the sample of 200: a second code.
            nq.push_str(&format!("{s} <{EX}code> \"d{i}\" .\n"));
        }
        if i == 260 {
            // The same number again, in another graph: still one value.
            nq.push_str(&format!(
                "{s} <{EX}number> \"{i}\"^^<http://www.w3.org/2001/XMLSchema#integer> <{EX}g2> .\n"
            ));
        }
    }
    for (n, engine) in [Engine::new_tripletrail(), Engine::new_oxigraph().unwrap()]
        .into_iter()
        .enumerate()
    {
        engine.load(RdfFormat::NQuads, nq.as_bytes()).unwrap();
        let profile = engine.dataset_profile(ProfileOptions::default()).unwrap();
        let item = &profile.classes[0];
        assert_eq!((item.instances, item.sampled), (300, 200));
        let property = |name: &str| {
            item.properties
                .iter()
                .find(|p| p.property.as_str() == format!("{EX}{name}"))
                .unwrap()
        };
        assert_eq!(property("number").max_count, 1);
        assert_eq!(property("number").max_count_all, Some(1));
        // The sample is the first 200 in the store's order: on tripletrail's, the first loaded,
        // so it misses the second code. Either way the code is not known to have one value.
        if n == 0 {
            assert_eq!(property("code").max_count, 1, "a sample without item250");
        }
        assert_eq!(property("code").max_count_all, None);
        // The generated shape: sh:maxCount 1 for the number, none for the code.
        let g = tripletrail::shapes::generate(&profile);
        let max_count = |name: &str| {
            let path = NamedNode::new_unchecked(format!("{EX}{name}"));
            let shape = g
                .subjects_for_predicate_object(
                    NamedNodeRef::new_unchecked("http://www.w3.org/ns/shacl#path"),
                    path.as_ref(),
                )
                .next()
                .unwrap();
            g.object_for_subject_predicate(
                shape,
                NamedNodeRef::new_unchecked("http://www.w3.org/ns/shacl#maxCount"),
            )
            .map(|o| o.to_string())
        };
        assert_eq!(
            max_count("number").as_deref(),
            Some("\"1\"^^<http://www.w3.org/2001/XMLSchema#integer>")
        );
        assert_eq!(max_count("code"), None);
    }
}

/// The code list of a class larger than the sample has the codes that only other instances use
/// (#2421): in `sh:in` they are no violation. Of another class or a graph the caller may not
/// read, no value is listed; and a list with too many values in the whole class is none.
#[test]
fn a_code_list_has_the_codes_past_the_sample() {
    let mut nq = String::new();
    let a = "<http://www.w3.org/1999/02/22-rdf-syntax-ns#type>";
    for i in 0..1000 {
        let s = format!("<{EX}valve{i:04}>");
        let status = match i {
            700 | 800 | 900 => "broken",
            _ => ["used", "unused", "planned"][i % 3],
        };
        nq.push_str(&format!("{s} {a} <{EX}Valve> .\n"));
        nq.push_str(&format!("{s} <{EX}status> \"{status}\" .\n"));
        nq.push_str(&format!("{s} <{EX}shared> <{EX}k{}> .\n", i / 400));
        // Two values in the first 200, a hundred in all.
        nq.push_str(&format!("{s} <{EX}batch> \"b{}\" .\n", i / 100));
        nq.push_str(&format!("{s} <{EX}lot> \"l{}\" .\n", i / 10));
    }
    // A code in a graph of its own, and a code of a resource of another class.
    nq.push_str(&format!(
        "<{EX}valve0950> <{EX}status> \"secret\" <{EX}hidden> .\n\
         <{EX}pump> {a} <{EX}Pump> .\n<{EX}pump> <{EX}status> \"leaking\" .\n"
    ));
    // A much larger class with the property `shared`, so it is looked up per valve.
    let mut larger = nq.clone();
    for i in 0..5000 {
        larger.push_str(&format!(
            "<{EX}pipe{i}> {a} <{EX}Pipe> .\n<{EX}pipe{i}> <{EX}shared> <{EX}p{i}> .\n"
        ));
    }
    for (data, engine) in [
        (&nq, Engine::new_tripletrail()),
        (&larger, Engine::new_tripletrail()),
        (&nq, Engine::new_oxigraph().unwrap()),
    ] {
        engine.load(RdfFormat::NQuads, data.as_bytes()).unwrap();
        let readable = ReadableGraphs {
            default_graph: true,
            ..ReadableGraphs::default()
        };
        for (readable, codes) in [
            (None, vec!["broken", "planned", "secret", "unused", "used"]),
            (Some(&readable), vec!["broken", "planned", "unused", "used"]),
        ] {
            let profile = engine
                .dataset_profile_of(ProfileOptions::default(), readable, None)
                .unwrap();
            let valve = profile
                .classes
                .iter()
                .find(|c| c.class.as_str() == format!("{EX}Valve"))
                .unwrap();
            assert_eq!((valve.instances, valve.sampled), (1000, 200));
            let values = |name: &str| {
                let p = valve
                    .properties
                    .iter()
                    .find(|p| p.property.as_str() == format!("{EX}{name}"))
                    .unwrap();
                assert_eq!(p.distinct_values_all, p.distinct_values.is_some());
                p.distinct_values.as_ref().map(|values| {
                    values
                        .iter()
                        .map(|v| match v {
                            Term::Literal(l) => l.value().to_owned(),
                            v => v.to_string(),
                        })
                        .collect::<Vec<_>>()
                })
            };
            assert_eq!(values("status").unwrap(), codes);
            assert_eq!(values("shared").unwrap().len(), 3);
            assert_eq!(values("batch").unwrap().len(), 10);
            assert_eq!(values("lot"), None);
            let shapes = tripletrail::shapes::generate(&profile).to_string();
            assert!(shapes.contains("\"broken\""), "{shapes}");
        }
    }
}

/// A write that gives one instance a second value, after the profile (#1293): the next
/// profile no longer says one value, also while the write is not yet in the store's indexes.
#[test]
fn a_second_value_written_later_is_seen() {
    let mut nt = String::new();
    for i in 0..300 {
        nt.push_str(&format!(
            "<{EX}item{i:03}> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <{EX}Item> ; <{EX}code> \"c{i}\" .\n"
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, nt.as_bytes()).unwrap();
    let code = |engine: &Engine| {
        let profile = engine.dataset_profile(ProfileOptions::default()).unwrap();
        profile.classes[0]
            .properties
            .iter()
            .find(|p| p.property.as_str() == format!("{EX}code"))
            .unwrap()
            .max_count_all
    };
    assert_eq!(code(&engine), Some(1));
    engine
        .update(&format!(
            "INSERT DATA {{ <{EX}item299> <{EX}code> \"again\" }}"
        ))
        .unwrap();
    assert_eq!(code(&engine), None);
    // A second value on a resource of another class does not count.
    let other = Engine::new_tripletrail();
    other.load(RdfFormat::Turtle, nt.as_bytes()).unwrap();
    other
        .update(&format!(
            "INSERT DATA {{ <{EX}thing> a <{EX}Thing> ; <{EX}code> \"a\", \"b\" }}"
        ))
        .unwrap();
    assert_eq!(code(&other), Some(1));
}

/// A property shared with a much larger class (#1293): the small class's instances are
/// looked up one by one rather than the property read in full, with the same answers.
#[test]
fn a_property_shared_with_a_larger_class_is_looked_up_per_instance() {
    let mut nt = String::new();
    for i in 0..3000 {
        nt.push_str(&format!(
            "<{EX}big{i:04}> a <{EX}Big> ; <{EX}name> \"b{i}\" .\n"
        ));
    }
    for i in 0..250 {
        nt.push_str(&format!(
            "<{EX}one{i:03}> a <{EX}One> ; <{EX}name> \"o{i}\" .\n\
             <{EX}two{i:03}> a <{EX}Two> ; <{EX}name> \"t{i}\" .\n"
        ));
    }
    // A second name on the last of the Twos.
    nt.push_str(&format!("<{EX}two249> <{EX}name> \"again\" .\n"));
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, nt.as_bytes()).unwrap();
    let profile = engine.dataset_profile(ProfileOptions::default()).unwrap();
    let name = |class: &str| {
        profile
            .classes
            .iter()
            .find(|c| c.class.as_str() == format!("{EX}{class}"))
            .unwrap()
            .properties
            .iter()
            .find(|p| p.property.as_str() == format!("{EX}name"))
            .unwrap()
            .max_count_all
    };
    assert_eq!(name("Big"), Some(1));
    assert_eq!(name("One"), Some(1));
    assert_eq!(name("Two"), None);
}

/// #1815: a class of geometries is told from a class of features that are geometries: each of
/// its instances is another resource's, or not all are.
#[test]
fn geometries_of_other_resources_are_told_from_features() {
    for engine in [Engine::new_oxigraph().unwrap(), Engine::new_tripletrail()] {
        let ttl = "@prefix ex: <http://example.org/> .
            @prefix geo: <http://www.opengis.net/ont/geosparql#> .
            @prefix sf: <http://www.opengis.net/ont/sf#> .
            ex:a1 a ex:Address ; geo:hasGeometry [ a geo:Geometry ; geo:asWKT \"POINT(4 50)\"^^geo:wktLiteral ] .
            ex:a2 a ex:Address ; geo:defaultGeometry ex:g2 .
            ex:g2 a geo:Geometry ; geo:asWKT \"POINT(4 51)\"^^geo:wktLiteral .
            ex:p1 a sf:Point ; geo:asWKT \"POINT(4 50)\"^^geo:wktLiteral .
            ex:a1 geo:hasGeometry ex:l1 .
            ex:l1 a sf:LineString ; geo:asWKT \"LINESTRING(4 50, 4 51)\"^^geo:wktLiteral .
            ex:l2 a sf:LineString ; geo:asWKT \"LINESTRING(4 50, 4 51)\"^^geo:wktLiteral .
            ex:route ex:via ex:l2 .";
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let profile = engine.dataset_profile(ProfileOptions::default()).unwrap();
        let mut nodes: Vec<(&str, bool)> = profile
            .classes
            .iter()
            .map(|c| {
                let name = c.class.as_str().rsplit(['#', '/']).next().unwrap();
                (name, c.geometry_nodes)
            })
            .collect();
        nodes.sort_unstable();
        assert_eq!(
            nodes,
            [
                ("Address", false),
                ("Geometry", true),
                ("LineString", false),
                ("Point", false)
            ]
        );
    }
}

/// #1815: a link in a graph that the reader may not read holds no geometry for them.
#[test]
fn geometry_nodes_are_told_in_the_graphs_read() {
    let engine = Engine::new_tripletrail();
    engine
        .update(
            "PREFIX ex: <http://example.org/> PREFIX geo: <http://www.opengis.net/ont/geosparql#>
             INSERT DATA {
               GRAPH ex:shapes { ex:g1 a geo:Geometry . ex:g2 a geo:Geometry . ex:b geo:hasGeometry ex:g2 }
               GRAPH ex:links { ex:a geo:hasGeometry ex:g1 } }",
        )
        .unwrap();
    let nodes = |graphs: &[&str]| {
        let readable = ReadableGraphs {
            default_graph: false,
            named: graphs
                .iter()
                .map(|g| NamedNode::new_unchecked(format!("{EX}{g}")))
                .collect(),
        };
        let options = ProfileOptions::default();
        let profile = engine.dataset_profile_of(options, Some(&readable), None);
        profile.unwrap().classes[0].geometry_nodes
    };
    assert!(nodes(&["shapes", "links"]));
    assert!(!nodes(&["shapes"]));
}

/// #2065: a blank node whose feature the reader may not see is no record, so it keeps no class of
/// geometries; blank nodes that nothing holds at all do, for they are the data's own.
#[test]
fn blank_geometries_of_hidden_features_keep_no_class() {
    let engine = Engine::new_tripletrail();
    engine
        .update(
            "PREFIX ex: <http://example.org/> PREFIX geo: <http://www.opengis.net/ont/geosparql#>
             INSERT DATA {
               GRAPH ex:g { ex:a geo:hasGeometry _:a . _:a a geo:Geometry . _:b a geo:Geometry }
               GRAPH ex:hidden { ex:b geo:hasGeometry _:b }
               GRAPH ex:loose { _:c a geo:Geometry } }",
        )
        .unwrap();
    let nodes = |graph: &str| {
        let readable = ReadableGraphs {
            default_graph: false,
            named: vec![NamedNode::new_unchecked(format!("{EX}{graph}"))],
        };
        let options = ProfileOptions::default();
        let profile = engine.dataset_profile_of(options, Some(&readable), None);
        profile.unwrap().classes[0].geometry_nodes
    };
    assert!(nodes("g"));
    assert!(!nodes("loose"));
}
