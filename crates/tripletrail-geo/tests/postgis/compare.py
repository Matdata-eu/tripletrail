#!/usr/bin/env python3
"""Compares TripleTrail's spatial functions with a local PostGIS. See README.md beside this file.

    compare.py answers                      writes answers.txt, which `cargo test` reads
    compare.py random URL [ROUNDS] [SEED]   random geometries, on a running server too

The database is the one that libpq's variables name (PGHOST, PGPORT, PGUSER, PGDATABASE).
Needs psycopg2, and shapely for `random`."""

import json
import math
import os
import random
import re
import sys
import time
import urllib.parse
import urllib.request

import psycopg2

HERE = os.path.dirname(os.path.abspath(__file__))

SHAPES = {
    "pt": "POINT(1 1)",
    "pt5": "POINT(5 5)",
    "ptz": "POINT Z(1 1 7)",
    "ptm": "POINT M(1 1 9)",
    "pte": "POINT EMPTY",
    "mpdup": "MULTIPOINT((1 1),(1 1),(3 1))",
    "mprow": "MULTIPOINT((0 0),(1 1),(2 2),(3 3))",
    "ln": "LINESTRING(0 0,4 4)",
    "ln3": "LINESTRING(0 0,2 0,2 2,5 2)",
    "lnclosed": "LINESTRING(0 0,4 0,4 4,0 4,0 0)",
    "lncross": "LINESTRING(0 0,4 4,4 0,0 4)",
    "lnback": "LINESTRING(0 0,4 0,2 0)",
    "lnz": "LINESTRING Z(0 0 0,4 0 10,4 4 20)",
    "lnm": "LINESTRING M(0 0 0,4 0 10,4 4 20)",
    "lne": "LINESTRING EMPTY",
    "ml": "MULTILINESTRING((0 0,2 0),(2 0,4 0),(1 1,1 5))",
    "mlx": "MULTILINESTRING((0 0,4 4),(0 4,4 0))",
    "mlring": "MULTILINESTRING((0 0,4 0,4 4),(4 4,0 4,0 0))",
    "ccw": "POLYGON((0 0,4 0,4 4,0 4,0 0))",
    "ell": "POLYGON((0 0,6 0,6 2,2 2,2 6,0 6,0 0))",
    "hole": "POLYGON((0 0,10 0,10 10,0 10,0 0),(2 2,2 8,8 8,8 2,2 2))",
    "holetouch": "POLYGON((0 0,10 0,10 10,0 10,0 0),(0 5,3 3,3 7,0 5))",
    "bow": "POLYGON((0 0,4 4,4 0,0 4,0 0))",
    "pyz": "POLYGON Z((0 0 1,4 0 2,4 4 3,0 4 4,0 0 1))",
    "pye": "POLYGON EMPTY",
    "my": "MULTIPOLYGON(((0 0,2 0,2 2,0 2,0 0)),((4 4,6 4,6 6,4 6,4 4)))",
    "myadj": "MULTIPOLYGON(((0 0,2 0,2 2,0 2,0 0)),((2 0,4 0,4 2,2 2,2 0)))",
    "gc": "GEOMETRYCOLLECTION(POINT(8 8),LINESTRING(0 0,4 4),POLYGON((5 0,7 0,7 2,5 2,5 0)))",
    "gcz": "GEOMETRYCOLLECTION Z(POINT Z(1 1 3),LINESTRING Z(0 0 1,4 4 2))",
    "gce": "GEOMETRYCOLLECTION EMPTY",
}
# Every shape that a call can name; the last ones are not tried everywhere.
NAMED = {**SHAPES, "corner": "POINT(4 4)"}
PAIRED = "pt5 mprow ln3 mlring lne ell hole my gc".split()

