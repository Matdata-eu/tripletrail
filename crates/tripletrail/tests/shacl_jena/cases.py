"""Writes the cases that SHACL validation is compared on, one JSON object per line:
the shapes, the data, and two changes of it. See README.md.

    python3 cases.py > /tmp/cases.jsonl              the cases of the repository
    python3 cases.py random 2000 7 > /tmp/more.jsonl 2,000 others, from seed 7
"""

import json
import random
import sys

PREFIXES = """@prefix ex: <http://example.com/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
"""


def typed(datatype, *forms):
    return [f'"{f}"^^xsd:{datatype}' for f in forms]


NUMBERS = [
    *typed("integer", "1", "01", "5", "-1", "+5", "0", "12345678901234567890", "9007199254740993"),
    *typed("decimal", "1.0", "1.5", "5.00", "0.1"),
    *typed("double", "1.0E0", "INF", "-0.0", "0.1", "9007199254740992"),
    *typed("float", "5", "0.1"),
    *typed("int", "5"),
    *typed("byte", "5"),
    *typed("nonNegativeInteger", "5"),
]
INVALID = [
    *typed("integer", "abc", "1.5", ""),
    *typed("byte", "200"),
    *typed("nonNegativeInteger", "-1"),
    *typed("positiveInteger", "0"),
    *typed("decimal", "1e3"),
    *typed("double", "Infinity", "nan"),
    *typed("boolean", "maybe"),
    *typed("date", "2020-13-01", "2021-02-29"),
    *typed("dateTime", "x"),
    *typed("time", "24:30:00"),
]
TIMES = [
    *typed("date", "2020-01-01", "2020-01-01Z"),
    *typed("dateTime", "2020-01-01T00:00:00", "2020-01-01T00:00:00Z", "2020-01-01T05:00:00+05:00"),
    *typed("dateTime", "2020-01-01T10:00:00", "2019-12-31T24:00:00Z", "2020-01-03T00:00:00"),
    *typed("time", "10:00:00", "10:00:00Z"),
    *typed("gYear", "2020", "2021"),
]
BOOLEANS = typed("boolean", "true", "1", "false", "0")
STRINGS = ['""', '"a"', '"ab"', '"AB"', '"abc"', '"a b"', '"é"', '"a\\nb"', '"1"', '"true"']
STRINGS += ['"a"@en', '"a"@en-GB', '"b"@en', '"b"@de', '"a"@fr', '"c"@en-gb']
STRINGS += ['"a"^^ex:dt', '"b"^^ex:dt', '"a"^^xsd:anyURI', '"a"^^xsd:token']
LITERALS = [NUMBERS, INVALID, TIMES, BOOLEANS, STRINGS]

CLASSES = ["ex:C1", "ex:C2", "ex:C3", "ex:C4"]
PREDICATES = ["ex:p1", "ex:p2", "ex:p3", "ex:p4"]
IRIS = ["ex:n1", "ex:n2", "ex:n3", "ex:n4", "ex:n5"]
NODES = IRIS + ["_:b1", "_:b2", "_:b3"]
DATATYPES = """xsd:integer xsd:string xsd:decimal xsd:double xsd:date xsd:dateTime xsd:boolean
    rdf:langString ex:dt xsd:byte xsd:nonNegativeInteger xsd:gYear xsd:float xsd:time""".split()
KINDS = ["IRI", "BlankNode", "Literal", "BlankNodeOrIRI", "BlankNodeOrLiteral", "IRIOrLiteral"]
# `\\\\` is a backslash of the pattern, within a string of Turtle.
PATTERNS = ["^a", "^a.b$", "^[0-9]+$", "A", "^$", "n1$", "\\\\s", "^.$", "a  b", "^B"]


