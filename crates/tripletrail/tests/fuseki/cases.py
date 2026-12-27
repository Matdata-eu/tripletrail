"""The cases of the comparison with Apache Jena (see README.md), one JSON object on each line:
`id`, `data` (TriG) and `steps`, each a query (`q`) or an update (`u`). The prefixes `ex:`, `xsd:`
and `rdf:` are left out: Jena.java and the test put them in front.

    python3 cases.py                    the cases in the repository
    python3 cases.py random COUNT SEED  other random ones
"""
import json
import random
import re
import sys

def case(id, data, *steps):
    """The rows of the cases whose id starts with `value` are compared by the value of the literals."""
    print(json.dumps({"id": id, "data": data, "steps": list(steps)}, ensure_ascii=False))


# Every function and operator, over values of every kind.


def typed(datatype, *texts):
    return [f'"{text}"^^xsd:{datatype}' for text in texts]


NUMBERS = (
    typed("integer", "1", "01", "-3", "0", "7", "12345678901234567890")
    + typed("decimal", "1.0", "2.5", "-0.5", ".5", "0.1")
    + typed("double", "1.0E0", "1", "2.5", "NaN", "INF", "-0.0", "1e-7", "1E20", "0.1")
    + typed("float", "1.5", "0.1", "3")
    + typed("int", "7", "-7")
    + typed("long", "-92")
    + typed("nonNegativeInteger", "7")
)
ILL_TYPED = (
    typed("integer", "abc", " 7 ", "1.5", "")
    + typed("byte", "300")
    + typed("double", "infinity", "1e")
    + typed("boolean", "yes")
    + typed("date", "2024-02-30", "x")
    + typed("dateTime", "2024-05-01")
    + typed("decimal", "1e3")
)
TIMES = (
    typed("dateTime", "2024-05-01T10:00:00", "2024-05-01T10:00:00Z", "2024-05-01T12:00:00+02:00")
    + typed("dateTime", "2024-05-01T10:00:00.50Z", "2024-04-30T24:00:00Z", "2024-05-02T10:00:00")
    + typed("date", "2024-05-01", "2024-05-01Z", "2023-12-31")
    + typed("time", "10:00:00", "10:00:00Z")
    + typed("gYear", "2024")
    + typed("gYearMonth", "2024-05")
    + typed("dateTimeStamp", "2024-05-01T10:00:00Z")
)
DURATIONS = (
    typed("dayTimeDuration", "PT90M", "P1DT2H", "PT1H30M", "-PT0.5S")
    + typed("yearMonthDuration", "P1Y6M", "P18M")
    + typed("duration", "PT1H", "P1Y", "P1Y2DT3H")
)
TEXTS = [
    '""', '"a"', '"b"', '"Abc"', '"7"', '" 7 "', '"1.5"', '"true"', '"2024-05-01"', '"été €😀"',
    '"a b/c?d"', '"http://example.com/z"', '"a"@en', '"a"@EN-gb', '"b"@nl', '"7"@en', '""@en',
    '"a"^^ex:dt', '"b"^^ex:dt', '"http://example.com/n1"^^xsd:anyURI',
]  # fmt: skip
BOOLEANS = typed("boolean", "true", "false", "1", "0")
NODES = ["ex:n1", "<http://example.com/z?q=1#f>", "<urn:x:y>", "_:b1"]
TRIPLE_TERMS = ["<<( ex:n1 ex:p 1 )>>", "<<( ex:n1 ex:p 01 )>>"]
VALUES = NUMBERS + ILL_TYPED + TIMES + DURATIONS + TEXTS + BOOLEANS + NODES + TRIPLE_TERMS
# For the functions of two values.
SOME = [
    '"1"^^xsd:integer', '"01"^^xsd:integer', '"-3"^^xsd:integer', '"2.5"^^xsd:decimal',
    '"1.0E0"^^xsd:double', '"NaN"^^xsd:double', '"0.1"^^xsd:float', '"7"^^xsd:int',
    '"abc"^^xsd:integer', '"2024-05-01T10:00:00"^^xsd:dateTime',
    '"2024-05-01T10:00:00Z"^^xsd:dateTime', '"2024-05-02T12:00:00+02:00"^^xsd:dateTime',
    '"2024-05-01"^^xsd:date', '"2024-05-02Z"^^xsd:date', '"10:00:00"^^xsd:time',
    '"PT90M"^^xsd:dayTimeDuration', '"P1Y6M"^^xsd:yearMonthDuration', '"P1Y"^^xsd:duration',
    '""', '"a"', '"abc"', '"a"@en', '"b"@nl', '"a"^^ex:dt', '"true"^^xsd:boolean',
    '"0"^^xsd:boolean', "ex:n1", "ex:n2", "_:b1", "<<( ex:n1 ex:p 1 )>>",
]  # fmt: skip