# Functions of one geometry, and what else they are called with.
ONE = """
GeometryType ST_AsEWKT ST_AsHEXEWKB ST_AsKML ST_IsValidReason ST_SRID ST_MemSize
ST_ConstrainedDelaunayTriangles ST_3DLineInterpolatePoint:0.3 ST_Tesselate ST_3DConvexHull
ST_3DArea ST_Orientation ST_3DLength ST_3DPerimeter ST_AddMeasure:0,10 ST_Affine:1,2,3,4,5,6 ST_AlphaShape:5
ST_ApproximateMedialAxis ST_Area ST_Boundary ST_BoundingDiagonal ST_Buffer:-0.5 ST_Buffer:1
ST_BuildArea ST_Centroid ST_ChaikinSmoothing ST_ChaikinSmoothing:2 ST_CollectionExtract
ST_CollectionExtract:1 ST_CollectionExtract:2 ST_CollectionExtract:3 ST_CollectionHomogenize
ST_ConcaveHull:0.5 ST_ConcaveHull:1 ST_ConvexHull ST_CoordDim ST_CurveToLine
ST_DelaunayTriangles ST_Dimension ST_EndPoint ST_Envelope ST_Expand:1 ST_ExteriorRing
ST_FilterByM:2,12 ST_FlipCoordinates ST_Force2D ST_Force3D ST_Force3DM ST_Force3DZ ST_Force4D
ST_ForceCollection ST_ForceCurve ST_ForceLHR ST_ForcePolygonCCW ST_ForcePolygonCW ST_ForceRHR
ST_ForceSFS ST_GeometricMedian ST_GeometryN:1 ST_GeometryN:2 ST_GeometryN:0 ST_GeometryType
ST_HasArc ST_InteriorRingN:1 ST_InteriorRingN:2 ST_IsClosed ST_IsCollection ST_IsEmpty
ST_IsPlanar ST_IsPolygonCCW ST_IsPolygonCW ST_IsRing ST_IsSimple ST_IsValid ST_IsValidTrajectory
ST_LargestEmptyCircle ST_Length ST_Length2D ST_LineExtend:1,2 ST_LineFromMultiPoint
ST_LineInterpolatePoint:0 ST_LineInterpolatePoint:0.3 ST_LineInterpolatePoints:0.3
ST_LineMerge ST_LineSubstring:0.2,0.7 ST_LineToCurve ST_LocateAlong:3 ST_LocateBetween:2,12
ST_LocateBetweenElevations:2,12 ST_M ST_MakePolygon ST_MakeValid ST_MaximumInscribedCircle
ST_MinimumBoundingCircle ST_MinimumBoundingRadius ST_MinimumClearance ST_MinimumClearanceLine
ST_Multi ST_NDims ST_NPoints ST_NRings ST_Node ST_Normalize ST_NumGeometries ST_NumInteriorRing
ST_NumInteriorRings ST_NumPatches ST_NumPoints ST_OffsetCurve:0.5 ST_OffsetCurve:-0.5
ST_OrientedEnvelope ST_Perimeter ST_Perimeter2D ST_PointN:1 ST_PointN:-1 ST_PointN:9
ST_PointOnSurface ST_Points ST_Polygon:4326 ST_Polygonize ST_QuantizeCoordinates:1
ST_ReducePrecision:3 ST_RemovePoint:0 ST_RemovePoint:1 ST_RemoveRepeatedPoints
ST_RemoveRepeatedPoints:1.5 ST_Reverse ST_Rotate:1 ST_RotateX:1
ST_RotateY:1 ST_RotateZ:1 ST_Scale:2,3 ST_Scale:2,3,4 ST_Segmentize:1.5 ST_SetEffectiveArea:1
ST_SetSRID:3857 ST_ShiftLongitude ST_Simplify:0.5 ST_Simplify:3 ST_SimplifyPolygonHull:0.5
ST_SimplifyPreserveTopology:3 ST_SimplifyVW:1 ST_SimplifyVW:5 ST_SnapToGrid:1 ST_SnapToGrid:3
ST_StartPoint ST_StraightSkeleton ST_Subdivide:5 ST_SwapOrdinates:'xy'
ST_TransScale:1,2,3,4 ST_Translate:1,2 ST_Translate:1,2,3 ST_TriangulatePolygon ST_UnaryUnion
ST_VoronoiLines ST_VoronoiPolygons ST_WrapX:3,10 ST_X ST_XMax ST_XMin ST_Y ST_YMax ST_YMin ST_Z
ST_ZMax ST_ZMin ST_Zmflag
""".split()

