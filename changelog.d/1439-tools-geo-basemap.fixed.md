- The tools app's Query page draws the results' **Geo** tab over a base map again (#1439): it
  offers the Map page's base maps (those of `--tools-config`, else `--map-tiles` and
  `--map-basemap`) and none, instead of MatGUI's own list, whose tile hosts the app's
  Content-Security-Policy refused, which left the route on a grey background.