OF_ONE = """STR LANG DATATYPE isIRI isBLANK isLITERAL isNUMERIC IRI ABS CEIL FLOOR ROUND STRLEN UCASE
LCASE ENCODE_FOR_URI YEAR MONTH DAY HOURS MINUTES SECONDS TIMEZONE TZ MD5 SHA256 isTRIPLE SUBJECT
OBJECT hasLANG CONCAT""".split()
CASTS = """integer decimal double float string boolean dateTime date time int long byte unsignedByte
nonNegativeInteger positiveInteger dayTimeDuration yearMonthDuration duration gYear anyURI""".split()
EXPRESSIONS = [
    "-?v", "+?v", "!?v", "IF(?v, 1, 2)", "COALESCE(?v + 1, ?v)", '?v IN (1, "a", ex:n1)',
    '?v NOT IN (1, "a", ex:n1)', "?v IN (1/0, 1)", "?v || true", "?v && false", "?v || false",
    "?v && true", "true || ?v", "SUBSTR(?v, 2)", "SUBSTR(?v, 0, 2)", 'SUBSTR("hello", ?v)',
    "STRDT(?v, xsd:integer)", "STRDT(?v, ex:dt)", 'STRDT("1", ?v)', 'STRLANG(?v, "en")',
    'STRLANG("x", ?v)', 'CONCAT(?v, "x")', 'CONCAT(?v, "x"@en)', 'REGEX(?v, "a")',
    'REGEX(?v, "A", "i")', 'REPLACE(?v, "a", "X")', 'STRSTARTS(?v, "a")', 'CONTAINS(?v, "a")',
    'CONTAINS(?v, "a"@en)', 'STRENDS(?v, "a")', 'STRBEFORE(?v, "b")', 'STRAFTER(?v, "a")',
    'STRBEFORE(?v, "")', 'langMatches(?v, "en")', 'langMatches(LANG(?v), "*")',
    "TRIPLE(ex:n1, ex:p, ?v)", "TRIPLE(?v, ex:p, 1)", "sameTerm(?v, 1)", "?v / 0", "?v * 2",
    "?v / 3", "?v + 0.1", "?v - 1.0E0", "?v * 1.5E0", "DATATYPE(?v + 1)",
    'ADJUST(?v, "PT1H"^^xsd:dayTimeDuration)', 'xsd:date(?v) + "P1D"^^xsd:dayTimeDuration',
    "EXISTS { ?s ex:p ?v }", "xsd:decimal(?v) + 1", "xsd:decimal(STR(?v))",
]  # fmt: skip


def table(values):
    return "\n".join(f"ex:v{i} ex:p {v} ." for i, v in enumerate(values))


def functions():
    calls = [f"{f}(?v)" for f in OF_ONE] + [f"xsd:{c}(?v)" for c in CASTS] + EXPRESSIONS
    # A row that is missing has no value. Some of Jena's functions fail as a whole for some values:
    # those are left out.
    select = "SELECT ?v ?x { ?s ex:p ?v FILTER(%s) BIND(%s AS ?x) FILTER(BOUND(?x)) }"
    fails = {f"{f}(?v)": "isLITERAL(?v)" for f in "HOURS MINUTES SECONDS TIMEZONE TZ".split()}
    fails["?v / 3"] = "isNUMERIC(?v)"
    steps = ({"q": select % (fails.get(c, "true"), c)} for c in calls)
    case("values: one", table(VALUES), *steps)
    calls = [f"?v {op} ?w" for op in ("=", "!=", "<", ">", "<=", ">=", "+", "-", "*", "/")]
    names = ("sameTerm", "STRSTARTS", "STRBEFORE", "CONCAT", "langMatches", "STRDT")
    calls += [f"{f}(?v, ?w)" for f in names]
    both = "?s ex:p ?v . ?t ex:p ?w FILTER(%s)"
    select = "SELECT ?v ?w ?x { " + both + " BIND(%s AS ?x) FILTER(BOUND(?x)) }"
    numbers = "isNUMERIC(?v) && isNUMERIC(?w)"
    steps = ({"q": select % (numbers if c[3] in "-*/" else "true", c)} for c in calls)
    case("values: two", table(SOME), *steps)