# Functions of two geometries.
TWO = """
ST_3DClosestPoint ST_3DDFullyWithin:6 ST_3DDWithin:3 ST_3DDistance ST_3DIntersects
ST_3DLongestLine ST_3DMaxDistance ST_3DShortestLine ST_Azimuth ST_ClipByBox2D ST_ClosestPoint
ST_Collect ST_Contains ST_ContainsProperly ST_CoveredBy ST_Covers ST_Crosses ST_DFullyWithin:5
ST_DWithin:1.5 ST_Difference ST_Disjoint ST_Distance ST_EnvelopesIntersect ST_Equals ST_FrechetDistance
ST_HausdorffDistance ST_Intersection ST_Intersects ST_LineCrossingDirection ST_LineLocatePoint
ST_LongestLine ST_MakeLine ST_MaxDistance ST_OrderingEquals ST_Overlaps ST_Relate ST_SharedPaths
ST_ShortestLine ST_Snap:1.1 ST_Split ST_SymDifference ST_Touches ST_Union ST_Within
bboxAbove bboxBelow bboxContains bboxDistance bboxEquals bboxIntersects bboxLeftOf bboxOverAbove
bboxOverBelow bboxOverLeft bboxOverRight bboxRightOf bboxWithin distanceKnn geomEquals
""".split()

# The `geof:` functions by the PostGIS function that has the same answer, as the call in SQL.
GEOF_ONE = {
    "boundary": "ST_Boundary({0})",
    "boundingCircle": "ST_MinimumBoundingCircle({0})",
    "centroid": "ST_Centroid({0})",
    "concaveHull:0.5": "ST_ConcaveHull({0},0.5)",
    "convexHull": "ST_ConvexHull({0})",
    "coordinateDimension": "ST_CoordDim({0})",
    "dimension": "ST_Dimension({0})",
    "envelope": "ST_Envelope({0})",
    "geometryN:1": "ST_GeometryN({0},1)",
    "isEmpty": "ST_IsEmpty({0})",
    "isMeasured": "ST_Zmflag({0}) in (1,3)",
    "is3D": "ST_Zmflag({0}) in (2,3)",
    "isSimple": "ST_IsSimple({0})",
    "maxX": "ST_XMax({0})",
    "maxY": "ST_YMax({0})",
    "metricArea": "ST_Area({0}::geography)",
    "metricLength": "ST_Length({0}::geography)",
    "metricPerimeter": "ST_Perimeter({0}::geography)",
    "minX": "ST_XMin({0})",
    "minY": "ST_YMin({0})",
    "numGeometries": "ST_NumGeometries({0})",
}
GEOF_TWO = {
    "difference": "ST_Difference({0},{1})",
    "intersection": "ST_Intersection({0},{1})",
    "metricDistance": "ST_Distance({0}::geography,{1}::geography)",
    "symDifference": "ST_SymDifference({0},{1})",
    "union": "ST_Union({0},{1})",
    "sfContains": "ST_Contains({0},{1})",
    "sfCrosses": "ST_Crosses({0},{1})",
    "sfDisjoint": "ST_Disjoint({0},{1})",
    "sfEquals": "ST_Equals({0},{1})",
    "sfIntersects": "ST_Intersects({0},{1})",
    "sfOverlaps": "ST_Overlaps({0},{1})",
    "sfTouches": "ST_Touches({0},{1})",
    "sfWithin": "ST_Within({0},{1})",
}

# The relations that GeoSPARQL defines by a pattern of the DE-9IM matrix.
for name, pattern in {
    "ehContains": "T*TFF*FF*",
    "ehCoveredBy": "TFF*TFT**",
    "ehCovers": "T*TFT*FF*",
    "ehDisjoint": "FF*FF****",
    "ehEquals": "TFFFTFFFT",
    "ehInside": "TFF*FFT**",
    "ehOverlap": "T*T***T**",
    "rcc8dc": "FFTFFTTTT",
    "rcc8ec": "FFTFTTTTT",
    "rcc8eq": "TFFFTFFFT",
    "rcc8ntpp": "TFFTFFTTT",
    "rcc8ntppi": "TTTFFTFFT",
    "rcc8po": "TTTTTTTTT",
    "rcc8tpp": "TFFTTFTTT",
    "rcc8tppi": "TTTFTTFFT",
}.items():
    GEOF_TWO[name] = "ST_Relate({0},{1},'" + pattern + "')"
GEOF_TWO["ehMeet"] = GEOF_TWO["sfTouches"]

