import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.TreeSet;
import java.util.stream.IntStream;
import org.apache.jena.atlas.json.JSON;
import org.apache.jena.atlas.json.JsonArray;
import org.apache.jena.atlas.json.JsonObject;
import org.apache.jena.atlas.json.JsonValue;
import org.apache.jena.graph.Node;
import org.apache.jena.graph.Triple;
import org.apache.jena.query.Dataset;
import org.apache.jena.query.DatasetFactory;
import org.apache.jena.query.QueryExecution;
import org.apache.jena.query.ReadWrite;
import org.apache.jena.query.ResultSet;
import org.apache.jena.riot.Lang;
import org.apache.jena.riot.RDFParser;
import org.apache.jena.riot.lang.LabelToNode;
import org.apache.jena.riot.system.ErrorHandlerFactory;
import org.apache.jena.sparql.core.Quad;
import org.apache.jena.sparql.engine.binding.Binding;
import org.apache.jena.update.UpdateExecution;

/** Adds Jena's answers to the cases (see README.md): {@code Jena.java IN OUT}. */
class Jena {
    static final Map<String, String> PREFIXES = Map.of(
            "ex", "http://example.com/",
            "xsd", "http://www.w3.org/2001/XMLSchema#",
            "rdf", "http://www.w3.org/1999/02/22-rdf-syntax-ns#");

    static String prefixes() {
        StringBuilder all = new StringBuilder();
        PREFIXES.forEach((p, iri) -> all.append("PREFIX " + p + ": <" + iri + ">\n"));
        return all.toString();
    }

    static String iri(String iri) {
        for (var p : PREFIXES.entrySet())
            if (iri.startsWith(p.getValue()))
                return p.getKey() + ":" + iri.substring(p.getValue().length());
        return "<" + iri + ">";
    }

    /** A term as the test writes it too. A blank node that isn't in the data is `_`. */
    static String term(Node n) {
        if (n == null) return "";
        if (n.isURI()) return iri(n.getURI());
        if (n.isBlank()) {
            String label = n.getBlankNodeLabel();
            return label.matches("b\\d") ? "_:" + label : "_";
        }
        if (n.isTripleTerm()) return "<<( " + triple(n.getTriple(), " ") + " )>>";
        String text = "\"" + n.getLiteralLexicalForm() + "\"";
        if (!n.getLiteralLanguage().isEmpty()) return text + "@" + n.getLiteralLanguage().toLowerCase();
        String datatype = iri(n.getLiteralDatatypeURI());
        return datatype.equals("xsd:string") ? text : text + "^^" + datatype;
    }

    static String triple(Triple t, String between) {
        return String.join(between, term(t.getSubject()), term(t.getPredicate()), term(t.getObject()));
    }

    static List<String> query(Dataset data, String text) {
        List<String> rows = new ArrayList<>();
        try (QueryExecution e = QueryExecution.dataset(data).query(text).build()) {
            if (e.getQuery().isAskType()) {
                rows.add(String.valueOf(e.execAsk()));
            } else if (e.getQuery().isSelectType()) {
                ResultSet found = e.execSelect();
                while (found.hasNext()) {
                    Binding row = found.nextBinding();
                    List<String> values = new ArrayList<>();
                    for (String v : found.getResultVars())
                        if (row.contains(v)) values.add("?" + v + " " + term(row.get(v)));
                    // `SELECT *` has the variables in an order of its own.
                    if (e.getQuery().isQueryResultStar()) Collections.sort(values);
                    rows.add(String.join(" ", values));
                }
            } else {
                TreeSet<String> triples = new TreeSet<>();
                e.execConstructTriples().forEachRemaining(t -> triples.add(triple(t, " ")));
                rows.addAll(triples);
            }
        }
        return rows;
    }

    static List<String> update(Dataset data, String text) {
        UpdateExecution.dataset(data).update(text).execute();
        List<String> quads = new ArrayList<>();
        for (Quad q : (Iterable<Quad>) () -> data.asDatasetGraph().find())
            quads.add((q.isDefaultGraph() ? "" : term(q.getGraph()) + " ") + triple(q.asTriple(), " "));
        return quads;
    }

    static String answer(String line) {
        JsonObject c = JSON.parse(line);
        Dataset data = DatasetFactory.createTxnMem();
        data.executeWrite(() -> RDFParser.fromString(prefixes() + c.getString("data"), Lang.TRIG)
                .labelToNode(LabelToNode.createUseLabelAsGiven())
                .errorHandler(ErrorHandlerFactory.errorHandlerNoWarnings)
                .parse(data));
        JsonArray steps = new JsonArray();
        for (JsonValue value : c.get("steps").getAsArray()) {
            JsonObject step = value.getAsObject();
            boolean query = step.hasKey("q");
            data.begin(query ? ReadWrite.READ : ReadWrite.WRITE);
            try {
                String text = prefixes() + step.getString(query ? "q" : "u");
                List<String> rows = query ? query(data, text) : update(data, text);
                if (!step.hasKey("ordered")) Collections.sort(rows);
                JsonArray array = new JsonArray();
                rows.forEach(array::add);
                step.put("rows", array);
            } catch (RuntimeException e) {
                // Jena's own failure, such as a literal that a variable puts in a predicate's place.
                System.err.println(c.getString("id") + ": " + e);
                data.abort();
                data.end();
                continue;
            }
            data.commit();
            data.end();
            // Most random queries find nothing: one in four of those is enough.
            boolean empty = query && step.get("rows").getAsArray().isEmpty();
            if (!empty || !c.getString("id").startsWith("random") || Math.abs(step.hashCode()) % 4 == 0)
                steps.add(step);
        }
        c.put("steps", steps);
        return steps.isEmpty() ? null : JSON.toStringFlat(c);
    }

    public static void main(String[] args) throws Exception {
        List<String> cases = Files.readAllLines(Path.of(args[0]));
        String[] answers = new String[cases.size()];
        IntStream.range(0, cases.size()).parallel().forEach(i -> answers[i] = answer(cases.get(i)));
        try (PrintWriter out = new PrintWriter(args[1], StandardCharsets.UTF_8)) {
            for (String a : answers) if (a != null) out.println(a);
        }
    }
}