# No two of one kind are the same value: which of those comes first is open.
ORDERED = {
    "numbers": '2.5 "INF"^^xsd:double -92 0 "7"^^xsd:int 1E20 "NaN"^^xsd:double -0.5 1e-7 1 3',
    "times": """"2024-05-02T10:00:00Z"^^xsd:dateTime "2024-05-01T12:30:00+02:00"^^xsd:dateTime
        "2024-05-01T10:00:00.50Z"^^xsd:dateTime "2024-04-30T24:00:00Z"^^xsd:dateTime""",
    "dates": '"2024-05-01"^^xsd:date "2023-12-31"^^xsd:date "2024-05-02"^^xsd:date',
    "durations": """"PT90M"^^xsd:dayTimeDuration "P1DT2H"^^xsd:dayTimeDuration
        "-PT0.5S"^^xsd:dayTimeDuration""",
    "texts": '"b" "" "Abc" "7" "a" "10" "été" "a b" "a"@en "B"@en "b"@en',
    "kinds": """"b" "10" 2 "2024-05-01"^^xsd:date true ex:n1 "a"@en "PT1H"^^xsd:dayTimeDuration
        "2024-05-01T10:00:00Z"^^xsd:dateTime _:b1""",
}


def order():
    for name, values in ORDERED.items():
        steps = [
            {"q": f"SELECT ?v {{ ?s ex:p ?v }} ORDER BY {by}", "ordered": True}
            for by in ("?v", "DESC(?v)")
        ]
        for f in ("MIN", "MAX", "SUM", "AVG", "COUNT", "COUNT(DISTINCT"):
            call = f"{f}(?v)" if "(" not in f else f"{f} ?v)"
            steps.append({"q": f"SELECT ({call} AS ?x) {{ ?s ex:p ?v }}"})
        case(f"order of {name}", table(re.findall(r'"[^"]*"\S*|\S+', values)), *steps)
    # The least and greatest of each two.
    both = "?s ex:p ?a . ?t ex:p ?b VALUES ?i { 0 1 } BIND(IF(?i = 0, ?a, ?b) AS ?v)"
    select = "SELECT ?a ?b (%s(?v) AS ?x) { " + both + " } GROUP BY ?a ?b"
    case("values: least and greatest", table(SOME), {"q": select % "MIN"}, {"q": select % "MAX"})


# Patterns whose answer once differed, or differs on purpose.