# Where the SQL is not the same call.
SQL = {
    "ST_EnvelopesIntersect": "{0} && {1}",
    "ST_LargestEmptyCircle": "(ST_LargestEmptyCircle({0})).center",
    "ST_MaximumInscribedCircle": "(ST_MaximumInscribedCircle({0})).center",
    "ST_MinimumBoundingRadius": "(ST_MinimumBoundingRadius({0})).radius",
    "ST_Polygonize": "(select ST_Polygonize(x) from (select {0} x) q)",
    "ST_Subdivide": "(select ST_Collect(x) from (select ST_Subdivide({0},{1}) x) q)",
    "ST_ClipByBox2D": "ST_ClipByBox2D({0},{1}::box2d)",
    "bboxAbove": "{0} |>> {1}",
    "bboxBelow": "{0} <<| {1}",
    "bboxContains": "{0} ~ {1}",
    "bboxDistance": "{0} <#> {1}",
    "bboxEquals": "{0} ~= {1}",
    "bboxIntersects": "{0} && {1}",
    "bboxLeftOf": "{0} << {1}",
    "bboxOverAbove": "{0} |&> {1}",
    "bboxOverBelow": "{0} &<| {1}",
    "bboxOverLeft": "{0} &< {1}",
    "bboxOverRight": "{0} &> {1}",
    "bboxRightOf": "{0} >> {1}",
    "bboxWithin": "{0} @ {1}",
    "distanceKnn": "{0} <-> {1}",
    "geomEquals": "{0} = {1}",
}

# Calls with arguments of their own. Shapes by name, the rest as in SQL.
CALLS = """
ST_AddPoint(ln3, pt5)
ST_AddPoint(ln3, pt5, 1)
ST_Angle(pt, pt5, ln)
ST_Angle(ln, ln3)
ST_AsEncodedPolyline(ln3)
ST_AsGeoJSON(ell)
ST_AsLatLonText(pt)
ST_AsSVG(ln3)
ST_AsText(hole)
ST_Azimuth(pt, pt5)
ST_Azimuth(pt5, pt)
ST_BdPolyFromText('MULTILINESTRING((0 0,4 0,4 4,0 4,0 0),(1 1,2 1,2 2,1 1))', 4326)
ST_BdMPolyFromText('MULTILINESTRING((0 0,4 0,4 4,0 4,0 0),(6 6,8 6,8 8,6 6))', 4326)
ST_Box2dFromGeoHash('u151', 4)
ST_DistanceSphere(pt, pt5)
ST_DistanceSpheroid(pt, pt5)
ST_GeoHash(pt, 6)
ST_GeoHash(ell)
ST_GeomFromEWKT('LINESTRING(1 2,3 4)')
ST_GeomFromGeoHash('u151')
ST_GeomFromGeoJSON('{"type":"Point","coordinates":[1,2]}')
ST_GeomFromText('POLYGON((0 0,1 0,1 1,0 0))', 4326)
ST_GeometryFromText('POINT(1 2)', 4326)
ST_GeomCollFromText('GEOMETRYCOLLECTION(POINT(1 2))', 4326)
ST_Hexagon(1.5, 2, 3)
ST_Hexagon(1.5, 1, -2)
ST_InterpolatePoint(lnm, pt5)
ST_InterpolatePoint(lnm, pt)
ST_LineFromEncodedPolyline('_p~iF~ps|U_ulLnnqC_mqNvxq`@')
ST_LineFromText('LINESTRING(1 2,3 4)', 4326)
ST_MLineFromText('MULTILINESTRING((1 2,3 4))', 4326)
ST_MPointFromText('MULTIPOINT((1 2),(3 4))', 4326)
ST_MPolyFromText('MULTIPOLYGON(((0 0,1 0,1 1,0 0)))', 4326)
ST_MakeBox2D(pt, pt5)
ST_MakeEnvelope(1, 2, 3, 4)
ST_MakeLine(pt, pt5)
ST_MakePoint(1, 2)
ST_MakePoint(1, 2, 3)
ST_MakePointM(1, 2, 3)
ST_MinkowskiSum(ell, ccw)
ST_MinkowskiSum(ln3, ccw)
ST_OptimalAlphaShape(ell)
ST_OptimalAlphaShape(my)
ST_Point(1, 2)
ST_PointFromGeoHash('u151')
ST_PointFromText('POINT(1 2)', 4326)
ST_PointInsideCircle(pt, 1, 2, 1.5)
ST_PointM(1, 2, 3)
ST_PointZ(1, 2, 3)
ST_PointZM(1, 2, 3, 4)
ST_PolygonFromText('POLYGON((0 0,1 0,1 1,0 0))', 4326)
ST_RelateMatch('101202FFF', 'TTTTTTFFF')
ST_RelateMatch('101202FFF', 'FTTTTTFFF')
ST_Scale(ell, pt5)
ST_Scale(ell, pt5, pt)
ST_Scroll(lnclosed, pt5)
ST_Scroll(lnclosed, corner)
ST_SetPoint(ln3, 1, pt5)
ST_SetPoint(ln3, -1, pt5)
ST_Square(1.5, 2, 3)
ST_Summary(ell)
ST_TileEnvelope(3, 1, 2)
ST_Transform(ell, 3857)
ST_Transform(pt5, 32631)
""".strip().splitlines()