class Case:
    """Random shapes, all with an IRI, and random data on the same few names and values."""

    def __init__(self, seed):
        self.r = random.Random(seed)
        self.shapes, self.names, self.classes = [], [], list(CLASSES)
        # A case has few kinds of literal, so that its values meet.
        self.values = [self.pick(self.pick(LITERALS)) for _ in range(self.r.randint(4, 9))]
        self.group = self.pick(LITERALS)
        self.values += self.r.sample(self.group, min(4, len(self.group)))
        self.predicates = PREDICATES[: self.r.randint(2, 4)]
        for _ in range(self.pick([1, 1, 2, 3])):
            self.shape(self.pick("NNNP"), 2, target=True)
        data = self.distinct(self.r.randint(6, 26))
        self.data, self.changes = data, []
        for _ in range(2):
            remove = self.r.sample(data, min(len(data), self.pick([0, 1, 1, 2, 3])))
            add = [t for t in self.distinct(self.pick([0, 1, 1, 2, 3])) if t not in data]
            self.changes.append({"remove": remove, "add": add})
            data = [t for t in data if t not in remove] + add

    def pick(self, of):
        return self.r.choice(of)

    def some(self, of, sizes):
        return self.r.sample(of, self.pick(sizes))

    def value(self, nodes=IRIS):
        x = self.r.random()
        return self.pick(nodes if x < 0.45 else CLASSES if x < 0.5 else self.values)

    def path(self, depth=2):
        if depth == 0 or self.r.random() < 0.6:
            return "rdf:type" if self.r.random() < 0.05 else self.pick(self.predicates)
        kind = self.pick(["sequence", "alternative", "inverse", "zeroOrMore", "oneOrMore", "zeroOrOne"])
        steps = [self.path(depth - 1) for _ in range(self.pick([2, 2, 3]))]
        if kind == "sequence":
            return f"( {' '.join(steps)} )"
        if kind == "alternative":
            return f"[ sh:alternativePath ( {' '.join(steps[:2])} ) ]"
        return f"[ sh:{kind}Path {steps[0]} ]"

    def nested(self, depth, kinds="NP"):
        """A shape to refer to: one that is there, or a new one."""
        there = [n for n in self.names if n[3] in kinds]
        if there and self.r.random() < 0.15:
            return self.pick(there)
        return self.shape(self.pick(kinds), depth)

    def constraint(self, name, depth):
        r, pick = self.r, self.pick
        if name == "class":
            return [f"sh:class {c}" for c in self.some(CLASSES, [1, 1, 1, 2])]
        if name == "datatype":
            return [f"sh:datatype {pick(DATATYPES)}"]
        if name == "nodeKind":
            return [f"sh:nodeKind sh:{pick(KINDS)}"]
        if name == "range":
            bounds = pick([NUMBERS, NUMBERS, TIMES])
            limits = ["minInclusive", "maxInclusive", "minExclusive", "maxExclusive"]
            return [f"sh:{n} {pick(bounds)}" for n in self.some(limits, [1, 1, 2])]
        if name == "length":
            names = self.some(["minLength", "maxLength"], [1, 2])
            return [f"sh:{n} {r.randint(0, 4)}" for n in names]
        if name == "pattern":
            flags = f' ; sh:flags "{pick(["i", "s", "m", "x", "is"])}"'
            return [f'sh:pattern "{pick(PATTERNS)}"' + (flags if r.random() < 0.4 else "")]
        if name == "languageIn":
            tags = self.some(['"en"', '"de"', '"en-GB"', '"fr"', '"EN"'], [1, 2])
            return [f"sh:languageIn ( {' '.join(tags)} )"]
        if name == "equals":
            return [f"sh:equals {pick(self.predicates)}"]
        if name == "disjoint":
            return [f"sh:disjoint {p}" for p in self.some(self.predicates, [1, 1, 2])]
        if name == "hasValue":
            return [f"sh:hasValue {self.value()}" for _ in range(pick([1, 1, 2]))]
        if name == "in":
            return [f"sh:in ( {' '.join(self.value() for _ in range(r.randint(0, 5)))} )"]
        if name == "count":
            names = self.some(["minCount", "maxCount"], [1, 1, 2])
            return [f"sh:{n} {pick([0, 1, 1, 2, 3])}" for n in names]
        if name == "uniqueLang":
            return [f"sh:uniqueLang {pick(['true', 'true', 'false'])}"]
        if name == "lessThan":
            return [f"sh:lessThan {pick(self.predicates)}"]
        if name == "closed":
            ignored = r.sample(["rdf:type", *self.predicates], r.randint(0, 3))
            closed = [f"sh:closed {pick(['true', 'true', 'true', 'false'])}"]
            return closed + [f"sh:ignoredProperties ( {' '.join(ignored)} )"][: r.randint(0, 2)]
        if name in ("and", "or", "xone"):
            members = [self.nested(depth - 1) for _ in range(r.randint(1, 3))]
            return [f"sh:{name} ( {' '.join(members)} )"]
        if name in ("not", "node", "property"):
            kinds = {"not": "NP", "node": "N", "property": "P"}[name]
            return [f"sh:{name} {self.nested(depth - 1, kinds)}" for _ in range(pick([1, 1, 2]))]
        assert name == "qualified"
        out = [f"sh:qualifiedValueShape {self.nested(depth - 1)}"]
        for n in self.some(["Min", "Max"], [1, 1, 2]):
            out.append(f"sh:qualified{n}Count {pick([0, 1, 1, 2])}")
        if r.random() < 0.4:
            out.append("sh:qualifiedValueShapesDisjoint true")
        return out

    def constraints(self, kind, depth):
        names = {"class": 2, "datatype": 2, "nodeKind": 2, "range": 3, "length": 2, "pattern": 2}
        names |= {"languageIn": 1, "equals": 1.5, "disjoint": 1.5, "hasValue": 1.5, "in": 1.5}
        if kind == "P":
            names |= {"count": 3, "uniqueLang": 1.5, "lessThan": 2.5}
        else:
            # On a property shape Jena judges the focus node: see differences.txt.
            names |= {"closed": 1.5}
        if depth > 0:
            names |= {"not": 1.5, "and": 1, "or": 1.5, "xone": 1.5, "node": 1.5}
            names |= {"qualified": 3} if kind == "P" else {"property": 4}
        found = self.r.choices(list(names), names.values(), k=self.pick([1, 1, 2, 2, 3, 4]))
        return [c for name in dict.fromkeys(found) for c in self.constraint(name, depth)]

    def target(self, kind):
        how = self.pick(["node", "class", "class", "subjects", "objects", "implicit"])
        if how == "node":
            return f"sh:targetNode {self.value()}"
        if how in ("subjects", "objects"):
            return f"sh:target{how.capitalize()}Of {self.pick(self.predicates)}"
        implicit = how == "implicit" and kind == "N"
        return "a rdfs:Class" if implicit else f"sh:targetClass {self.pick(CLASSES)}"

    def shape(self, kind, depth, target=False):
        name = f"ex:{kind}{len(self.shapes) + 1}"
        self.shapes.append(None)
        at = len(self.shapes) - 1
        out = [{"N": "a sh:NodeShape", "P": "a sh:PropertyShape"}[kind]]
        if target:
            out += [self.target(kind) for _ in range(self.pick([1, 1, 1, 2]))]
        if kind == "P":
            out.append(f"sh:path {self.path()}")
        out += self.constraints(kind, depth)
        if self.r.random() < 0.06:
            out.append(f"sh:deactivated {self.pick(['true', 'false'])}")
        if self.r.random() < 0.15:
            severity = self.pick(["sh:Warning", "sh:Info", "ex:Grave", "sh:Violation"])
            out.append(f"sh:severity {severity}")
        self.shapes[at] = f"{name} {' ; '.join(dict.fromkeys(out))} ."
        self.names.append(name)
        if "a rdfs:Class" in out:
            self.classes.append(name)
        return name

    def distinct(self, n):
        return list(dict.fromkeys(self.triple() for _ in range(n)))

    def triple(self):
        x = self.r.random()
        if x < 0.28:
            return f"{self.pick(NODES)} a {self.pick(self.classes)} ."
        if x < 0.33:
            return f"{self.pick(self.classes)} rdfs:subClassOf {self.pick(self.classes)} ."
        return f"{self.pick(NODES)} {self.pick(self.predicates)} {self.value(NODES)} ."