NAMED = """
ex:n0 ex:p 1 . ex:n1 ex:p ex:n0 . ex:g1 { ex:n1 ex:p 2 . ex:n2 ex:q ex:n1 }"""
PATHS = """
ex:n7 ex:p* ?x
ex:n0 ex:p* ?x
ex:n7 ex:p* ex:n7
ex:n1 (!ex:q)? ex:n1
GRAPH ex:g1 { ex:n7 ex:p* ?x }
GRAPH ex:g9 { ex:n7 ex:p* ?x }
GRAPH ex:g9 { ex:n7 (ex:p|ex:q*) ?x }
GRAPH ex:g9 { ?x ex:p? ex:n0 }
GRAPH ?g { ex:n7 ex:p* ?x }
GRAPH ex:g9 { }
VALUES ?g { ex:g1 ex:g9 } GRAPH ?g { ex:n7 ex:p* ?x }
VALUES ?a { ex:n7 } FILTER EXISTS { ?a ex:p* ?x }
VALUES ?a { ex:n7 } FILTER EXISTS { ?x ex:p? ?a }
VALUES ?a { ex:n7 } FILTER EXISTS { ?a ex:p* ?a }
VALUES ?a { ex:n7 } FILTER EXISTS { GRAPH ex:g1 { ?a ex:p* ?x } }
VALUES ?a { ex:n7 } FILTER EXISTS { GRAPH ex:g9 { ?a ex:p* ?x } }
VALUES ?a { ex:n7 } FILTER NOT EXISTS { ?a (ex:q|^(ex:r*)) ?x }
VALUES ?a { ex:n7 } FILTER EXISTS { { SELECT ?a { ?a ex:p* ?x } } }
VALUES ?a { ex:n7 } FILTER EXISTS { FILTER NOT EXISTS { ?a ex:p* ?x } }
VALUES ?a { ex:n7 } ?a ex:p* ?x
?s ex:p ?v . GRAPH ex:g1 { ?v ex:p* ?x }
GRAPH ex:g1 { ?v ex:p* ?x } ?s ex:p ?v
""".strip().split("\n")
ROUTE = """
ex:a ex:p "c" ; ex:n 1 . ex:b ex:p "a" ; ex:n 2 . ex:c ex:p "b" ; ex:n 3 . ex:d ex:p "a" ; ex:n 4 ."""
CONCATS = """
(GROUP_CONCAT(?x) AS ?g) { SELECT ?x { ?s ex:p ?x ; ex:n ?n } ORDER BY ?n }
(GROUP_CONCAT(?x; SEPARATOR="|") AS ?g) { SELECT ?x ?n { ?s ex:p ?x ; ex:n ?n } ORDER BY DESC(?n) }
(GROUP_CONCAT(DISTINCT ?x) AS ?g) { SELECT ?x { ?s ex:p ?x ; ex:n ?n } ORDER BY ?n }
(GROUP_CONCAT(?x) AS ?g) { SELECT ?x { ?s ex:p ?x ; ex:n ?n } ORDER BY ?n LIMIT 3 }
?x (GROUP_CONCAT(?n) AS ?g) { SELECT ?x ?n { ?s ex:p ?x ; ex:n ?n } ORDER BY DESC(?n) } GROUP BY ?x
(GROUP_CONCAT(UCASE(?x)) AS ?g) { { SELECT ?x { ?s ex:p ?x ; ex:n ?n } ORDER BY ?n } }
""".strip().split("\n")
LENGTHS = """
ex:a ex:len 1.50 . ex:b ex:len 2 . ex:c ex:len 07 .
ex:ra rdf:reifies <<( ex:a ex:len 1.50 )>> . ex:rb rdf:reifies <<( ex:b ex:len 2 )>> .
ex:rc rdf:reifies <<( ex:c ex:len 07 )>> ."""
TERMS = """
?r rdf:reifies <<( ex:a ex:len 1.50 )>>
?r rdf:reifies <<( ex:a ex:len 1.5 )>>
?s ex:len ?v . ?r rdf:reifies <<( ?s ex:len ?v )>>
?s ex:len ?v BIND(TRIPLE(?s, ex:len, ?v) AS ?t) ?r rdf:reifies ?t
?r rdf:reifies ?t FILTER(?t = <<( ex:a ex:len 1.5 )>>)
?r rdf:reifies ?t FILTER(sameTerm(?t, <<( ex:a ex:len 1.5 )>>))
?r rdf:reifies ?t BIND(OBJECT(?t) AS ?x)
""".strip().split("\n")
UPDATES = {
    "of a triple term": (LENGTHS, ["DELETE WHERE { ?r rdf:reifies <<( ex:a ex:len 1.50 )>> }"]),
    "where a graph is missing": (
        NAMED, ["INSERT { ex:z ex:q ?x } WHERE { GRAPH ex:g9 { ex:n0 ex:p* ?x } }"],
    ),
    "with a new graph": (NAMED, ["WITH ex:g9 INSERT { ex:n1 ex:p 5 } WHERE { }"]),
    "using a graph": (NAMED, ["INSERT { ex:z ex:q ?x } USING ex:g1 WHERE { ?s ex:p ?x }"]),
    "of whole graphs": (
        NAMED, ["COPY ex:g1 TO DEFAULT", "MOVE ex:g1 TO ex:g2", "ADD DEFAULT TO ex:g2", "CLEAR ALL"],
    ),
}  # fmt: skip


