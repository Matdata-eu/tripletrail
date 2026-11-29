# The second session of a fixture (#518, make-fixture.sh): writes after the first checkpoint, so
# the store keeps a second dictionary piece and a second geometry file with a saved box (a
# polygon of more than 64 bytes), and removes quads the first checkpoint holds. It touches no
# station's label or geometry, no track and no junction: the test's checks after its own writes
# hold for every fixture.
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX ex: <http://example.org/up/>
INSERT DATA {
  ex:area a ex:Area ; rdfs:label "Service area" ; geo:hasGeometry ex:areag .
  ex:areag geo:asWKT "POLYGON((4.2150 50.0950, 4.2135 50.1138, 4.2091 50.1321, 4.2019 50.1495, 4.1921 50.1655, 4.1799 50.1799, 4.1655 50.1921, 4.1495 50.2019, 4.1321 50.2091, 4.1138 50.2135, 4.0950 50.2150, 4.0762 50.2135, 4.0579 50.2091, 4.0405 50.2019, 4.0245 50.1921, 4.0101 50.1799, 3.9979 50.1655, 3.9881 50.1495, 3.9809 50.1321, 3.9765 50.1138, 3.9750 50.0950, 3.9765 50.0762, 3.9809 50.0579, 3.9881 50.0405, 3.9979 50.0245, 4.0101 50.0101, 4.0245 49.9979, 4.0405 49.9881, 4.0579 49.9809, 4.0762 49.9765, 4.0950 49.9750, 4.1138 49.9765, 4.1321 49.9809, 4.1495 49.9881, 4.1655 49.9979, 4.1799 50.0101, 4.1921 50.0245, 4.2019 50.0405, 4.2091 50.0579, 4.2135 50.0762, 4.2150 50.0950))"^^geo:wktLiteral .
  ex:note0 a ex:Note ; rdfs:comment "Maintenance note 0" ; ex:seq "0"^^xsd:integer .
  ex:note1 a ex:Note ; rdfs:comment "Maintenance note 1" ; ex:seq "1"^^xsd:integer .
  ex:note2 a ex:Note ; rdfs:comment "Maintenance note 2" ; ex:seq "2"^^xsd:integer .
  ex:note3 a ex:Note ; rdfs:comment "Maintenance note 3" ; ex:seq "3"^^xsd:integer .
  ex:note4 a ex:Note ; rdfs:comment "Maintenance note 4" ; ex:seq "4"^^xsd:integer .
  ex:note5 a ex:Note ; rdfs:comment "Maintenance note 5" ; ex:seq "5"^^xsd:integer .
  ex:note6 a ex:Note ; rdfs:comment "Maintenance note 6" ; ex:seq "6"^^xsd:integer .
  ex:note7 a ex:Note ; rdfs:comment "Maintenance note 7" ; ex:seq "7"^^xsd:integer .
  ex:note8 a ex:Note ; rdfs:comment "Maintenance note 8" ; ex:seq "8"^^xsd:integer .
  ex:note9 a ex:Note ; rdfs:comment "Maintenance note 9" ; ex:seq "9"^^xsd:integer .
  ex:note10 a ex:Note ; rdfs:comment "Maintenance note 10" ; ex:seq "10"^^xsd:integer .
  ex:note11 a ex:Note ; rdfs:comment "Maintenance note 11" ; ex:seq "11"^^xsd:integer .
  ex:note12 a ex:Note ; rdfs:comment "Maintenance note 12" ; ex:seq "12"^^xsd:integer .
  ex:note13 a ex:Note ; rdfs:comment "Maintenance note 13" ; ex:seq "13"^^xsd:integer .
  ex:note14 a ex:Note ; rdfs:comment "Maintenance note 14" ; ex:seq "14"^^xsd:integer .
  ex:note15 a ex:Note ; rdfs:comment "Maintenance note 15" ; ex:seq "15"^^xsd:integer .
  ex:note16 a ex:Note ; rdfs:comment "Maintenance note 16" ; ex:seq "16"^^xsd:integer .
  ex:note17 a ex:Note ; rdfs:comment "Maintenance note 17" ; ex:seq "17"^^xsd:integer .
  ex:note18 a ex:Note ; rdfs:comment "Maintenance note 18" ; ex:seq "18"^^xsd:integer .
  ex:note19 a ex:Note ; rdfs:comment "Maintenance note 19" ; ex:seq "19"^^xsd:integer .
  ex:note20 a ex:Note ; rdfs:comment "Maintenance note 20" ; ex:seq "20"^^xsd:integer .
  ex:note21 a ex:Note ; rdfs:comment "Maintenance note 21" ; ex:seq "21"^^xsd:integer .
  ex:note22 a ex:Note ; rdfs:comment "Maintenance note 22" ; ex:seq "22"^^xsd:integer .
  ex:note23 a ex:Note ; rdfs:comment "Maintenance note 23" ; ex:seq "23"^^xsd:integer .
  ex:note24 a ex:Note ; rdfs:comment "Maintenance note 24" ; ex:seq "24"^^xsd:integer .
  ex:note25 a ex:Note ; rdfs:comment "Maintenance note 25" ; ex:seq "25"^^xsd:integer .
  ex:note26 a ex:Note ; rdfs:comment "Maintenance note 26" ; ex:seq "26"^^xsd:integer .
  ex:note27 a ex:Note ; rdfs:comment "Maintenance note 27" ; ex:seq "27"^^xsd:integer .
  ex:note28 a ex:Note ; rdfs:comment "Maintenance note 28" ; ex:seq "28"^^xsd:integer .
  ex:note29 a ex:Note ; rdfs:comment "Maintenance note 29" ; ex:seq "29"^^xsd:integer .
  ex:note30 a ex:Note ; rdfs:comment "Maintenance note 30" ; ex:seq "30"^^xsd:integer .
  ex:note31 a ex:Note ; rdfs:comment "Maintenance note 31" ; ex:seq "31"^^xsd:integer .
  ex:note32 a ex:Note ; rdfs:comment "Maintenance note 32" ; ex:seq "32"^^xsd:integer .
  ex:note33 a ex:Note ; rdfs:comment "Maintenance note 33" ; ex:seq "33"^^xsd:integer .
  ex:note34 a ex:Note ; rdfs:comment "Maintenance note 34" ; ex:seq "34"^^xsd:integer .
  ex:note35 a ex:Note ; rdfs:comment "Maintenance note 35" ; ex:seq "35"^^xsd:integer .
  ex:note36 a ex:Note ; rdfs:comment "Maintenance note 36" ; ex:seq "36"^^xsd:integer .
  ex:note37 a ex:Note ; rdfs:comment "Maintenance note 37" ; ex:seq "37"^^xsd:integer .
  ex:note38 a ex:Note ; rdfs:comment "Maintenance note 38" ; ex:seq "38"^^xsd:integer .
  ex:note39 a ex:Note ; rdfs:comment "Maintenance note 39" ; ex:seq "39"^^xsd:integer .
  ex:note40 a ex:Note ; rdfs:comment "Maintenance note 40" ; ex:seq "40"^^xsd:integer .
  ex:note41 a ex:Note ; rdfs:comment "Maintenance note 41" ; ex:seq "41"^^xsd:integer .
  ex:note42 a ex:Note ; rdfs:comment "Maintenance note 42" ; ex:seq "42"^^xsd:integer .
  ex:note43 a ex:Note ; rdfs:comment "Maintenance note 43" ; ex:seq "43"^^xsd:integer .
  ex:note44 a ex:Note ; rdfs:comment "Maintenance note 44" ; ex:seq "44"^^xsd:integer .
  ex:note45 a ex:Note ; rdfs:comment "Maintenance note 45" ; ex:seq "45"^^xsd:integer .
  ex:note46 a ex:Note ; rdfs:comment "Maintenance note 46" ; ex:seq "46"^^xsd:integer .
  ex:note47 a ex:Note ; rdfs:comment "Maintenance note 47" ; ex:seq "47"^^xsd:integer .
  ex:note48 a ex:Note ; rdfs:comment "Maintenance note 48" ; ex:seq "48"^^xsd:integer .
  ex:note49 a ex:Note ; rdfs:comment "Maintenance note 49" ; ex:seq "49"^^xsd:integer .
} ;
DELETE DATA {
  ex:s19_0 ex:row 0 .
  ex:s19_1 ex:row 1 .
  ex:s19_2 ex:row 2 .
  ex:s19_3 ex:row 3 .
  ex:s19_4 ex:row 4 .
  ex:s19_5 ex:row 5 .
  ex:s19_6 ex:row 6 .
  ex:s19_7 ex:row 7 .
  ex:s19_8 ex:row 8 .
  ex:s19_9 ex:row 9 .
  ex:s19_10 ex:row 10 .
  ex:s19_11 ex:row 11 .
  ex:s19_12 ex:row 12 .
  ex:s19_13 ex:row 13 .
  ex:s19_14 ex:row 14 .
  ex:s19_15 ex:row 15 .
  ex:s19_16 ex:row 16 .
  ex:s19_17 ex:row 17 .
  ex:s19_18 ex:row 18 .
  ex:s19_19 ex:row 19 .
}
