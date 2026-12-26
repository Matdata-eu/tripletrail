//! The RDF/XML and SPARQL XML results parsers (vendored oxrdfxml and sparesults on
//! quick-xml 0.41, #133): entity references in text, and inputs that took quadratic time or
//! unbounded memory with quick-xml 0.37 (RUSTSEC-2026-0194, RUSTSEC-2026-0195).

use oxigraph::io::{RdfFormat, RdfParser, RdfSerializer};
use oxigraph::model::dataset::CanonicalizationAlgorithm;
use oxigraph::model::{Graph, Literal, Term, Triple};
use oxigraph::sparql::results::{
    QueryResultsFormat, QueryResultsParser, ReaderQueryResultsParserOutput,
};
use std::time::{Duration, Instant};

fn rdf_xml(input: &str) -> Result<Vec<Triple>, String> {
    RdfParser::from_format(RdfFormat::RdfXml)
        .for_reader(input.as_bytes())
        .map(|q| q.map(Triple::from).map_err(|e| e.to_string()))
        .collect()
}

fn object(input: &str) -> Term {
    let triples = rdf_xml(input).unwrap();
    assert_eq!(triples.len(), 1, "{triples:?}");
    triples[0].object.clone()
}

const HEAD: &str = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:ex="http://example.com/">"#;

#[test]
fn entity_references_in_text_are_part_of_the_literal() {
    let input = format!(
        "{HEAD}<rdf:Description rdf:about=\"http://example.com/s\"><ex:p>  a &amp; b &#x41;&#66; &lt;c&gt;  </ex:p></rdf:Description></rdf:RDF>"
    );
    assert_eq!(
        object(&input),
        Literal::new_simple_literal("  a & b AB <c>  ").into()
    );
}

#[test]
fn text_with_cdata_and_references_is_one_literal() {
    let input = format!(
        "{HEAD}<rdf:Description rdf:about=\"http://example.com/s\"><ex:p>x<![CDATA[<y>]]>&amp;z</ex:p></rdf:Description></rdf:RDF>"
    );
    assert_eq!(object(&input), Literal::new_simple_literal("x<y>&z").into());
}

#[test]
fn doctype_entities_resolve_in_text_and_attributes() {
    let input = r#"<?xml version="1.0"?>
<!DOCTYPE rdf:RDF [<!ENTITY ex "http://example.com/"> <!ENTITY name "Al &amp; Bo">]>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:ex="http://example.com/">
  <rdf:Description rdf:about="&ex;s"><ex:p>&name;!</ex:p></rdf:Description>
</rdf:RDF>"#;
    let triples = rdf_xml(input).unwrap();
    assert_eq!(triples.len(), 1);
    assert_eq!(triples[0].subject.to_string(), "<http://example.com/s>");
    assert_eq!(
        triples[0].object,
        Literal::new_simple_literal("Al & Bo!").into()
    );
}

#[test]
fn an_unknown_entity_is_an_error() {
    let input = format!(
        "{HEAD}<rdf:Description rdf:about=\"http://example.com/s\"><ex:p>&nope;</ex:p></rdf:Description></rdf:RDF>"
    );
    assert!(rdf_xml(&input).is_err());
}