def patterns():
    case("paths", NAMED, *({"q": f"SELECT * {{ {p} }}"} for p in PATHS))
    case("triple terms", LENGTHS, *({"q": f"SELECT * {{ {p} }}"} for p in TERMS))
    case("lists", ROUTE, *({"q": f"SELECT {c}"} for c in CONCATS))
    for id, (data, updates) in UPDATES.items():
        case(f"an update {id}", data, *({"u": u} for u in updates))
    none = "SELECT (?z IN () AS ?x) (?z NOT IN () AS ?y) {}"
    case("an empty list", "", {"q": none})


# Random patterns over random data.

VARIABLES = ["?a", "?b", "?c", "?d", "?e"]
RESOURCES = [f"ex:n{i}" for i in range(5)]
PREDICATES = ["ex:p", "ex:q", "ex:r"]
GRAPHS = ["ex:g0", "ex:g1", "ex:g2"]
LITERALS = [
    "1", "01", "2", "-3", "0", "1.0", "2.5", "0.0", "1.0E0", "2.5E0", '"1.5"^^xsd:float',
    '"2"^^xsd:int', '"a"', '"b"', '"Ab c"', '""', '"a"@en', '"b"@en', '"a"@nl', "true", "false",
    '"abc"^^xsd:integer', '"2024-05-01"^^xsd:date', '"2024-05-02"^^xsd:date',
    '"2024-05-01T10:00:00Z"^^xsd:dateTime', '"2024-05-01T12:00:00+02:00"^^xsd:dateTime',
    '"a"^^ex:dt', "<<( ex:n0 ex:p 1 )>>", "<<( ex:n1 ex:p ex:n2 )>>",
]  # fmt: skip
FUNCTIONS = """isIRI isLITERAL isNUMERIC isBLANK STR DATATYPE LANG STRLEN UCASE ABS CEIL isTRIPLE
xsd:integer xsd:string xsd:double xsd:boolean""".split()