def write(name, shapes, data, changes=()):
    case = {"id": name, "shapes": shapes, "data": data, "changes": list(changes)}
    print(json.dumps(case, ensure_ascii=False))


def randoms(count, seed):
    for i in range(count):
        c = Case(seed * 1_000_000 + i)
        write(f"random {seed * 1_000_000 + i}", c.shapes, c.data, c.changes)


def every_kind_of_value():
    """Each constraint on a single value, with every kind of value as focus node."""
    values = [v for group in LITERALS for v in group] + ["ex:n1", "<http://é.com/ü>"]
    nodes = " , ".join(values)

    def one(constraint):
        write(constraint, [f"ex:S a sh:NodeShape ; {constraint} ; sh:targetNode {nodes} ."], [])

    # A bound that is not valid, and a value equal to it: see differences.txt.
    for bound in NUMBERS[::3] + TIMES[::3] + ['"ab"', BOOLEANS[0]]:
        for limit in ("minInclusive", "maxExclusive"):
            one(f"sh:{limit} {bound}")
    for datatype in [*DATATYPES, "xsd:positiveInteger"]:
        one(f"sh:datatype {datatype}")
    for n in (0, 1, 3):
        one(f"sh:minLength {n}")
        one(f"sh:maxLength {n}")
    for pattern in ["^a", "b", "^.$", "\\\\d", "^[^a]", "(?:a|1)$", "a{2}|\\\\.", "é", "^a.b$"]:
        one(f'sh:pattern "{pattern}"')
        one(f'sh:pattern "{pattern}" ; sh:flags "is"')
    for tags in ('"en"', '"EN-gb"', '"*"', '"e" "fr"'):
        one(f"sh:languageIn ( {tags} )")
    for kind in KINDS:
        one(f"sh:nodeKind sh:{kind}")
    for value in ('"a"@en', '"1"^^xsd:integer', '"1"', "ex:n1", '"c"@en-gb'):
        one(f"sh:in ( {value} )")
        one(f"sh:hasValue {value}")