class Database:
    """A connection that comes back: some functions stop the server for some input."""

    def __init__(self):
        self.cursor = None

    def row(self, sql):
        for wait in range(30):
            try:
                if self.cursor is None:
                    connection = psycopg2.connect("")
                    connection.autocommit = True
                    self.cursor = connection.cursor()
                    self.cursor.execute(
                        "set statement_timeout = '20s'; set client_min_messages = error"
                    )
                break
            except psycopg2.OperationalError:
                if wait == 29:
                    raise
                self.cursor = None
                time.sleep(0.5)
        try:
            self.cursor.execute(sql)
            return self.cursor.fetchone()
        except psycopg2.Error:
            if self.cursor.connection.closed:
                self.cursor = None
            raise


def sql_shape(text, srid=4326):
    return f"ST_GeomFromText('{text}',{srid})"


def call(name, args):
    return f"{name}({', '.join(args)})"


def cases():
    """The calls, as answers.txt has them, with their SQL."""

    def sql(name, args, template=None):
        args = [sql_shape(NAMED[a]) if a in NAMED else a for a in args]
        template = template or SQL.get(name)
        return template.format(*args) if template else call(name, args)

    def split(spec):
        name, _, more = spec.partition(":")
        return name, more.split(",") if more else []

    for spec in ONE:
        name, more = split(spec)
        for shape in SHAPES:
            yield call(name, [shape, *more]), sql(name, [shape, *more])
    for spec, template in GEOF_ONE.items():
        name, more = split(spec)
        for shape in SHAPES:
            yield call("geof:" + name, [shape, *more]), sql(name, [shape], template)
    for spec in TWO:
        name, more = split(spec)
        for a in PAIRED:
            for b in PAIRED:
                yield call(name, [a, b, *more]), sql(name, [a, b, *more])
    for name, template in GEOF_TWO.items():
        for a in PAIRED:
            for b in PAIRED:
                yield call("geof:" + name, [a, b]), sql(name, [a, b], template)
    for line in CALLS:
        name, args = line.rstrip(")").split("(", 1)
        parts = re.findall(r"'[^']*'|[^,\s]+", args)
        yield line, sql(name, parts)


def ask(db, sql):
    """PostGIS's answer as text: WKT for a geometry, None for NULL, and an exception's text."""
    try:
        kind, value = db.row(f"select pg_typeof(v)::text, v::text from (select {sql} v) q")
        if value is not None and kind in ("geometry", "box2d", "box3d"):
            value = db.row(f"select ST_AsText(v::geometry, 9) from (select {sql} v) q")[0]
            value = re.sub(r" (ZM|Z|M) \(", r" \1(", value)
        return value
    except psycopg2.Error as e:
        return e


VERBOSE = "VERBOSE" in os.environ

# An answer longer than this is kept as its measures.
LONG = 400


def answers():
    db = Database()
    version = db.row("select postgis_full_version()")[0]
    out = [
        "# PostGIS's answers. Written by compare.py: don't edit.",
        "# " + version.split(" LIBXML")[0],
        "#",
    ]
    out += [f"# {name} = {text}" for name, text in NAMED.items()]
    for text, sql in cases():
        value = ask(db, sql)
        if isinstance(value, psycopg2.errors.UndefinedFunction):
            print("not in this PostGIS:", text, file=sys.stderr)
        if isinstance(value, Exception):
            if VERBOSE:
                print(text, str(value).split("\n")[0], file=sys.stderr)
            continue
        if value is None:
            value = "NULL"
        elif len(value) > LONG and re.match(r"[A-Z]+( ZM| Z| M)?\(", value):
            measures = db.row(
                "select ST_Area(v), ST_Length(v) + ST_Perimeter(v), ST_XMin(v), ST_YMin(v),"
                f" ST_XMax(v), ST_YMax(v) from (select ({sql})::geometry v) q"
            )
            value = "MEASURES " + " ".join(f"{x:.9g}" for x in measures)
        value = value.replace("\n", "\\n")
        out.append(f"{text}\t{value}")
    with open(os.path.join(HERE, "answers.txt"), "w", encoding="utf-8") as f:
        f.write("\n".join(out) + "\n")
    print(len(out), "lines")