class Random:
    """One random case."""

    def __init__(self, seed):
        self.r = random.Random(seed)
        self.names = 0
        self.literals = self.r.sample(LITERALS, self.r.randint(3, 12))
        self.nodes = RESOURCES + (["_:b1", "_:b2"] if self.r.random() < 0.3 else [])

    def one(self, *of):
        return self.r.choice(of)

    def some(self, weights):
        """One of the keys, by weight."""
        return self.r.choices(list(weights), list(weights.values()))[0]

    def data(self):
        def triples(least, most):
            for _ in range(self.r.randint(least, most)):
                o = self.one(*self.nodes, *self.r.choices(self.literals, k=5))
                yield f"{self.one(*self.nodes)} {self.one(*PREDICATES)} {o} ."

        graphs = [
            f"{g} {{ {' '.join(triples(1, 7))} }}" for g in self.r.sample(GRAPHS, self.r.randint(0, 3))
        ]
        return "\n".join([*triples(1, 12), *graphs])

    def constant(self):
        return self.one(*self.literals, *self.literals, *LITERALS)

    def path(self, depth=0):
        kinds = {"{p}": 35, "^({a})": 10, "({a}/{b})": 13, "({a}|{b})": 12, "({a})*": 8,
                 "({a})+": 8, "({a})?": 6, "!{p}": 3, "!({p}|^{q})": 3, "!^{p}": 2}  # fmt: skip
        kind = "{p}" if depth > 2 else self.some(kinds)
        a, b = ("", "") if "{a}" not in kind else (self.path(depth + 1), self.path(depth + 1))
        return kind.format(p=self.one(*PREDICATES), q=self.one(*PREDICATES), a=a, b=b)

    def triple(self):
        s = self.one(*VARIABLES) if self.r.random() < 0.8 else self.one(*RESOURCES)
        o = self.some({"v": 75, "n": 13, "c": 12})
        o = {"v": self.one(*VARIABLES), "n": self.one(*RESOURCES), "c": self.constant()}[o]
        p = self.some({"p": 72, "path": 20, "v": 8})
        p = {"p": self.one(*PREDICATES), "path": self.path(), "v": self.one(*VARIABLES)}[p]
        return f"{s} {p} {o} ."

    def expression(self, depth=0):
        kinds = {"v": 25, "n": 5, "({a} {c} {b})": 20, "({a} {m} {b})": 8, "({a} {l} {b})": 10,
                 "(! {a})": 4, "BOUND({v})": 6, "{f}({a})": 6, "IF({a}, {b}, {d})": 4,
                 "COALESCE({a}, {b})": 4, "({a} {n} ({b}, {d}))": 4, "sameTerm({a}, {b})": 2,
                 "CONTAINS(STR({a}), STR({b}))": 2}  # fmt: skip
        kind = "v" if depth > 2 else self.some(kinds)
        if kind == "v":
            return self.one(*VARIABLES)
        if kind == "n":
            return self.one(self.constant(), self.constant(), self.one(*RESOURCES))
        a, b, d = (self.expression(depth + 1) for _ in "abd")
        return kind.format(
            a=a, b=b, d=d, v=self.one(*VARIABLES), f=self.one(*FUNCTIONS),
            c=self.one("=", "!=", "<", ">", "<=", ">="), m=self.one(*"+-*/"),
            l=self.one("&&", "||"), n=self.one("IN", "NOT IN"),
        )  # fmt: skip

    def values(self):
        variables = self.r.sample(VARIABLES, self.r.randint(1, 2))
        rows = " ".join(
            f"({' '.join(self.one(self.one(*RESOURCES), self.constant()) for _ in variables)})"
            for _ in range(self.r.randint(0, 3))
        )
        return f"VALUES ({' '.join(variables)}) {{ {rows} }}"

    def group(self, depth=0):
        kinds = {"{t}": 42, "OPTIONAL {{ {a} }}": 12, "{{ {a} }} UNION {{ {b} }}": 8,
                 "MINUS {{ {a} }}": 6, "GRAPH {g} {{ {a} }}": 10, "values": 6, "bind": 5,
                 "{{ {a} }}": 4, "select": 7}  # fmt: skip
        parts = []
        for _ in range(self.one(1, 1, 2, 2, 3)):
            kind = "{t}" if depth >= 2 else self.some(kinds)
            if kind == "values":
                parts.append(self.values())
            elif kind == "bind":
                self.names += 1
                parts.append(f"BIND({self.expression()} AS ?z{self.names})")
            elif kind == "select":
                parts.append(f"{{ {self.select(depth + 1)} }}")
            else:
                a, b = (self.group(depth + 1) if "{a}" in kind else "" for _ in "ab")
                g = self.one(*GRAPHS, "?g", "?g", "?a")
                parts.append(kind.format(t=self.triple(), a=a, b=b, g=g))
        if self.r.random() < 0.35:
            parts.insert(self.r.randint(0, len(parts)), f"FILTER({self.expression()})")
        if depth < 2 and self.r.random() < 0.12:
            parts.append(f"FILTER {self.one('', 'NOT ')}EXISTS {{ {self.group(depth + 1)} }}")
        return " ".join(parts)

    def aggregate(self):
        f = self.one("COUNT", "COUNT", "SUM", "MIN", "MAX", "AVG")
        distinct = self.one("", "", "DISTINCT ")
        if f == "COUNT" and self.r.random() < 0.3:
            return f"COUNT({distinct}*)"
        value = self.one(*VARIABLES) if self.r.random() < 0.7 else self.expression(1)
        return f"{f}({distinct}{value})"

    def select(self, depth=0, clause=""):
        kind = self.some({"groups": 30, "*": 10 if depth else 45, "some": 40 if depth else 25})
        distinct = self.one("", "", "", "DISTINCT ")
        if kind == "*":
            return f"SELECT {distinct}* {clause}WHERE {{ {self.group(depth)} }}"
        if kind == "some":
            shown = " ".join(self.r.sample(VARIABLES, self.r.randint(1, 3)))
            return f"SELECT {distinct}{shown} {clause}WHERE {{ {self.group(depth + 1)} }}"
        self.names += 2
        by = " ".join(self.r.sample(VARIABLES, self.r.randint(0, 2)))
        x, y = f"?x{self.names - 1}", f"?x{self.names}"
        shown = f"{by} ({self.aggregate()} AS {x}) ({self.aggregate()} AS {y})"
        having = f" HAVING({self.aggregate()} {self.one(*'=<>')} {self.one(0, 1, 2)})"
        having = having if self.r.random() < 0.3 else ""
        by = f" GROUP BY {by}" if by else ""
        return f"SELECT {shown} {clause}WHERE {{ {self.group(depth + 1)} }}{by}{having}"

    def query(self):
        self.names = 0
        kind = self.some({"ASK": 8, "CONSTRUCT": 8, "FROM": 8, "SELECT": 76})
        if kind == "ASK":
            return f"ASK {{ {self.group()} }}"
        if kind == "CONSTRUCT":
            s, p, o = self.one(*VARIABLES), self.one(*PREDICATES, *VARIABLES), self.one(*VARIABLES)
            return f"CONSTRUCT {{ {s} {p} {o} . _:x ex:out {s} }} WHERE {{ {self.group()} }}"
        clauses = ["FROM ex:g0 ", "FROM NAMED ex:g1 ", "FROM ex:g0 FROM ex:g1 FROM NAMED ex:g2 "]
        return self.select(clause=self.one(*clauses) if kind == "FROM" else "")

    def update(self):
        def quads(*variables):
            def triple():
                s = self.one(*RESOURCES, *variables)
                o = self.one(*RESOURCES, *variables, self.constant())
                return f"{s} {self.one(*PREDICATES)} {o} ."

            triples = " ".join(triple() for _ in range(self.r.randint(1, 2)))
            graph = self.one(*GRAPHS, *(["?g"] if variables else []))
            return triples if self.r.random() < 0.6 else f"GRAPH {graph} {{ {triples} }}"

        graph, any_graph = self.one(*GRAPHS), ("DEFAULT", *GRAPHS)
        kind = self.some({"INSERT DATA": 12, "DELETE DATA": 10, "DELETE WHERE": 14, "CLEAR": 14,
                          "COPY": 10, "DELETE INSERT": 40})  # fmt: skip
        if kind in ("INSERT DATA", "DELETE DATA"):
            return f"{kind} {{ {quads()} }}"
        if kind == "DELETE WHERE":
            return f"{kind} {{ {quads('?a', '?b', '?c')} }}"
        if kind == "CLEAR":
            what = self.one("DEFAULT", "NAMED", f"GRAPH {graph}")
            return f"{self.one('CLEAR', 'DROP')} SILENT {what}"
        if kind == "COPY":
            kind = self.one("COPY", "MOVE", "ADD")
            return f"{kind} SILENT {self.one(*any_graph)} TO {self.one(*any_graph)}"
        given = f"WITH {graph} " if self.r.random() < 0.3 else ""
        using = "".join(
            f"USING {self.one('', 'NAMED ')}{self.one(*GRAPHS)} " for _ in range(self.one(0, 0, 1, 2))
        )
        delete, insert = self.one((1, 0), (0, 1), (1, 1))
        change = f"DELETE {{ {quads(*VARIABLES[:4])} }} " * delete
        change += f"INSERT {{ {quads(*VARIABLES[:4])} }} " * insert
        # A pattern that has something to match: `WHERE { }` is a case of its own.
        return f"{given}{change}{using}WHERE {{ {self.triple()} {self.group(1)} }}"


def random_cases(count, seed):
    for i in range(count):
        r = Random(f"{seed}-{i}")
        data = r.data()
        if i % 4 == 3:
            steps = [{"u": r.update()} for _ in range(r.r.randint(1, 4))]
        else:
            steps = [{"q": r.query()} for _ in range(4)]
        case(f"random {seed}-{i}", data, *steps)


if __name__ == "__main__":
    if sys.argv[1:2] == ["random"]:
        random_cases(int(sys.argv[2]), int(sys.argv[3]))
    else:
        functions()
        order()
        patterns()
        random_cases(450, 1)
