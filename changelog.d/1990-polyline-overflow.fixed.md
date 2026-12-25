- `st:ST_AsEncodedPolyline` gives no value for coordinates that are too large for an encoded polyline,
  and `st:ST_LineFromEncodedPolyline` none for a text with such coordinates. Before, they gave other
  coordinates (#1990, #1993).