PREFIXES = """PREFIX st: <http://w3id.org/tripletrail/st#>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
"""


def random_shape(rnd):
    """A valid geometry on a small raster, where edges often touch, overlap or lie in line."""

    def points(n):
        return [(rnd.randint(0, 8), rnd.randint(0, 8)) for _ in range(n)]

    def line():
        while True:
            p = points(rnd.randint(2, 5))
            if len(set(p)) > 1:
                return shapely.LineString(p)

    def polygon():
        while True:
            p = shapely.Polygon(points(rnd.randint(3, 6)))
            if p.is_valid and p.area > 0:
                return p

    kind = rnd.randrange(6)
    if kind == 0:
        return shapely.Point(points(1)[0])
    if kind == 1:
        return shapely.MultiPoint(points(rnd.randint(2, 4)))
    if kind == 2:
        return line()
    if kind == 3:
        return shapely.MultiLineString([line() for _ in range(rnd.randint(2, 3))])
    if kind == 4:
        return polygon()
    while True:
        two = shapely.MultiPolygon([polygon(), polygon()])
        if two.is_valid:
            return two


def query(url, calls):
    """TripleTrail's answers to calls in SPARQL, None for no value."""
    binds = " ".join(f"BIND({call} AS ?v{i})" for i, call in enumerate(calls))
    data = urllib.parse.urlencode({"query": f"{PREFIXES} SELECT * WHERE {{ {binds} }}"})
    accept = {"Accept": "application/sparql-results+json"}
    with urllib.request.urlopen(urllib.request.Request(url, data.encode(), accept)) as r:
        row = json.load(r)["results"]["bindings"][0]
    return [row.get(f"v{i}", {}).get("value") for i in range(len(calls))]


def same(ours, theirs):
    if ours is None or theirs is None:
        return ours is theirs
    if ours == theirs:
        return True
    try:
        return math.isclose(float(ours), float(theirs), rel_tol=1e-7, abs_tol=1e-7)
    except ValueError:
        pass
    try:
        a, b = (shapely.from_wkt(re.sub("^<.*?> ", "", text)) for text in (ours, theirs))
    except (shapely.errors.ShapelyError, NotImplementedError):
        return False
    if a.is_empty or b.is_empty:
        return a.is_empty and b.is_empty
    return (
        math.isclose(a.area, b.area, rel_tol=1e-6, abs_tol=1e-6)
        and math.isclose(a.length, b.length, rel_tol=1e-6, abs_tol=1e-6)
        and shapely.hausdorff_distance(a, b) < 1e-6
    )


def compare_random(url, rounds=20, seed=1):
    """The functions on `rounds` random geometries, or pairs; prints what differs by function.

    Without those that differences.txt names for every geometry."""
    with open(os.path.join(HERE, "differences.txt"), encoding="utf-8") as f:
        left_out = {line.strip()[:-3] for line in f if line.endswith("(*)\n")}
    rnd = random.Random(seed)
    db = Database()
    found = {}
    for _ in range(rounds):
        shapes = [random_shape(rnd).wkt for _ in range(2)]
        calls = []
        for spec in ONE + TWO:
            name, _, more = spec.partition(":")
            if name in left_out:
                continue
            texts = shapes if spec in TWO else shapes[:1]
            args = more.split(",") if more else []
            sql = [sql_shape(text) for text in texts] + args
            sql = SQL[name].format(*sql) if name in SQL else call(name, sql)
            ours = call("st:" + name, [f'"{text}"^^geo:wktLiteral' for text in texts] + args)
            calls.append((name, texts, ours, sql))
        for (name, texts, _, sql), ours in zip(calls, query(url, [c[2] for c in calls])):
            theirs = ask(db, sql)
            if isinstance(theirs, Exception):
                continue
            if not same(ours, theirs):
                found.setdefault(name, []).append((texts, ours, theirs))
    for name, cases in sorted(found.items(), key=lambda f: -len(f[1])):
        texts, ours, theirs = cases[0]
        print(f"{name}: {len(cases)} of {rounds}, as {texts}")
        print(f"  ours   {str(ours)[:200]}\n  theirs {str(theirs)[:200]}")


if __name__ == "__main__":
    if sys.argv[1:] == ["answers"]:
        answers()
    elif sys.argv[1:2] == ["random"] and len(sys.argv) in (3, 4, 5):
        import shapely

        compare_random(sys.argv[2], *map(int, sys.argv[3:]))
    else:
        sys.exit(__doc__)