#[test]
fn nested_entities_are_capped() {
    // Each level is ten copies of the one before: 10^9 bytes at the last level.
    let mut doctype = String::from("<!ENTITY e0 \"lollollol\">");
    for i in 1..=9 {
        let prev = format!("&e{};", i - 1);
        doctype.push_str(&format!("<!ENTITY e{i} \"{}\">", prev.repeat(10)));
    }
    let input = format!(
        "<?xml version=\"1.0\"?><!DOCTYPE rdf:RDF [{doctype}]>{HEAD}<rdf:Description rdf:about=\"http://example.com/s\"><ex:p>&e9;</ex:p></rdf:Description></rdf:RDF>"
    );
    let started = Instant::now();
    let error = rdf_xml(&input).unwrap_err();
    assert!(error.contains("longer than"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// #2251: a literal without content, written open and closed, self-closing, or with a comment.
#[test]
fn an_empty_xml_literal_is_one() {
    for content in [
        r#"<ex:p rdf:parseType="Literal"></ex:p>"#,
        r#"<ex:p rdf:parseType="Literal"/>"#,
        r#"<ex:p rdf:parseType="Literal"><!-- none --></ex:p>"#,
    ] {
        let input = format!(
            r#"{HEAD}<rdf:Description rdf:about="http://example.com/s">{content}<ex:n>1</ex:n></rdf:Description></rdf:RDF>"#
        );
        let triples = rdf_xml(&input).unwrap();
        assert_eq!(triples.len(), 2, "{content}");
        assert_eq!(
            triples[0].object,
            Literal::new_typed_literal("", oxigraph::model::vocab::rdf::XML_LITERAL).into(),
            "{content}"
        );
    }
}

/// #2259: an empty `xml:lang` switches off the language of what is around it, on a property, on
/// a node with its property attributes, and on the root.
#[test]
fn an_empty_language_is_none() {
    let plain = Term::from(Literal::new_simple_literal("AB-12"));
    let dutch = Term::from(Literal::new_language_tagged_literal_unchecked(
        "AB-12", "nl",
    ));
    let in_dutch = HEAD.replace("<rdf:RDF ", r#"<rdf:RDF xml:lang="nl" "#);
    let of_none = HEAD.replace("<rdf:RDF ", r#"<rdf:RDF xml:lang="" "#);
    let about = r#"rdf:about="http://example.com/s""#;
    for (head, node, expected) in [
        (
            &in_dutch,
            format!("<rdf:Description {about}><ex:p>AB-12</ex:p></rdf:Description>"),
            &dutch,
        ),
        (
            &in_dutch,
            format!(r#"<rdf:Description {about}><ex:p xml:lang="">AB-12</ex:p></rdf:Description>"#),
            &plain,
        ),
        (
            &in_dutch,
            format!(r#"<rdf:Description {about} xml:lang=""><ex:p>AB-12</ex:p></rdf:Description>"#),
            &plain,
        ),
        (
            &in_dutch,
            format!(r#"<rdf:Description {about} xml:lang="" ex:p="AB-12"/>"#),
            &plain,
        ),
        (
            &in_dutch,
            format!(
                r#"<rdf:Description {about} xml:lang=""><ex:p xml:lang="nl">AB-12</ex:p></rdf:Description>"#
            ),
            &dutch,
        ),
        (
            &of_none,
            format!("<rdf:Description {about}><ex:p>AB-12</ex:p></rdf:Description>"),
            &plain,
        ),
    ] {
        assert_eq!(
            &object(&format!("{head}{node}</rdf:RDF>")),
            expected,
            "{node}"
        );
    }
}

#[test]
fn many_attributes_parse_in_linear_time() {
    // RUSTSEC-2026-0194: checking a start tag for duplicate attribute names was quadratic.
    let attributes: String = (0..40_000).map(|i| format!(" ex:a{i}=\"{i}\"")).collect();
    let input = format!(
        "{HEAD}<rdf:Description rdf:about=\"http://example.com/s\"{attributes}/></rdf:RDF>"
    );
    let started = Instant::now();
    assert_eq!(rdf_xml(&input).unwrap().len(), 40_000);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
}

fn xml_results(input: &str) -> Vec<Vec<Option<Term>>> {
    let ReaderQueryResultsParserOutput::Solutions(solutions) =
        QueryResultsParser::from_format(QueryResultsFormat::Xml)
            .for_reader(input.as_bytes())
            .unwrap()
    else {
        panic!("solutions expected")
    };
    solutions
        .map(|s| {
            let s = s.unwrap();
            s.values().to_vec()
        })
        .collect()
}

/// Entity references are read, a literal's text is kept whole with the whitespace at its ends
/// (#1455), and the text of an IRI is trimmed.
#[test]
fn xml_results_keep_entity_references_and_a_literals_whitespace() {
    let input = r#"<?xml version="1.0"?>
<sparql xmlns="http://www.w3.org/2005/sparql-results#">
  <head><variable name="a"/><variable name="b"/><variable name="c"/></head>
  <results>
    <result>
      <binding name="a"><literal>
        a &amp; b &lt;c&gt;
      </literal></binding>
      <binding name="b"><uri>
        http://example.com/?x=1&amp;y=2
      </uri></binding>
      <binding name="c"><literal>&#32;kept </literal></binding>
    </result>
  </results>
</sparql>"#;
    assert_eq!(
        xml_results(input),
        [[
            Some(Literal::new_simple_literal("\n        a & b <c>\n      ").into()),
            Some(
                oxigraph::model::NamedNode::new("http://example.com/?x=1&y=2")
                    .unwrap()
                    .into()
            ),
            Some(Literal::new_simple_literal(" kept ").into()),
        ]]
    );
}

#[test]
fn xml_boolean_results_parse() {
    let input = r#"<?xml version="1.0"?>
<sparql xmlns="http://www.w3.org/2005/sparql-results#"><head/>
  <boolean> true </boolean>
</sparql>"#;
    let output = QueryResultsParser::from_format(QueryResultsFormat::Xml)
        .for_reader(input.as_bytes())
        .unwrap();
    assert!(matches!(
        output,
        ReaderQueryResultsParserOutput::Boolean(true)
    ));
}

/// The XML literal that `content` is read as, within a document that declares prefixes of its
/// own.
fn xml_literal(content: &str) -> String {
    let input = format!(
        r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:ex="http://example.com/" xmlns:unused="http://example.com/unused#"><rdf:Description rdf:about="http://example.com/s"><ex:p rdf:parseType="Literal">{content}</ex:p></rdf:Description></rdf:RDF>"#
    );
    let Term::Literal(literal) = object(&input) else {
        panic!("not a literal: {input}")
    };
    assert_eq!(literal.datatype(), oxigraph::model::vocab::rdf::XML_LITERAL);
    literal.value().to_owned()
}

/// #2081: an XML literal declares the namespaces it uses, where it first uses them, and none of
/// the others that the document declares.
#[test]
fn an_xml_literal_declares_only_the_namespaces_it_uses() {
    for (content, expected) in [
        ("<b>x</b>", "<b>x</b>"),
        ("a <br/> it's \"b\"", "a <br></br> it's \"b\""),
        (
            "<ex:i>x</ex:i><ex:i/>",
            r#"<ex:i xmlns:ex="http://example.com/">x</ex:i><ex:i xmlns:ex="http://example.com/"></ex:i>"#,
        ),
        // Declared once for the elements within, also for an attribute's prefix.
        (
            r#"<ex:a><ex:b ex:c="1"/></ex:a>"#,
            r#"<ex:a xmlns:ex="http://example.com/"><ex:b ex:c="1"></ex:b></ex:a>"#,
        ),
        (
            r#"<a ex:c="1" b="2" xml:lang="en"/>"#,
            r#"<a xmlns:ex="http://example.com/" b="2" ex:c="1" xml:lang="en"></a>"#,
        ),
        // Declared within the literal: moved to where it is used, dropped where it is not.
        (
            r#"<a xmlns:n="http://example.com/n"><n:b/><c/></a>"#,
            r#"<a><n:b xmlns:n="http://example.com/n"></n:b><c></c></a>"#,
        ),
        // A default namespace that is undone further in, and back again.
        (
            r#"<a xmlns="http://example.com/n"><b xmlns=""><c/></b><d/></a>"#,
            r#"<a xmlns="http://example.com/n"><b xmlns=""><c></c></b><d></d></a>"#,
        ),
        // The same prefix for another namespace.
        (
            r#"<ex:a><ex:b xmlns:ex="http://example.com/n"/><ex:c/></ex:a>"#,
            r#"<ex:a xmlns:ex="http://example.com/"><ex:b xmlns:ex="http://example.com/n"></ex:b><ex:c></ex:c></ex:a>"#,
        ),
    ] {
        assert_eq!(xml_literal(content), expected, "{content}");
    }
}

fn to_rdf_xml(triples: &[Triple]) -> std::io::Result<String> {
    let mut writer = RdfSerializer::from_format(RdfFormat::RdfXml).for_writer(Vec::new());
    for triple in triples {
        writer.serialize_triple(triple)?;
    }
    Ok(String::from_utf8(writer.finish()?).unwrap())
}

fn triples(turtle: &str) -> Vec<Triple> {
    RdfParser::from_format(RdfFormat::Turtle)
        .for_reader(turtle.as_bytes())
        .map(|q| Triple::from(q.unwrap()))
        .collect()
}

/// #2086: every blank node label becomes an XML name, a different one for each label.
#[test]
fn blank_nodes_survive_rdf_xml() {
    let input = triples(
        "@prefix ex: <http://example.com/> .
         _:03c2 ex:p _:x03c2 . _:x03c2 ex:p _:a.b-c . _:a.b-c ex:p _:0-a . _:0-a ex:q _:03c2 .
         ex:s ex:t <<( _:1 ex:p _:2 )>> . _:1 a ex:C . _:2 a ex:D .",
    );
    let xml = to_rdf_xml(&input).unwrap();
    let mut before = Graph::from_iter(&input);
    let mut after = Graph::from_iter(&rdf_xml(&xml).unwrap_or_else(|e| panic!("{e}\n{xml}")));
    before.canonicalize(CanonicalizationAlgorithm::Unstable);
    after.canonicalize(CanonicalizationAlgorithm::Unstable);
    assert_eq!(before, after, "{xml}");
}

/// #2052: what RDF/XML has no way to write is an error that names it, not a broken file.
#[test]
fn rdf_xml_refuses_what_it_cannot_write() {
    for (turtle, message) in [
        (
            "<http://example.com/s> <http://example.com/12> 1 .",
            "RDF/XML cannot write the predicate <http://example.com/12>: it does not end in an XML name",
        ),
        (
            "<http://example.com/s> <http://example.com/> 1 .",
            "RDF/XML cannot write the predicate <http://example.com/>: it does not end in an XML name",
        ),
        (
            "<http://example.com/s> <http://www.w3.org/2000/xmlns/a> 1 .",
            "RDF/XML cannot write the predicate <http://www.w3.org/2000/xmlns/a>: XML reserves its namespace",
        ),
        (
            "<http://example.com/s> <http://example.com/t> <<( <http://example.com/s> <http://example.com/12> 1 )>> .",
            "RDF/XML cannot write the predicate <http://example.com/12>: it does not end in an XML name",
        ),
        (
            "<http://example.com/s> <http://example.com/p> \"a\\u0001\" .",
            "RDF/XML cannot write a value of <http://example.com/p>: XML does not allow the character U+0001",
        ),
    ] {
        let error = to_rdf_xml(&triples(turtle)).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(error.to_string(), message);
    }
    // A class without an XML name is written as a property.
    let input =
        triples("<http://example.com/s> a <http://example.com/12> , <http://example.com/C> .");
    let xml = to_rdf_xml(&input).unwrap();
    assert_eq!(rdf_xml(&xml).unwrap(), input, "{xml}");
}
