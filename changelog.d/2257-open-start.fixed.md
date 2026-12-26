- The temporal extent of an OGC API collection has an open beginning when a feature has an end and no
  start, as its end is open for one with a start and no end. The time sliders of the Map page then
  start at the earliest start or end that is known. `tts:time` marks on a shape without a geometry
  count for the extent and for JSON-FG's `time` too (#2257).