PERSON = """ex:Person a sh:NodeShape ; sh:targetClass ex:Person ;
  sh:property [ sh:path ex:name ; sh:minCount 1 ] ;
  sh:property [ sh:path ex:knows ; sh:node ex:Person ] ."""
LIST = """ex:S a sh:NodeShape ; sh:targetNode ex:a ; sh:property [ sh:path ex:p ; sh:node ex:List ] .
ex:List a sh:NodeShape ; sh:or ( [ sh:hasValue rdf:nil ] [
  sh:property [ sh:path rdf:first ; sh:minCount 1 ; sh:maxCount 1 ; sh:nodeKind sh:Literal ] ;
  sh:property [ sh:path rdf:rest ; sh:minCount 1 ; sh:maxCount 1 ; sh:node ex:List ] ] ) ."""


def by_hand():
    a, b = ("ex:%s a ex:Person ; ex:name 1 ." % n for n in "ab")
    know = ["ex:a ex:knows ex:b .", "ex:b ex:knows ex:a ."]
    write("recursion: a cycle", [PERSON], [a, b, know[0]], [{"add": [know[1]], "remove": []}])
    write("recursion: itself", [PERSON], [a, "ex:a ex:knows ex:a ."])
    chain = [f"ex:n{i} ex:name 1 ; ex:knows ex:n{i + 1} ." for i in range(100)]
    write("recursion: a chain", [PERSON], ["ex:n0 a ex:Person .", *chain, "ex:n100 ex:name 1 ."])
    write("recursion: a fault", [PERSON], [a, b, know[0], "ex:b ex:knows ex:c ."])
    unknown = "ex:c ex:knows ex:a ."
    write("recursion: a fault in a cycle", [PERSON], [a, b, know[0], "ex:b ex:knows ex:c .", unknown])
    write("recursion: through sh:not", ["""ex:S a sh:NodeShape ; sh:targetNode ex:a ;
  sh:not [ sh:property [ sh:path ex:p ; sh:qualifiedValueShape ex:S ; sh:qualifiedMinCount 1 ] ] ."""],
          ["ex:a ex:p ex:b .", "ex:b ex:p ex:a ."])
    for n in (0, 3, 40):
        write(f"a list of {n}", [LIST], [f"ex:a ex:p ( {' '.join(map(str, range(n)))} ) ."])

    # Property shapes of property shapes.
    deep = """ex:S a sh:NodeShape ; sh:targetClass ex:C1 ; sh:property ex:P .
ex:P a sh:PropertyShape ; sh:path ex:p1 ; sh:minCount 1 ; sh:property ex:Q .
ex:Q a sh:PropertyShape ; sh:path ex:p2 ; sh:minCount 1 ; sh:datatype xsd:integer ."""
    data = ["ex:a a ex:C1 .", "ex:b a ex:C1 .", "ex:a ex:p1 ex:x .", "ex:b ex:p1 ex:y .", "ex:y ex:p2 1 ."]
    link = {"add": ["ex:b ex:p1 ex:x ."], "remove": []}
    write("a property shape of a property shape", [deep], data, [link, {"add": ["ex:x ex:p2 1 ."], "remove": []}])
    closed = "ex:S a sh:PropertyShape ; sh:targetNode ex:a ; sh:path ex:p1 ; sh:closed true ."
    write("sh:closed on a property shape", [closed], ["ex:a ex:p1 ex:b .", "ex:b ex:p2 1 ."])

    both = """ex:S a sh:PropertyShape ; sh:targetNode ex:a ; sh:path ex:p1 ;
  sh:qualifiedValueShape [ sh:nodeKind sh:IRI ] ; sh:qualifiedMinCount 2 ; sh:qualifiedMaxCount 0 ."""
    write("both qualified counts", [both], ["ex:a ex:p1 ex:b ."])
    severities = [f"[ sh:path ex:p1 ; sh:maxCount 0 ; {s} ]" for s in
                  ("sh:severity sh:Warning", "sh:severity ex:Own", "sh:severity sh:Info", "sh:deactivated true")]
    write("severities", [f"ex:S a sh:NodeShape ; sh:targetNode ex:a ; sh:property {' , '.join(severities)} ."],
          ["ex:a ex:p1 1 ."])
    listed = """ex:S a sh:NodeShape ; sh:targetNode ex:a ; sh:property [ sh:minCount 3 ;
  sh:path ( ex:p [ sh:zeroOrMorePath rdf:rest ] rdf:first ) ; sh:datatype xsd:integer ] ."""
    write("the members of a list", [listed], ['ex:a ex:p ( 1 "x" 3 ) .'])

    def judge(name, constraint, *values):
        write(name, [f"ex:S a sh:NodeShape ; sh:targetNode {' , '.join(values)} ; {constraint} ."], [])

    judge("characters outside the basic plane", "sh:maxLength 1", '"😀"', '"é"', '"ab"')
    judge("NaN", "sh:minInclusive 1", *typed("double", "NaN", "2"))
    judge("spaces around a number", "sh:minInclusive 1", *typed("integer", " 1 ", "2"))
    judge("durations", "sh:maxInclusive \"P1Y\"^^xsd:duration", *typed("duration", "P1D", "P2Y"))
    judge("a value equal to an invalid bound", *(['sh:minInclusive "x"^^xsd:date'] + typed("date", "x")))
    judge("a pattern with an end", 'sh:pattern "b$"', '"ab\\n"', '"ab"')
    judge("a pattern with flag q", 'sh:pattern "a.b" ; sh:flags "q"', '"a.b"', '"acb"')
    judge("a pattern of one letter that is not one", 'sh:pattern "^[a-z-[b]]$"', '"a"', '"b"')
    judge("digits of other scripts", 'sh:pattern "^\\\\d$"', '"١"', '"1"')
    less = "ex:S a sh:PropertyShape ; sh:targetNode ex:a ; sh:path ex:p1 ; sh:lessThanOrEquals ex:p2 ."
    write("equal IRIs in sh:lessThanOrEquals", [less], ["ex:a ex:p1 ex:b ; ex:p2 ex:b ."])


if __name__ == "__main__":
    if sys.argv[1:2] == ["random"]:
        randoms(int(sys.argv[2]), int(sys.argv[3]))
    else:
        by_hand()
        every_kind_of_value()
        randoms(150, 1)
