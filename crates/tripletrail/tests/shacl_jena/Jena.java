import java.io.BufferedReader;
import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.List;
import java.util.TreeSet;
import org.apache.jena.atlas.json.JSON;
import org.apache.jena.atlas.json.JsonArray;
import org.apache.jena.atlas.json.JsonObject;
import org.apache.jena.atlas.json.JsonValue;
import org.apache.jena.graph.Graph;
import org.apache.jena.graph.Node;
import org.apache.jena.riot.Lang;
import org.apache.jena.riot.RDFParser;
import org.apache.jena.riot.lang.LabelToNode;
import org.apache.jena.riot.system.ErrorHandlerFactory;
import org.apache.jena.shacl.ShaclValidator;
import org.apache.jena.shacl.Shapes;
import org.apache.jena.shacl.validation.ReportEntry;
import org.apache.jena.sparql.graph.GraphFactory;
import org.apache.jena.sparql.path.P_Link;
import org.apache.jena.sparql.path.Path;

/** Adds Apache Jena's results to the cases of cases.py: {@code Jena CASES OUTPUT}. */
public class Jena {
    static final String[][] PREFIXES = {
        {"ex", "http://example.com/"},
        {"sh", "http://www.w3.org/ns/shacl#"},
        {"xsd", "http://www.w3.org/2001/XMLSchema#"},
        {"rdf", "http://www.w3.org/1999/02/22-rdf-syntax-ns#"},
        {"rdfs", "http://www.w3.org/2000/01/rdf-schema#"},
    };

    static Graph parse(String turtle) {
        StringBuilder text = new StringBuilder();
        for (String[] p : PREFIXES) {
            text.append("@prefix ").append(p[0]).append(": <").append(p[1]).append("> .\n");
        }
        Graph g = GraphFactory.createDefaultGraph();
        RDFParser.fromString(text + turtle, Lang.TURTLE)
                .labelToNode(LabelToNode.createUseLabelAsGiven())
                .errorHandler(ErrorHandlerFactory.errorHandlerNoWarnings)
                .parse(g);
        return g;
    }

    static String iri(String iri) {
        for (String[] p : PREFIXES) {
            if (iri.startsWith(p[1])) return p[0] + ":" + iri.substring(p[1].length());
        }
        return "<" + iri + ">";
    }

    /** As `Term` in rows.rs writes it: blank nodes without a label of their own are `_`. */
    static String term(Node n) {
        if (n == null) return "";
        if (n.isURI()) return iri(n.getURI());
        if (n.isBlank()) return n.getBlankNodeLabel().matches("b\\d") ? "_:" + n.getBlankNodeLabel() : "_";
        String text = "\"" + n.getLiteralLexicalForm() + "\"";
        if (!n.getLiteralLanguage().isEmpty()) return text + "@" + n.getLiteralLanguage().toLowerCase();
        String type = iri(n.getLiteralDatatypeURI());
        return type.equals("xsd:string") ? text : text + "^^" + type;
    }

    static List<String> strings(JsonValue list) {
        List<String> out = new ArrayList<>();
        list.getAsArray().forEach(v -> out.add(v.getAsString().value()));
        return out;
    }

    static JsonArray results(Shapes shapes, List<String> data) {
        TreeSet<String> rows = new TreeSet<>();
        for (ReportEntry e : ShaclValidator.get().validate(shapes, parse(String.join("\n", data))).getEntries()) {
            Path p = e.resultPath();
            String path = p == null ? "" : p instanceof P_Link l ? iri(l.getNode().getURI()) : "path";
            String component = term(e.sourceConstraintComponent())
                    .replace("sh:", "").replace("ConstraintComponent", "");
            // A value that is the focus node itself is `=`, which keeps the file small.
            String focus = term(e.focusNode());
            String value = term(e.value());
            rows.add(String.join("\t", focus, path, value.equals(focus) ? "=" : value, component,
                    term(e.severity().level()), term(e.source())));
        }
        JsonArray out = new JsonArray();
        rows.forEach(out::add);
        return out;
    }

    public static void main(String[] args) throws Exception {
        try (BufferedReader in = Files.newBufferedReader(Paths.get(args[0]), StandardCharsets.UTF_8);
                PrintWriter out = new PrintWriter(args[1], StandardCharsets.UTF_8)) {
            for (String line; (line = in.readLine()) != null; ) {
                JsonObject c = JSON.parse(line);
                JsonArray answers = new JsonArray();
                Shapes shapes = Shapes.parse(parse(String.join("\n", strings(c.get("shapes")))));
                List<String> data = strings(c.get("data"));
                answers.add(results(shapes, data));
                for (JsonValue change : c.get("changes").getAsArray()) {
                    data.removeAll(strings(change.getAsObject().get("remove")));
                    data.addAll(strings(change.getAsObject().get("add")));
                    answers.add(results(shapes, data));
                }
                c.put("jena", answers);
                out.println(JSON.toStringFlat(c));
            }
        }
    }
}
