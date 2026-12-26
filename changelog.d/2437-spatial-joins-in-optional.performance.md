- A spatial test between a geometry inside an `OPTIONAL`, `EXISTS` or `NOT EXISTS` and one outside
  it goes through the spatial index (#2437), so "the buildings of each parcel, zeros included" and
  "the parcels without a building" take about as long as the plain join. Before, every pair was
  tested, which did not finish for a few thousand of each.
